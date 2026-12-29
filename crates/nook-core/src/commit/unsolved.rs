//! Whether the conflict of a task with the base branch is solved in the commit of a run.
//!
//! Only the commits say that, and never the agent. The branch has to have the commit that was to be
//! merged. Nook commits what an agent leaves, also a merge that it did not finish. So two things more
//! have to hold, or the conflict stays, with the names of the files.
//!
//! No file of the conflict may have a block of conflict markers that neither side had before. Some
//! files have such blocks on purpose, for example those of a test.
//!
//! And no file into which Git writes no markers may be committed just as one of the sides had it, if Git
//! still had it as unmerged. That is one that a side deleted, or that is not text. Git leaves that of
//! one side there, so nobody can tell whether somebody decided for it. In every other file, the markers
//! are gone only if somebody took them out, also if they threw one side away. Only the index says what
//! is unmerged, and the commit replaces that. So a file that was not solved stays that until somebody
//! changes it, or until a person approves the task.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::Error;
use crate::bases::{has_commit, is_ancestor};
use crate::earlier::event::UpdateConflict;
use crate::git::git;
use crate::github::line;
use crate::task::Task;
use crate::task::history::History;
use crate::task_git::TaskGit;

/// The paths that were unmerged in the worktree before Nook committed what is there.
pub(super) type Unmerged = BTreeMap<String, Sides>;

/// What the two sides have at a path that is unmerged. One that deleted the file has nothing.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Sides {
    entries: [Option<Entry>; 2],
    /// What was there before both, if anything was.
    common: Option<Entry>,
    /// Whether an attribute or a setting keeps Git from merging it as text.
    is_never_text: bool,
}

/// What is unmerged in the worktree of `task`, if it has a conflict with the base branch.
pub(super) fn left_unmerged(git: &TaskGit, task: &Task) -> Result<Unmerged, Error> {
    if task.base_conflict().is_none() {
        return Ok(Unmerged::new());
    }
    let listed = git.git_with_its_index(&["ls-files", "--unmerged", "-z"]);
    let mut unmerged = { unmerged(&listed.entries()?) }
        .ok_or_else(|| Error::git("ls-files", "unexpected output"))?;
    if !unmerged.is_empty() {
        note_never_text(git, &mut unmerged)?;
    }
    Ok(unmerged)
}

/// Reads `<mode> <object> <stage>\t<path>` of each entry. The stages 2 and 3 are those of the sides.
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

/// Notes which of the `unmerged` files Git does not merge as text, whatever is in them. Every value of
/// the attribute `merge` but these can be the name of a program, and so can the setting.
fn note_never_text(git: &TaskGit, unmerged: &mut Unmerged) -> Result<(), Error> {
    let default = git.git(["config", "merge.default"]).line()?;
    // The arguments of a program have a limit.
    let paths: Vec<String> = unmerged.keys().cloned().collect();
    for paths in paths.chunks(200) {
        let asked = git.git(["check-attr", "-z", "merge", "--"]).args(paths);
        let told = asked.entries()?;
        if told.len() != 3 * paths.len() {
            return Err(Error::git("check-attr", "unexpected output"));
        }
        for (path, about) in paths.iter().zip(told.chunks(3)) {
            let is_text = match &*about[2] {
                "unspecified" => default.is_none(),
                value => value == "set" || value == "text",
            };
            if let Some(sides) = unmerged.get_mut(path) {
                sides.is_never_text = !is_text;
            }
        }
    }
    Ok(())
}

/// The conflict with the base branch that `task` had and still has with `commit`. `left` is what was
/// unmerged before that was committed.
pub(super) fn unsolved(
    repo: &Path,
    task: &Task,
    history: &History,
    commit: &str,
    left: &Unmerged,
) -> Result<Option<UpdateConflict>, Error> {
    let Some(conflict) = task.base_conflict() else {
        return Ok(None);
    };
    if { history.update.as_ref() }.is_some_and(|update| update.base.is_some()) {
        // Nook has just merged the base branch, which can have another history by now.
        return Ok(None);
    }
    if !has_merge(repo, conflict, commit)? {
        return Ok(Some(UpdateConflict {
            commit: commit.to_owned(),
            is_merged: false,
            ..conflict.clone()
        }));
    }
    let mut files = files_left(repo, conflict, commit, left)?;
    if conflict.is_merged {
        files.extend(not_changed(repo, conflict, task.commit.as_deref(), commit)?);
    }
    let files: Vec<String> = files.into_iter().collect();
    // Its commit stays that of before the merge, because the next one is compared with that.
    Ok((!files.is_empty()).then(|| UpdateConflict {
        files,
        is_merged: true,
        not_asked: None,
        ..conflict.clone()
    }))
}

