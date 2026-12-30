//! Moving the settings from `~/.nook/nook.toml` to `~/.nook/ui.toml`.
//!
//! The lines of the person move as they are, with their comments. Both new files are complete on
//! the disk before either takes its place, and `ui.toml` goes first. So if this is stopped in
//! between, the settings are in both places with the same values, and another run ends it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Write as _};
use std::ops::Range;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use nook_core::records::config::{ConfigFile, Settings};
use nook_protocol::Error;
use nook_protocol::paths::NookDir;
use nook_tui::ui_settings::{Choice, OLD_FILE, Setting, TABLES, UI_FILE, Written, line_of, read};
use tempfile::NamedTempFile;

/// Moves the settings. Returns what was done, a line each.
///
/// # Errors
///
/// Fails and changes neither file if a setting has another value in each of them, if one of them
/// is not valid, is read only, would get another owner, changes meanwhile, or is written in a way
/// that this cannot move.
/// If only `ui.toml` could be written, the error says so.
pub fn move_over(nook: &NookDir) -> Result<Vec<String>, Error> {
    match Move::prepare(nook)? {
        Some(prepared) => prepared.finish(),
        None => Ok(vec![format!(
            "Nothing to move: {OLD_FILE} has no setting of the screen."
        )]),
    }
}

/// A move whose new files are on the disk, each beside the one that it replaces.
struct Move {
    from: (Found, NamedTempFile),
    to: (Found, NamedTempFile),
    said: Vec<String>,
}

impl Move {
    /// Returns `None` if there is nothing to move.
    fn prepare(nook: &NookDir) -> Result<Option<Self>, Error> {
        let from = Found::at(OLD_FILE, nook.config_file())?;
        let old = from.text.as_deref().unwrap_or_default();
        if Settings::parse(ConfigFile::Home, old)?.ui.is_empty() {
            return Ok(None);
        }
        let to = Found::at(UI_FILE, nook.ui_file())?;
        if from.target == to.target {
            return Err(Error::other(format!(
                "{UI_FILE} and {OLD_FILE} are the same file, {}; make {UI_FILE} a file of its own",
                to.target.display()
            )));
        }
        let Plan {
            from: new_from,
            to: new_to,
            mut said,
        } = Plan::new(old, to.text.as_deref().unwrap_or_default())?;
        for (found, new) in [(&to, &new_to), (&from, &new_from)] {
            if found.is_link && found.text.as_ref() != Some(new) {
                let target = found.target.display();
                said.push(format!("{} is a link, so {target} changed.", found.name));
            }
        }
        let new_to = to.stage(&new_to)?;
        let new_from = from.stage(&new_from)?;
        Ok(Some(Self {
            from: (from, new_from),
            to: (to, new_to),
            said,
        }))
    }

    fn finish(self) -> Result<Vec<String>, Error> {
        let Self { from, to, said } = self;
        from.0.is_as_before()?;
        to.0.replace(to.1)?;
        take_out(from, to.0.dir())?;
        Ok(said)
    }
}

/// Puts the old file without the settings in its place, once `ui.toml` has them, which is in the
/// directory `dir`.
fn take_out((from, new): (Found, NamedTempFile), dir: &Path) -> Result<(), Error> {
    // Without this, a crash could undo the first rename but not the second one.
    let synced = File::open(dir).and_then(|dir| dir.sync_all());
    let synced = synced.map_err(|error| Error::failed("could not write the directory", error));
    synced.and_then(|()| from.replace(new)).map_err(|error| {
        let what = format!(
            "{UI_FILE} has the settings now, but {OLD_FILE} still has them too; run \
             `nook ui --move` again to take them out there"
        );
        Error::failed(what, error)
    })
}

/// One of the two files as it was found.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    name: &'static str,
    path: PathBuf,
    /// Where the file is if `path` is a link. The link stays.
    target: PathBuf,
    is_link: bool,
    /// `None` if there is no file.
    text: Option<String>,
    mode: u32,
    /// How many names the file has on the disk.
    names: u64,
    /// The user and the group of the file, if there is one.
    owner: Option<(u32, u32)>,
}

