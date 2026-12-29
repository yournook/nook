//! Looking for conflicts between the tasks of a project with Git.
//!
//! The files of a task whose agent works are first written to a commit that only this look has. Git
//! works [apart](TaskGit::apart) from the repository for all of it, so no file, no ref, and no lock
//! there changes, and no program starts that somebody has put into the settings.

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{About, Conflict, FoundConflicts, LookedTask, Merges, NotKnown, Rules, Side, pairs};
use crate::Error;
use crate::by_hand::refs_of_base;
use crate::error::describe;
use crate::git::{Git, STATUS, git, is_merged};
use crate::prepared::made::{LeftOut, is_below};
use crate::task::{Task, TaskId};
use crate::task_git::{TaskGit, apart, file_error};
use crate::task_run::plain::first_filter;

/// How many bytes the new and changed files of one task may have together. Nook writes them to its
/// own directory for a moment.
const MAX_BYTES: u64 = 100_000_000;

/// What merges do that name no program. Git merges a file with any other value of the attribute
/// `merge` with a program of the settings.
const KNOWN_MERGES: [&str; 6] = ["unspecified", "unset", "set", "text", "binary", "union"];

/// What to compare of a task.
#[derive(Debug)]
pub(crate) struct Subject {
    /// The commit at which its branch started. It can have the changes of earlier tasks.
    pub(crate) start: Option<String>,
    pub(crate) changes: Own,
}

/// Where the changes of a task are.
#[derive(Debug)]
pub(crate) enum Own {
    Commit(String),
    Worktree {
        path: PathBuf,
        branch: String,
        /// What is there and no change.
        left_out: LeftOut,
    },
}

/// One look at the tasks of a project.
#[derive(Debug)]
pub(crate) struct Look<'a> {
    /// The Git directory of the repository.
    pub(crate) repo: &'a Path,
    /// An empty directory for whatever this writes.
    pub(crate) dir: &'a Path,
    /// The name of the base branch.
    pub(crate) base: &'a str,
    /// All tasks of the project.
    pub(crate) tasks: &'a BTreeMap<TaskId, Task>,
    /// Those that have changes, ordered by ID, or why nobody can tell where these are.
    pub(crate) subjects: Vec<(TaskId, Result<Subject, Error>)>,
}