/// Whether `commit` has the commit with which there is the `conflict`.
fn has_merge(repo: &Path, conflict: &UpdateConflict, commit: &str) -> Result<bool, Error> {
    let base = &conflict.built_on;
    for solves in std::iter::once(&base.start).chain(&base.from_github) {
        if has_commit(repo, solves)? && is_ancestor(repo, solves, commit)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The files in which the `conflict` is not solved in `commit`, which has the merge.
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
        // Both sides can have given another name to a file, and nobody wants the old one back.
        let is_gone = sides.entries.iter().all(Option::is_none);
        let object = |entry: Option<&Entry>| entry.map(|entry| entry.object.clone());
        let now = object(now.get(path));
        let is_as_a_side = { sides.entries.iter() }.any(|side| object(side.as_ref()) == now);
        if !is_gone && is_as_a_side && !sides.get_markers(repo)? {
            files.insert(line(path));
        }
    }
    let is_named = |path: &str| conflict.files.contains(&line(path)) || left.contains_key(path);
    let mut known = BTreeSet::new();
    for (path, entry) in sides.iter().flatten() {
        if is_named(path) {
            known.extend(marked(&entry.text(repo)?));
        }
    }
    for (path, entry) in &now {
        if is_named(path) && !marked(&entry.text(repo)?).is_subset(&known) {
            files.insert(line(path));
        }
    }
    Ok(files)
}

/// The files of the `conflict`, whose merge the branch has, that are in `commit` as they were
/// `before`, in the last commit that was recorded. All of them if nobody can tell that.
fn not_changed(
    repo: &Path,
    conflict: &UpdateConflict,
    before: Option<&str>,
    commit: &str,
) -> Result<Vec<String>, Error> {
    let files = conflict.files.iter().cloned();
    let Some(before) = before else {
        return Ok(files.collect());
    };
    if !has_commit(repo, before)? {
        return Ok(files.collect());
    }
    let objects = |commit| -> Result<BTreeMap<String, String>, Error> {
        let entries = entries(repo, commit)?.into_iter();
        Ok(entries.map(|(path, it)| (line(&path), it.object)).collect())
    };
    let (before, now) = (objects(before)?, objects(commit)?);
    let same = files.filter(|file| before.get(file) == now.get(file));
    Ok(same.collect())
}

/// How much of a file Git looks at to find out whether it is text.
const FIRST_BYTES: usize = 8000;

impl Sides {
    /// Whether Git writes markers into the file if these are in conflict. Only two files of text that
    /// differ get some, if the common one was text too. A file with a zero byte at its beginning is no
    /// text for Git. If only the modes are in conflict, there is nothing to put markers around.
    fn get_markers(&self, repo: &Path) -> Result<bool, Error> {
        let [Some(ours), Some(theirs)] = &self.entries else {
            return Ok(false);
        };
        let are_files = ours.is_file && theirs.is_file;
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

/// What a commit or the index has at a path.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    /// A link and a submodule are no file.
    is_file: bool,
    object: String,
}

impl Entry {
    fn new(mode: &str, object: &str) -> Self {
        Self {
            is_file: mode.starts_with("100"),
            object: object.to_owned(),
        }
    }

    /// What Git can have written markers into, which is nothing if it is no file.
    fn text(&self, repo: &Path) -> Result<Vec<u8>, Error> {
        if !self.is_file {
            return Ok(Vec::new());
        }
        git(repo, ["cat-file", "blob", &self.object]).bytes()
    }
}

/// Everything in `commit` by its path.
fn entries(repo: &Path, commit: &str) -> Result<BTreeMap<String, Entry>, Error> {
    let entries = git(repo, ["ls-tree", "-r", "-z", "--full-tree", commit]).entries()?;
    let read = |entry: &String| {
        let (about, path) = entry.split_once('\t')?;
        Some((path.to_owned(), Entry::new(about, about.split(' ').nth(2)?)))
    };
    { entries.iter().map(read) }
        .collect::<Option<_>>()
        .ok_or_else(|| Error::git("ls-tree", "unexpected output"))
}

/// A block of conflict markers whose end is not found yet.
struct Open {
    /// Where it begins.
    at: usize,
    /// How long each of its markers is.
    length: usize,
    /// Whether its second side has begun.
    has_both: bool,
}

/// Every complete block of conflict markers in `text`, from the line with `<<<<<<<` to that with
/// `>>>>>>>`, with one of `=======` in between. One block can be in another one. The attribute
/// `conflict-marker-size` can make all three longer.
fn marked(text: &[u8]) -> BTreeSet<Vec<u8>> {
    let mut blocks = BTreeSet::new();
    let mut open: Vec<Open> = Vec::new();
    let mut at = 0;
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
            if let Some(last) = open.last_mut()
                && last.length == length
            {
                last.has_both = true;
            }
        } else if let Some(length) = marker(line, b'>')
            // One that is not complete was only a line of a side.
            && let Some(last) = open.iter().rposition(|it| it.has_both && it.length == length)
        {
            blocks.insert(text[open[last].at..end].to_vec());
            open.truncate(last);
        }
        at = end;
    }
    blocks
}

/// How long the marker of this `sign` is that `line` has, alone or with a name after it.
fn marker(line: &[u8], sign: u8) -> Option<usize> {
    let length = line.iter().take_while(|&&byte| byte == sign).count();
    let is_marker = length >= 7 && line.get(length).is_none_or(|&byte| byte == b' ');
    is_marker.then_some(length)
}

#[cfg(test)]
mod tests;