impl Found {
    fn at(name: &'static str, path: PathBuf) -> Result<Self, Error> {
        let failed = |source: io::Error| Error::failed(format!("could not read {name}"), source);
        let is_link = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata.is_symlink(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self {
                    name,
                    target: path.clone(),
                    path,
                    is_link: false,
                    text: None,
                    mode: 0o600,
                    names: 1,
                    owner: None,
                });
            }
            Err(error) => return Err(failed(error)),
        };
        let target = path.canonicalize().map_err(failed)?;
        let metadata = fs::metadata(&target).map_err(failed)?;
        Ok(Self {
            name,
            is_link,
            text: Some(fs::read_to_string(&target).map_err(failed)?),
            mode: metadata.mode() & 0o7777,
            names: metadata.nlink(),
            owner: Some(owner_of(&metadata)),
            path,
            target,
        })
    }

    /// Writes `text` completely to a file beside this one, which is gone again if it is dropped.
    fn stage(&self, text: &str) -> Result<NamedTempFile, Error> {
        // A rename needs no right to write the file, so it could also replace one of another user.
        let may_write = OpenOptions::new().append(true).open(&self.target);
        if let Err(error) = may_write
            && self.text.is_some()
        {
            let what = format!("{} is read only, so nothing was moved", self.name);
            return Err(Error::failed(what, error));
        }
        if self.names > 1 {
            return Err(Error::other(format!(
                "{} has another name on the disk (a hard link), which would keep the old text, so \
                 nothing was moved",
                self.name
            )));
        }
        let write = || {
            let mut file = NamedTempFile::new_in(self.dir())?;
            file.write_all(text.as_bytes())?;
            let permissions = Permissions::from_mode(self.mode);
            file.as_file().set_permissions(permissions)?;
            file.as_file().sync_all()?;
            let owner = owner_of(&file.as_file().metadata()?);
            Ok((file, owner))
        };
        let (file, owner) = write().map_err(|error: io::Error| self.not_written(error))?;
        // For example with `sudo`, after which the user could not read their own settings.
        if self.owner.is_some_and(|before| before != owner) {
            return Err(Error::other(format!(
                "{} would get another owner or group, so nothing was moved; move the settings by \
                 hand",
                self.name
            )));
        }
        Ok(file)
    }

    fn not_written(&self, source: io::Error) -> Error {
        Error::failed(format!("could not write {}", self.name), source)
    }

    /// Fails if somebody has changed the file since it was found.
    fn is_as_before(&self) -> Result<(), Error> {
        if Self::at(self.name, self.path.clone())? == *self {
            return Ok(());
        }
        Err(Error::other(format!(
            "{} has just changed, so it was left as it is; run `nook ui --move` again",
            self.name
        )))
    }

    fn replace(&self, new: NamedTempFile) -> Result<(), Error> {
        self.is_as_before()?;
        let replaced = new.persist(&self.target);
        replaced.map_err(|error| self.not_written(error.error))?;
        Ok(())
    }

    fn dir(&self) -> &Path {
        self.target.parent().unwrap_or(Path::new("/"))
    }
}

fn owner_of(metadata: &fs::Metadata) -> (u32, u32) {
    (metadata.uid(), metadata.gid())
}

/// What both files are to have.
#[derive(Debug)]
struct Plan {
    from: String,
    to: String,
    said: Vec<String>,
}