impl Look<'_> {
    /// Compares the changes of each two tasks, and those of each task with the base branch. A pair
    /// that is in `last` is not merged again. Returns what was found by a look that began `now`, and
    /// the merges for the next one.
    ///
    /// # Errors
    ///
    /// Fails if nothing can be compared. If only one task or one pair cannot, what was found says so.
    pub(crate) fn run(
        self,
        now: SystemTime,
        last: &Merges,
    ) -> Result<(FoundConflicts, Merges), Error> {
        apart::share_objects(self.dir, self.repo)?;
        let own = self.dir.join("merges");
        apart::create_dir(&own, git(self.repo, [""; 0]), self.repo)?;
        let base = Side {
            commit: self.base_commit(&own)?,
            start: None,
        };
        let mut found = FoundConflicts {
            looked_at: Some(now),
            base: self.base.to_owned(),
            ..FoundConflicts::default()
        };
        let mut sides = BTreeMap::new();
        for (task, subject) in &self.subjects {
            let task = *task;
            let side = subject.as_ref().map_err(describe);
            let side = side.and_then(|subject| {
                let side = self.side(&own, &base.commit, task, subject);
                Ok((subject, side.map_err(|error| describe(&error))?))
            });
            match side {
                Ok((subject, side)) => {
                    let commit = match &subject.changes {
                        Own::Commit(commit) => Some(commit.clone()),
                        Own::Worktree { .. } => None,
                    };
                    found.tasks.push(LookedTask { task, commit });
                    sides.extend(side.map(|side| (task, side)));
                }
                Err(why) => found.not_known.push(NotKnown {
                    about: About::Task(task),
                    why,
                }),
            }
        }
        let rules = Rules {
            base: base.commit.clone(),
            settings: apart::settings_of(&own)?,
        };
        let last = Some(last).filter(|last| is_same(&own, &last.rules, &rules));
        let mut merges = Merges {
            rules,
            files: HashMap::new(),
        };
        for pair @ (task, with) in pairs(self.tasks, &sides) {
            let other = with.map_or(&base, |with| &sides[&with]);
            let both = [sides[&task].clone(), other.clone()];
            let compared = match last.and_then(|last| last.files.get(&both)) {
                Some(files) => Ok(files.clone()),
                None => compare(&own, &base.commit, &both),
            };
            match compared {
                Ok(files) => {
                    found.conflicts.extend(Conflict::new(pair, &files));
                    merges.files.insert(both, files);
                }
                Err(error) => found.not_known.push(NotKnown {
                    about: with.map_or(About::Base(task), |with| About::Tasks(task, with)),
                    why: describe(&error),
                }),
            }
        }
        Ok((found, merges))
    }

    /// The last commit of the base branch that the repository has: the one on GitHub as it was
    /// fetched last, unless the branch here has more.
    fn base_commit(&self, own: &Path) -> Result<String, Error> {
        let known = refs_of_base(self.repo, self.base)?;
        let newest = match &known[..] {
            [] => {
                let base = self.base;
                return Err(Error::other(format!("there is no branch {base:?}")));
            }
            [here, fetched] if here != fetched => {
                let newest = ["merge-base", "--independent", here, fetched];
                let newest = apart::git_at(own).args(newest).text()?;
                let newest: Vec<_> = newest.lines().collect();
                // Each has commits that the other one lacks.
                if newest.len() > 1 {
                    fetched.clone()
                } else {
                    newest.concat()
                }
            }
            [any, ..] => any.clone(),
        };
        Ok(newest)
    }

    /// The changes of a task. `None` if it has changed nothing.
    fn side(
        &self,
        own: &Path,
        base: &str,
        id: TaskId,
        subject: &Subject,
    ) -> Result<Option<Side>, Error> {
        side_of(
            own,
            base,
            self.commit_of(id, subject)?,
            subject.start.as_deref(),
        )
    }

    /// What a task has now as a commit.
    fn commit_of(&self, id: TaskId, subject: &Subject) -> Result<String, Error> {
        match &subject.changes {
            Own::Commit(commit) => Ok(commit.clone()),
            Own::Worktree {
                path,
                branch,
                left_out,
            } => {
                let index = self.dir.join(format!("index-{id}"));
                let git = TaskGit::reopen_as_it_is(id, self.repo, path, index)?;
                let before = checked_out(&git, branch)?;
                let own = self.dir.join(id.to_string());
                let commit = write_commit(&git, &own, &before, left_out)?;
                if checked_out(&git, branch)? != before {
                    return Err(Error::other("its branch moved while Nook looked"));
                }
                Ok(commit)
            }
        }
    }
}

/// Whether merges with the rules `last` give the same as with `now`. If Git cannot tell, they may not.
fn is_same(own: &Path, last: &Rules, now: &Rules) -> bool {
    let attributes = ":(glob)**/.gitattributes";
    let differ = ["diff-tree", "--quiet", "-r"];
    let same_base = || {
        let differ = { apart::git_at(own).args(differ) }.args([&last.base, &now.base]);
        let differ = differ.args(["--", attributes]).output();
        differ.is_ok_and(|output| output.status.success())
    };
    last.settings == now.settings && (last.base == now.base || same_base())
}

/// What `commit` has that is not in `base`, and not in the commit at which its branch started, `start`.
/// `None` if that is nothing.
fn side_of(
    own: &Path,
    base: &str,
    commit: String,
    start: Option<&str>,
) -> Result<Option<Side>, Error> {
    // The last commit that it shares with a merge of the other two.
    let shared = apart::git_at(own).args(["merge-base", &commit, base]);
    let start = shared.args(start).text()?.trim().to_owned();
    Ok((commit != start).then_some(Side {
        commit,
        start: Some(start),
    }))
}

/// The files in conflict between the own changes of both sides.
///
/// If they started with different commits, the own changes of one can also conflict with what the
/// other one started with. That is only so if they are merged from the start of that one's own, so a
/// file counts if it is in conflict from both starts.
fn compare(own: &Path, base: &str, sides: &[Side; 2]) -> Result<Vec<String>, Error> {
    let [one, other] = sides;
    let first = merge(own, base, other.start.as_deref(), [one, other]);
    if first.as_ref().is_ok_and(Vec::is_empty) || one.start == other.start {
        return first;
    }
    let second = merge(own, base, one.start.as_deref(), [other, one]);
    if second.as_ref().is_ok_and(Vec::is_empty) {
        return second;
    }
    let (mut files, second) = (first?, second?);
    files.retain(|file| second.contains(file));
    Ok(files)
}

