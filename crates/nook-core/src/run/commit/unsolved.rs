//! Whether the conflict of a task with the base branch is solved in the commit of a run. Only the
//! commits say that, and never the agent. nook commits what an agent leaves, also a merge that it
//! did not finish. So the conflict stays unless two things hold.
//!
//! No file of the conflict may have a block of conflict markers that neither side had before. Some
//! files have such blocks on purpose, for example those of a test.
//!
//! And no file into which Git writes no markers may be committed just as Git had left it, if it was
//! still unmerged. That is one that a side deleted, that is not text, or of which only the mode is
//! in conflict. Git leaves that of the task there, or that of the other side if the task deleted
//! it. So nobody can tell whether somebody decided for that one.
//!
//! Only the index says what is unmerged, and a commit replaces that. So whoever commits what is in
//! a worktree records [before that](undecided) what is not solved.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use nook_protocol::event::Event;

use crate::Error;
use crate::records::task::Task;
use crate::records::task::history::History;
use crate::repository::bases::{has_commit, is_ancestor};
use crate::repository::git::git;
use crate::repository::github::line;
use crate::repository::prepared::made::LeftOut;
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::sparse::staged::Expected;
use crate::run::earlier::event::UpdateConflict;

/// By the path, as they were before nook committed what is there.
type Unmerged = BTreeMap<String, Sides>;

pub(crate) struct OpenConflict {
    conflict: UpdateConflict,
    left: Unmerged,
}

/// The entry of a side that deleted the file is `None`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Sides {
    entries: [Option<Entry>; 2],
    common: Option<Entry>,
    /// Whether an attribute or a setting keeps Git from merging it as text.
    is_never_text: bool,
    /// Whether what Git left there still exists, also if Git ignores it.
    is_there: bool,
}

/// Looks at the worktree before [`commit`](super::commit) commits what is there. What is not solved
/// has to be recorded before that commit. Otherwise nothing would say it anymore if the daemon was
/// killed after it.
pub(crate) fn undecided(
    git: &TaskGit,
    task: &Task,
    history: &History,
    left_out: &LeftOut,
) -> Result<(Option<OpenConflict>, Option<Event>), Error> {
    let Some(mut conflict) = task.base_conflict().cloned() else {
        return Ok((None, None));
    };
    let repo = git.common_dir();
    if !has_merge(repo, &conflict, &git.head()?)? {
        conflict.left_in = None;
    }
    let left = left_unmerged(git)?;
    let merges = solving(&conflict).cloned().collect();
    // Something else can be in conflict too, such as a commit that is picked.
    let event = if left.is_empty() || !git.is_merging_as(&Expected { merges })? {
        None
    } else {
        git.read_to_replace(&history.expected())?;
        git.add_changes(left_out)?;
        let tree = git.git(["write-tree"]).text()?;
        let conflict = not_solved(repo, &conflict, tree.trim(), &left)?;
        conflict.map(|conflict| Event::UpdateConflicted(Box::new(conflict)))
    };
    Ok((Some(OpenConflict { conflict, left }), event))
}

fn left_unmerged(git: &TaskGit) -> Result<Unmerged, Error> {
    let listed = git.git_with_its_index(&["ls-files", "--unmerged", "-z"]);
    let mut unmerged = { unmerged(&listed.entries()?) }
        .ok_or_else(|| Error::git("ls-files", "unexpected output"))?;
    if !unmerged.is_empty() {
        note_never_text(git, &mut unmerged)?;
    }
    for (path, sides) in &mut unmerged {
        let path = git.worktree().join(path);
        sides.is_there = { sides.left_by_git() }.is_some_and(|by_git| by_git.is_at(&path));
    }
    Ok(unmerged)
}

/// Reads `<mode> <object> <stage>\t<path>`. The stages 2 and 3 are those of the sides.
fn unmerged(entries: &[String]) -> Option<Unmerged> {
    let mut paths = Unmerged::new();
    for entry in entries {
        let (about, path) = entry.split_once('\t')?;
        let mut about = about.split(' ');
        let (mode, object, stage) = (about.next()?, about.next()?, about.next()?);
        let sides = paths.entry(path.to_owned()).or_default();
        let entry = Some(Entry::new(mode, object));
        match stage {
            "1" => sides.common = entry,
            "2" => sides.entries[0] = entry,
            "3" => sides.entries[1] = entry,
            _ => return None,
        }
    }
    Some(paths)
}

/// The attribute `merge` and the setting can name a program for merging. Git merges as text if
/// nobody has configured that program.
fn note_never_text(git: &TaskGit, unmerged: &mut Unmerged) -> Result<(), Error> {
    let is_never_text = |merge: &str| match merge {
        "set" | "text" => Ok(false),
        "unset" | "binary" => Ok(true),
        name => {
            let driver = git.git(["config", &format!("merge.{name}.driver")]);
            driver.line().map(|driver| driver.is_some())
        }
    };
    let default = git.git(["config", "merge.default"]).line()?;
    let default = default.map_or(Ok(false), |name| is_never_text(&name))?;
    // The arguments of a program have a limit.
    let paths: Vec<String> = unmerged.keys().cloned().collect();
    for paths in paths.chunks(200) {
        let asked = git.git(["check-attr", "-z", "merge", "--"]).args(paths);
        let told = asked.entries()?;
        if told.len() != 3 * paths.len() {
            return Err(Error::git("check-attr", "unexpected output"));
        }
        for (path, about) in paths.iter().zip(told.chunks(3)) {
            let is_never_text = match &*about[2] {
                "unspecified" => default,
                merge => is_never_text(merge)?,
            };
            if let Some(sides) = unmerged.get_mut(path) {
                sides.is_never_text = is_never_text;
            }
        }
    }
    Ok(())
}