impl Plan {
    /// Decides how the settings in the text `from` get into the text `to`.
    fn new(from: &str, to: &str) -> Result<Self, Error> {
        let not_toml = |problem| Error::other(format!("{problem}; correct that first"));
        let old = read(from).map_err(not_toml)?;
        let new = read(to).map_err(not_toml)?;
        refuse_other_values(&old, &new)?;
        let (in_both, moved): (Vec<_>, Vec<_>) =
            { old.chosen.keys() }.partition(|setting| new.chosen.contains_key(setting));

        let mut cuts = Vec::new();
        let mut inserts = Vec::new();
        let mut appended = Vec::new();
        for table in TABLES {
            let choices = old.chosen.iter().filter(|(it, _)| it.name().0 == table);
            let ends = choices.clone().map(|(_, choice)| choice.span.end);
            let (Some(&name), Some(end)) = (old.tables.get(table), ends.max()) else {
                continue;
            };
            let has_moved = choices.clone().all(|(it, _)| in_both.contains(&it));
            let dropped = choices.filter(|(setting, _)| in_both.contains(setting));
            let dropped: Vec<_> = dropped.map(|(_, choice)| choice).collect();
            let block = Block::new(OLD_FILE, table, from, name)?;
            let end = line_end(from, end);
            match new.tables.get(table) {
                None => appended.push(block.lines(end, None, &dropped)),
                Some(&name) => {
                    let there = Block::new(UI_FILE, table, to, name)?;
                    // A move that was stopped in between has brought the comments already.
                    let known = if has_moved { there.whole() } else { "" };
                    inserts.push((there.name.end, block.lines(end, Some(known), &dropped)));
                }
            }
            cuts.push(with_empty_line(from, block.start..end));
        }

        let mut plan = Self {
            from: from.to_owned(),
            to: to.to_owned(),
            said: Vec::new(),
        };
        // From the end, so that the places before stay right.
        cuts.sort_by_key(|cut| std::cmp::Reverse(cut.start));
        for cut in cuts {
            plan.from.replace_range(cut, "");
        }
        inserts.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        for (at, lines) in inserts {
            // The name of the table can be the end of the file.
            let is_after_a_line = plan.to[..at].ends_with('\n');
            plan.to.insert_str(at, &lines);
            if !is_after_a_line {
                plan.to.insert(at, '\n');
            }
        }
        for lines in appended {
            while !plan.to.is_empty() && !plan.to.ends_with("\n\n") {
                plan.to.push('\n');
            }
            plan.to.push_str(&lines);
        }
        if !loses_nothing((from, to), (&plan.from, &plan.to)) {
            return Err(Error::other(format!(
                "nook cannot move the settings in {OLD_FILE} without changing something else, so \
                 nothing was moved; move them by hand"
            )));
        }
        if !moved.is_empty() {
            let moved = listed(&moved);
            let said = format!("Moved {moved} from {OLD_FILE} to {UI_FILE}.");
            plan.said.push(said);
        }
        if !in_both.is_empty() {
            let in_both = listed(&in_both);
            plan.said.push(format!(
                "Took {in_both} out of {OLD_FILE}, because {UI_FILE} has the same."
            ));
        }
        Ok(plan)
    }
}

fn listed(settings: &[&Setting]) -> String {
    let names: Vec<_> = settings.iter().map(ToString::to_string).collect();
    names.join(", ")
}

/// Fails if a setting has another value in each file, and names both places of each.
fn refuse_other_values(old: &Written, new: &Written) -> Result<(), Error> {
    let mut differ = Vec::new();
    for (setting, choice) in &old.chosen {
        let there = match (new.chosen.get(setting), new.wrong.get(setting)) {
            (Some(there), _) if there.is_on == choice.is_on => continue,
            (Some(there), _) => format!("{} in {UI_FILE}, line {}", there.is_on, there.line),
            (None, Some(line)) => format!("not valid in {UI_FILE}, line {line}"),
            (None, None) => continue,
        };
        let (is_on, line) = (choice.is_on, choice.line);
        differ.push(format!(
            "{setting} is {is_on} in {OLD_FILE}, line {line}, but {there}"
        ));
    }
    if differ.is_empty() {
        return Ok(());
    }
    Err(Error::other(format!(
        "{}\nNothing was moved. Take out the line that you do not want, and run `nook ui --move` \
         again",
        differ.join("\n")
    )))
}

/// A table of one of the files that begins with its name in brackets, on a line of its own.
struct Block<'a> {
    text: &'a str,
    /// Where the comment right above it begins, or else its first line.
    start: usize,
    /// The line with its name.
    name: Range<usize>,
}

impl<'a> Block<'a> {
    /// The table whose name is at `name` of `text`.
    ///
    /// # Errors
    ///
    /// Fails if the table is written in another way, such as `notify.sound = false`.
    fn new(file: &str, table: &str, text: &'a str, name: usize) -> Result<Self, Error> {
        let first = line_start(text, name);
        if text[first..name].trim() != "[" {
            let line = line_of(text.as_bytes(), name);
            return Err(Error::other(format!(
                "{file}, line {line}: nook can only move settings below a line [{table}]; write \
                 them like that, and run `nook ui --move` again"
            )));
        }
        Ok(Self {
            text,
            start: with_comment_above(text, first),
            name: first..line_end(text, name),
        })
    }