/// Merges two commits as if both had begun at `start`, or where Git finds that they did, and returns
/// the files in conflict. Fails if Git alone cannot say what comes of it: if a file needs a program,
/// or if it names no file for a conflict, such as one about submodules, whose commits it does not
/// have here.
fn merge(
    own: &Path,
    base: &str,
    start: Option<&str>,
    [ours, theirs]: [&Side; 2],
) -> Result<Vec<String>, Error> {
    let merge = ["merge-tree", "--write-tree", "--name-only"];
    let merge = { apart::git_at(own) }.attributes_from(base).args(merge);
    let merge = merge.args(start.map(|start| format!("--merge-base={start}")));
    let mut merge = merge.args(["--messages", "-z", &ours.commit, &theirs.commit]);
    let output = merge.output()?;
    if !is_merged(&output) {
        return Err(merge.failure(&output));
    }
    let merged = Merged::read(&output.stdout);
    let merged = merged.ok_or_else(|| merge.failed("Nook cannot read what it printed"))?;
    ensure_no_driver(own, base, &merged.both_changed)?;
    if output.status.success() || !merged.files.is_empty() {
        return Ok(merged.files);
    }
    Err(Error::other(match merged.submodules.first() {
        Some(submodule) => format!("both have another commit of the submodule {submodule}"),
        None => "there is a conflict for which Git names no file".to_owned(),
    }))
}

/// Fails if a program is to merge one of the files at `paths`. Git has merged it as a text instead.
fn ensure_no_driver(own: &Path, base: &str, paths: &[Vec<u8>]) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let drivers = ["check-attr", "-z", "--stdin", "merge"];
    let drivers = apart::git_at(own).attributes_from(base).args(drivers);
    let drivers = drivers.input(write_list(own, paths)?).entries()?;
    for driver in drivers.chunks(3) {
        if let [path, _, value] = driver
            && !KNOWN_MERGES.contains(&&**value)
        {
            return Err(Error::other(format!(
                "{path} needs the merge driver {value:?}"
            )));
        }
    }
    Ok(())
}

/// What `git merge-tree` made of two commits.
#[derive(Debug, Default, PartialEq, Eq)]
struct Merged {
    /// The files in conflict that are no submodules.
    files: Vec<String>,
    /// The submodules in conflict.
    submodules: Vec<String>,
    /// The files that both sides have changed, so that Git merged what is in them.
    both_changed: Vec<Vec<u8>>,
}

impl Merged {
    /// Reads what `git merge-tree --name-only --messages -z` printed: the tree, the files in conflict,
    /// an empty entry, and then of each message the number of its paths, these, its kind, and its text.
    /// `None` if it is anything else.
    fn read(printed: &[u8]) -> Option<Self> {
        let mut entries = printed.split(|&byte| byte == 0);
        let text = |entry: &[u8]| String::from_utf8_lossy(entry).into_owned();
        let mut merged = Self::default();
        let _tree = entries.next()?;
        let files = entries.by_ref().take_while(|entry| !entry.is_empty());
        merged.files = files.map(text).collect();
        while let Some(count) = entries.next().filter(|entry| !entry.is_empty()) {
            let count = std::str::from_utf8(count).ok()?.parse().ok()?;
            let paths: Vec<_> = entries.by_ref().take(count).collect();
            let (kind, _text) = (entries.next()?, entries.next()?);
            if kind == b"Auto-merging" {
                let paths = paths.into_iter().map(<[u8]>::to_vec);
                merged.both_changed.extend(paths);
            } else if kind.starts_with(b"CONFLICT (submodule") {
                merged.submodules.extend(paths.into_iter().map(text));
            }
        }
        let submodules = &merged.submodules;
        merged.files.retain(|file| !submodules.contains(file));
        Some(merged)
    }
}

/// Makes a commit that is the same each time for the same files and parents.
fn commit_tree(git: Git, tree: &str, parents: &[String]) -> Result<String, Error> {
    let mut git = git.args(["commit-tree", tree, "-m", "what a task has now"]);
    for parent in parents {
        git = git.args(["-p", parent]);
    }
    for who in ["AUTHOR", "COMMITTER"] {
        git = git
            .env(&format!("GIT_{who}_NAME"), "Nook")
            .env(&format!("GIT_{who}_EMAIL"), "nook@localhost")
            .env(&format!("GIT_{who}_DATE"), "@0 +0000");
    }
    Ok(git.text()?.trim().to_owned())
}