pub(super) fn unsolved(
    repo: &Path,
    history: &History,
    commit: &str,
    open: &OpenConflict,
) -> Result<Option<UpdateConflict>, Error> {
    let OpenConflict { conflict, left } = open;
    if { history.update.as_ref() }.is_some_and(|update| update.base.is_some()) {
        // The base branch can have another history since nook merged it.
        return Ok(None);
    }
    if !has_merge(repo, conflict, commit)? {
        return Ok(Some(UpdateConflict {
            commit: commit.to_owned(),
            left_in: None,
            ..conflict.clone()
        }));
    }
    not_solved(repo, conflict, commit, left)
}

fn not_solved(
    repo: &Path,
    conflict: &UpdateConflict,
    commit: &str,
    left: &Unmerged,
) -> Result<Option<UpdateConflict>, Error> {
    let mut files = files_left(repo, conflict, commit, left)?;
    if let Some(before) = &conflict.left_in {
        files.extend(not_changed(repo, conflict, before, commit)?);
    }
    let files: Vec<String> = files.into_iter().collect();
    // The commit of the conflict stays that of before the merge.
    Ok((!files.is_empty()).then(|| UpdateConflict {
        files,
        left_in: Some(commit.to_owned()),
        not_asked: None,
        ..conflict.clone()
    }))
}

/// Merging any of these can solve the `conflict`: they have the same files.
fn solving(conflict: &UpdateConflict) -> impl Iterator<Item = &String> {
    let base = &conflict.built_on;
    std::iter::once(&base.start).chain(&base.from_github)
}