    /// Its text up to the next table and the comment right above that.
    fn whole(&self) -> &'a str {
        let mut end = self.name.end;
        while end < self.text.len() {
            if self.text[end..].starts_with('[') {
                end = with_comment_above(self.text, end);
                break;
            }
            end = line_end(self.text, end);
        }
        &self.text[self.start..end]
    }

    /// The lines to `end` for the other file, without the values of `dropped`, whose comments
    /// stay. If that file has the table already, there is a text `known`. Then only the comment
    /// stays of the line with the name, and no comment of that text comes again.
    fn lines(&self, end: usize, known: Option<&str>, dropped: &[&Choice]) -> String {
        let text = self.text;
        let above = &text[self.start..self.name.start];
        let mut lines: Vec<_> = above.split_inclusive('\n').collect();
        if known.is_none() {
            lines.push(&text[self.name.clone()]);
        } else {
            lines.extend(comment_after(text, self.name.start));
        }
        let mut at = self.name.end;
        while at < end {
            let line = at..line_end(text, at);
            at = line.end;
            match dropped.iter().find(|it| line.contains(&it.span.start)) {
                Some(choice) => lines.extend(comment_after(text, choice.span.end)),
                None => lines.push(&text[line]),
            }
        }
        let known = comments(known.unwrap_or_default());
        lines.retain(|line| !known.contains(line.trim()));
        if lines.iter().all(|line| line.trim().is_empty()) {
            return String::new();
        }
        let mut all = String::new();
        for line in lines {
            all.push_str(line);
            if !line.ends_with('\n') {
                all.push('\n');
            }
        }
        all
    }
}

/// Where the comment begins that is right above the line at `start`, or else that line.
fn with_comment_above(text: &str, mut start: usize) -> usize {
    while start > 0 {
        let above = line_start(text, start - 1);
        if !text[above..start].trim_start().starts_with('#') {
            break;
        }
        start = above;
    }
    start
}

/// The comment in the rest of the line after `at`, which has no other `#`.
fn comment_after(text: &str, at: usize) -> Option<&str> {
    let rest = &text[at..line_end(text, at)];
    rest.find('#').map(|start| rest[start..].trim_end())
}

/// The comment of each line that has one.
fn comments(text: &str) -> BTreeSet<&str> {
    let lines = text.lines();
    lines.filter_map(|line| comment_after(line, 0)).collect()
}

/// `cut`, and the empty line after it if there is one before it too.
fn with_empty_line(text: &str, cut: Range<usize>) -> Range<usize> {
    let before = &text[..cut.start];
    let is_after_one = before.is_empty() || before.ends_with("\n\n");
    let takes_one = is_after_one && text[cut.end..].starts_with('\n');
    cut.start..cut.end + usize::from(takes_one)
}

/// Whether the two texts `after` say the same together as those `before`, with every setting of
/// the screen in the second one and every comment in one of them. Each pair begins with the text
/// of `nook.toml`.
fn loses_nothing(before: (&str, &str), after: (&str, &str)) -> bool {
    let chosen = |text| {
        let values = read(text).ok()?.chosen.into_iter();
        Some(values.map(|(setting, choice)| (setting, choice.is_on)))
    };
    let rest = |text| {
        let mut settings = Settings::parse(ConfigFile::Home, text).ok()?;
        let of_the_screen = std::mem::take(&mut settings.ui);
        Some((settings, of_the_screen))
    };
    let (Some(old), Some(new), Some(now)) = (chosen(before.0), chosen(before.1), chosen(after.1))
    else {
        return false;
    };
    let (Some((others, _)), Some((others_now, left))) = (rest(before.0), rest(after.0)) else {
        return false;
    };
    let mut commented = comments(before.0);
    commented.extend(comments(before.1));
    let (in_old, in_new) = (comments(after.0), comments(after.1));
    now.collect::<BTreeMap<_, _>>() == new.chain(old).collect()
        && left.is_empty()
        && others == others_now
        && { commented.iter() }.all(|it| in_old.contains(it) || in_new.contains(it))
}

/// Where the line with the byte at `at` begins.
fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |end| end + 1)
}

/// Where the line after the one with the byte at `at` begins.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |end| at + end + 1)
}

#[cfg(test)]
mod tests;