/// The commit that is checked out, and those that are being merged into it. Fails unless `branch` is
/// checked out: whatever else is there is not what the task has.
fn checked_out(git: &TaskGit, branch: &str) -> Result<Vec<String>, Error> {
    let head = git.git(["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"]);
    let head = head.text()?;
    let (commit, name) = head.trim().split_once('\n').unwrap_or_default();
    if name.strip_prefix("refs/heads/") != Some(branch) {
        return Err(Error::other(format!(
            "its worktree is not on the branch {branch}"
        )));
    }
    let merging = apart::read_file(&git.git_dir().join("MERGE_HEAD"))?;
    let merging = merging.unwrap_or_default();
    let merging = String::from_utf8_lossy(&merging);
    let commits = [commit].into_iter().chain(merging.lines());
    Ok(commits.map(str::to_owned).collect())
}

/// Writes the files of the worktree of `git` to a commit on `parents`, the first of which is checked
/// out, with a new Git directory `own`. Returns that one if nothing differs from it.
fn write_commit(
    git: &TaskGit,
    own: &Path,
    parents: &[String],
    left_out: &LeftOut,
) -> Result<String, Error> {
    let head = &parents[0];
    let git = git.apart(own, head)?;
    git.ensure_shows_all()?;
    let left_out = left_out.paths_in(git.worktree());
    let status = git
        .git(STATUS)
        .args(["--ignore-submodules=dirty"])
        .bytes()?;
    let entries = status.split(|&byte| byte == 0);
    let entries: Vec<_> = { entries.filter_map(|entry| entry.split_at_checked(3)) }
        // A repository of its own that is no submodule. A commit of the task would not have it.
        .filter(|(kind, path)| *kind != b"?? " || !path.ends_with(b"/"))
        .collect();
    // What the setup made is no change, also if the agent has staged it.
    let is_left_out = |(kind, path): &(&[u8], &[u8])| {
        let is_new = kind.contains(&b'?') || kind.contains(&b'A');
        is_new && is_below(&left_out, Path::new(OsStr::from_bytes(path)))
    };
    let (made, changed): (Vec<_>, Vec<_>) = entries.into_iter().partition(is_left_out);
    if changed.is_empty() && parents.len() == 1 {
        return Ok(head.clone());
    }
    let is_gone = |(kind, _): &(&[u8], &[u8])| kind.contains(&b'D');
    let (mut gone, changed): (Vec<_>, Vec<_>) = changed.into_iter().partition(is_gone);
    gone.extend(made);
    let [gone, changed] = [gone, changed].map(|entries| {
        let paths = entries.into_iter().map(|(_, path)| path);
        paths.collect::<Vec<_>>()
    });
    ensure_plain(&git, own, &changed)?;
    // First what is gone: a new link can be where its directory was, and Git looks at no path
    // behind a link.
    for (how, paths) in [("--force-remove", &gone), ("--add", &changed)] {
        if !paths.is_empty() {
            let update = [
                "update-index",
                "--remove",
                "--replace",
                how,
                "-z",
                "--stdin",
            ];
            git.git(update).input(write_list(own, paths)?).run()?;
        }
    }
    let tree = git.git(["write-tree"]).text()?;
    commit_tree(git.git([""; 0]), tree.trim(), parents)
}

/// Fails if Git cannot just read the files at `paths`: if they are too large, or if one needs a
/// filter.
fn ensure_plain(git: &TaskGit, dir: &Path, paths: &[&[u8]]) -> Result<(), Error> {
    let mut bytes = 0;
    let mut files = Vec::new();
    for path in paths {
        // One that is gone needs neither.
        let file = fs::symlink_metadata(git.worktree().join(OsStr::from_bytes(path)));
        if let Some(file) = file.ok().filter(fs::Metadata::is_file) {
            bytes += file.len();
            files.push(*path);
        }
    }
    if bytes > MAX_BYTES {
        return Err(Error::other(format!(
            "its new and changed files have more than {} MB",
            MAX_BYTES / 1_000_000
        )));
    }
    if files.is_empty() {
        return Ok(());
    }
    let filters = git.git(["check-attr", "-z", "--stdin", "filter"]);
    let filters = filters.input(write_list(dir, &files)?).entries()?;
    match first_filter(&filters) {
        Some((path, filter)) => Err(Error::other(format!("{path} needs the filter {filter:?}"))),
        None => Ok(()),
    }
}

/// Writes `paths` to a file in `dir` for `git --stdin -z`.
fn write_list(dir: &Path, paths: &[impl Borrow<[u8]>]) -> Result<File, Error> {
    let list = dir.join("paths");
    let mut content = paths.join(&0);
    content.push(0);
    { fs::write(&list, content) }
        .and_then(|()| File::open(&list))
        .map_err(|error| file_error(&list, &error))
}

#[cfg(test)]
mod tests;