fn has_merge(repo: &Path, conflict: &UpdateConflict, commit: &str) -> Result<bool, Error> {
    for solves in solving(conflict) {
        if has_commit(repo, solves)? && is_ancestor(repo, solves, commit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn files_left(
    repo: &Path,
    conflict: &UpdateConflict,
    commit: &str,
    left: &Unmerged,
) -> Result<BTreeSet<String>, Error> {
    let now = entries(repo, commit)?;
    let mut sides = Vec::new();
    for side in [&conflict.commit, &conflict.built_on.start] {
        // Git removes a commit that no branch has anymore, for example after a rebase.
        if has_commit(repo, side)? {
            sides.push(entries(repo, side)?);
        }
    }
    let mut files = BTreeSet::new();
    for (path, sides) in left {
        if sides.is_as_left(now.get(path)) && !sides.get_markers(repo)? {
            files.insert(line(path));
        }
    }
    let is_named = |path: &str| conflict.files.contains(&line(path)) || left.contains_key(path);
    let paths: Vec<_> = now.keys().filter(|path| is_named(path)).cloned().collect();
    let shortest = shortest_marker(repo, commit, &paths)?;
    let mut known = BTreeSet::new();
    for (path, entry) in sides.iter().flatten() {
        if is_named(path) {
            known.extend(marked(&entry.text(repo)?, shortest));
        }
    }
    for (path, entry) in &now {
        if is_named(path) && !marked(&entry.text(repo)?, shortest).is_subset(&known) {
            files.insert(line(path));
        }
    }
    Ok(files)
}

/// The default of the attribute `conflict-marker-size`.
const MARKER: usize = 7;

/// Reads the length from the attributes in `commit`, but never returns more than usual.
fn shortest_marker(repo: &Path, commit: &str, paths: &[String]) -> Result<usize, Error> {
    let mut shortest = MARKER;
    for paths in paths.chunks(200) {
        let asked = git(repo, ["check-attr", "-z", "conflict-marker-size", "--"]).args(paths);
        // Git wants a worktree, and then does not look there.
        let asked = asked.env("GIT_WORK_TREE", ".").attributes_from(commit);
        let told = asked.entries()?;
        // Each is the path, the name of the attribute, and its value.
        let lengths = told
            .chunks(3)
            .filter_map(|about| about.get(2)?.parse().ok());
        shortest = lengths.filter(|&it| it > 0).fold(shortest, usize::min);
    }
    Ok(shortest)
}

/// Returns all files if the repository does not have `before` anymore, which is a commit or a tree.
fn not_changed(
    repo: &Path,
    conflict: &UpdateConflict,
    before: &str,
    commit: &str,
) -> Result<Vec<String>, Error> {
    let files = conflict.files.iter().cloned();
    if !has_commit(repo, before)? {
        return Ok(files.collect());
    }
    let named = |commit| -> Result<BTreeMap<String, Entry>, Error> {
        let entries = entries(repo, commit)?.into_iter();
        Ok(entries.map(|(path, it)| (line(&path), it)).collect())
    };
    let (before, now) = (named(before)?, named(commit)?);
    let same = files.filter(|file| before.get(file) == now.get(file));
    Ok(same.collect())
}

const FIRST_BYTES: usize = 8000;

impl Sides {
    /// What Git leaves there if it writes no markers. `None` if both sides have nothing.
    fn left_by_git(&self) -> Option<&Entry> {
        self.entries.iter().flatten().next()
    }

    /// Whether the commit, which has `now`, has what Git left.
    fn is_as_left(&self, now: Option<&Entry>) -> bool {
        // Both sides can have given another name to a file.
        let Some(by_git) = self.left_by_git() else {
            return false;
        };
        // Git leaves an ignored file out of the commit.
        let Some(now) = now else {
            return self.is_there;
        };
        let [ours, theirs] = self
            .entries
            .each_ref()
            .map(|it| it.as_ref().map(|it| &it.object));
        // Git merges the mode by itself if the content is in conflict, so it can be of either side.
        let is_about_mode = ours == theirs;
        now.object == by_git.object && (!is_about_mode || now.mode == by_git.mode)
    }

    /// Git writes markers only if both files and the common one are text and the files differ. A
    /// file with a zero byte at its beginning is no text for Git.
    fn get_markers(&self, repo: &Path) -> Result<bool, Error> {
        let [Some(ours), Some(theirs)] = &self.entries else {
            return Ok(false);
        };
        let are_files = ours.is_file() && theirs.is_file();
        if self.is_never_text || !are_files || ours.object == theirs.object {
            return Ok(false);
        }
        for version in [ours, theirs].into_iter().chain(&self.common) {
            if version
                .text(repo)?
                .iter()
                .take(FIRST_BYTES)
                .any(|it| *it == 0)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    /// As Git writes it, such as `100755`.
    mode: String,
    object: String,
}

impl Entry {
    fn new(mode: &str, object: &str) -> Self {
        Self {
            mode: mode.to_owned(),
            object: object.to_owned(),
        }
    }

    fn is_file(&self) -> bool {
        self.mode.starts_with("100")
    }

    /// A directory can have taken the place of a file, and a submodule is a directory.
    fn is_at(&self, path: &Path) -> bool {
        let is_module = self.mode == "160000";
        fs::symlink_metadata(path).is_ok_and(|there| there.is_dir() == is_module)
    }

    fn text(&self, repo: &Path) -> Result<Vec<u8>, Error> {
        if !self.is_file() {
            return Ok(Vec::new());
        }
        git(repo, ["cat-file", "blob", &self.object]).bytes()
    }
}

/// `commit` can also be a tree.
fn entries(repo: &Path, commit: &str) -> Result<BTreeMap<String, Entry>, Error> {
    let entries = git(repo, ["ls-tree", "-r", "-z", "--full-tree", commit]).entries()?;
    // Each is `<mode> <type> <object>\t<path>`.
    let read = |entry: &String| {
        let (about, path) = entry.split_once('\t')?;
        let mut about = about.split(' ');
        let (mode, object) = (about.next()?, about.nth(1)?);
        Some((path.to_owned(), Entry::new(mode, object)))
    };
    { entries.iter().map(read) }
        .collect::<Option<_>>()
        .ok_or_else(|| Error::git("ls-tree", "unexpected output"))
}

struct Open {
    at: usize,
    length: usize,
    has_both: bool,
}

/// From the line with `<<<<<<<` to that with `>>>>>>>`, with one of `=======` in between. One block
/// can be in another one. All three markers have the same length, which is at least `shortest`.
fn marked(text: &[u8], shortest: usize) -> BTreeSet<Vec<u8>> {
    let mut blocks = BTreeSet::new();
    let mut open: Vec<Open> = Vec::new();
    let mut at = 0;
    let marker = |line, sign| marker(line, sign).filter(|&length| length >= shortest);
    for full in text.split_inclusive(|&byte| byte == b'\n') {
        let end = at + full.len();
        let line = full.strip_suffix(b"\n").unwrap_or(full);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(length) = marker(line, b'<') {
            open.push(Open {
                at,
                length,
                has_both: false,
            });
        } else if let Some(length) = marker(line, b'=').filter(|&length| length == line.len()) {
            // A line of a side can look like the beginning of a block with other markers.
            if let Some(last) = open.iter_mut().rfind(|it| it.length == length) {
                last.has_both = true;
            }
        } else if let Some(length) = marker(line, b'>')
            // A block that is not complete was a line of a side.
            && let Some(last) = open.iter().rposition(|it| it.has_both && it.length == length)
        {
            blocks.insert(text[open[last].at..end].to_vec());
            open.truncate(last);
        }
        at = end;
    }
    blocks
}

/// The marker can be alone or with a name after it.
fn marker(line: &[u8], sign: u8) -> Option<usize> {
    let length = line.iter().take_while(|&&byte| byte == sign).count();
    let is_marker = line.get(length).is_none_or(|&byte| byte == b' ');
    is_marker.then_some(length)
}

#[cfg(test)]
mod tests;
