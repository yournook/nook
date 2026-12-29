//! Looking for conflicts between the tasks of a project with Git.
//!
//! The files of a task whose agent works are first written to a commit that only this look has. Git
//! works [apart](TaskGit::apart) from the repository for all of it, so no file, no ref, and no lock
//! there changes, and no program starts that somebody has put into the settings.
//!
//! A look may not get to everything. So it begins with the pairs whose last turn is the longest ago,
//! and reads a task only once one of its pairs has its turn.

mod merge;

use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use self::merge::Merger;
use super::{
    About, Conflict, FoundConflicts, Kept, LookedTask, Merges, NotKnown, Rules, Side, Signs, pairs,
};
use crate::Error;
use crate::by_hand::refs_of_base;
use crate::error::describe;
use crate::git::{Git, STATUS, git, limit};
use crate::prepared::made::{LeftOut, is_below};
use crate::task::{Task, TaskId};
use crate::task_git::{TaskGit, apart, file_error};
use crate::task_run::plain::first_filter;

/// How many bytes the new and changed files of one task may have together. Nook writes them to its
/// own directory for a moment.
const MAX_BYTES: u64 = 100_000_000;

/// The same for all tasks of a look together. Two tasks of [`MAX_BYTES`] fit, so each pair can be
/// compared once it is the first.
pub(crate) const ROOM: u64 = 2 * MAX_BYTES;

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
    /// Those that have changes, or why nobody can tell where these are.
    pub(crate) subjects: BTreeMap<TaskId, Result<Subject, Error>>,
    /// Their signs from before anything of them is read.
    pub(crate) signs: &'a Signs,
    /// How many bytes this may write for all worktrees together, such as [`ROOM`].
    pub(crate) room: u64,
}

impl Look<'_> {
    /// Compares the changes of each two tasks, and those of each task with the base branch. What is in
    /// `last` is neither read nor merged again. Returns what was found by a look that began `now`, and
    /// what the next one needs.
    ///
    /// # Errors
    ///
    /// Fails if nothing can be compared. If only one task or one pair cannot, what was found says so.
    pub(crate) fn run(
        &self,
        now: SystemTime,
        last: &Merges,
    ) -> Result<(FoundConflicts, Merges), Error> {
        apart::share_objects(self.dir, self.repo)?;
        let own = self.dir.join("merges");
        apart::create_dir(&own, git(self.repo, [""; 0]), self.repo)?;
        let base = self.base_commit(&own)?;
        let rules = Rules {
            base: base.clone(),
            settings: apart::settings_of(&own)?,
        };
        let known = is_same(&own, &last.rules, &rules).then_some(&last.files);
        let kept = (last.rules.settings == rules.settings).then_some(&last.sides);
        let mut git = Merger::new(&own, &base)?;
        let mut sides = Sides {
            look: self,
            own: &own,
            base: &base,
            room: Room::new(self.room),
            kept: kept.cloned().unwrap_or_default(),
            read: BTreeMap::new(),
            written: BTreeMap::new(),
        };
        let mut found = FoundConflicts {
            looked_at: Some(now),
            base: self.base.to_owned(),
            ..FoundConflicts::default()
        };
        let ids: Vec<_> = self.subjects.keys().copied().collect();
        let pairs = pairs(self.tasks, &ids);
        let mut turns = last.turns.next(&pairs);
        let mut files = BTreeMap::new();
        for (turn, pair) in last.turns.in_order(pairs).into_iter().enumerate() {
            let (task, with) = pair;
            let both = [Some(task), with].map(|task| match task {
                Some(task) => sides.of(task),
                None => Ok(Some(Side {
                    commit: base.clone(),
                    starts: Vec::new(),
                })),
            });
            // It had all of the time and the room. If that was not enough, it never is.
            let is_first = turn == 0;
            let both = match both {
                [Ok(Some(one)), Ok(Some(other))] => [one, other],
                both => {
                    // Nothing to compare, or nobody knows, which is said of the task.
                    let mut missed = both.iter().filter_map(|side| side.as_ref().err());
                    if is_first || missed.all(|missed| missed.had_turn) {
                        turns.had(pair);
                    }
                    continue;
                }
            };
            // Where their changes begin does not matter, or a move of the base branch would lose it.
            let commits = both.each_ref().map(|side| side.commit.clone());
            let known = known.and_then(|known| known.get(&pair));
            let compared = match known.filter(|(of, _)| *of == commits) {
                Some((_, files)) => Ok(files.clone()),
                None => { [Some(task), with].into_iter().flatten() }
                    .try_for_each(|task| sides.write(task))
                    .and_then(|()| git.compare(&both).map_err(|error| Missed::new(&error))),
            };
            if is_first
                || compared
                    .as_ref()
                    .map_or_else(|missed| missed.had_turn, |_| true)
            {
                turns.had(pair);
            }
            match compared {
                Ok(in_conflict) => {
                    found.conflicts.extend(Conflict::new(pair, &in_conflict));
                    files.insert(pair, (commits, in_conflict));
                }
                Err(missed) => found.not_known.push(NotKnown {
                    about: with.map_or(About::Base(task), |with| About::Tasks(task, with)),
                    why: missed.why,
                }),
            }
        }
        for (task, side) in sides.read {
            match side {
                Ok(_) => found.tasks.push(LookedTask {
                    task,
                    commit: self.commit(task).cloned(),
                }),
                Err(missed) => found.not_known.push(NotKnown {
                    about: About::Task(task),
                    why: missed.why,
                }),
            }
        }
        // Not in the order of their turns.
        let place = |found: &Conflict| (found.with.is_some(), found.task, found.with);
        found.conflicts.sort_by_key(place);
        found.not_known.sort_by_key(|not_known| not_known.about);
        sides
            .kept
            .retain(|task, _| self.subjects.contains_key(task));
        let merges = Merges {
            rules,
            files,
            sides: sides.kept,
            turns,
        };
        Ok((found, merges))
    }

    /// The commit of `task`, if its changes are in one.
    fn commit(&self, task: TaskId) -> Option<&String> {
        match self.subjects.get(&task) {
            Some(Ok(Subject {
                changes: Own::Commit(commit),
                ..
            })) => Some(commit),
            _ => None,
        }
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

    /// What a task has now as a commit, and the commits of the repository that this has. That is the
    /// commit itself, or its parents if it was made only for this look.
    fn commit_of(
        &self,
        id: TaskId,
        subject: &Subject,
        room: &mut Room,
    ) -> Result<(String, Vec<String>), Error> {
        match &subject.changes {
            Own::Commit(commit) => Ok((commit.clone(), vec![commit.clone()])),
            Own::Worktree {
                path,
                branch,
                left_out,
            } => {
                let index = self.dir.join(format!("index-{id}"));
                let git = TaskGit::reopen_as_it_is(id, self.repo, path, index)?;
                let before = checked_out(&git, branch)?;
                let own = self.dir.join(id.to_string());
                let commit = write_commit(&git, &own, &before, left_out, room)?;
                if checked_out(&git, branch)? != before {
                    return Err(Error::other("its branch moved while Nook looked"));
                }
                Ok((commit, before))
            }
        }
    }
}

/// Why something was not found out.
#[derive(Debug, Clone)]
struct Missed {
    why: String,
    /// Whether that is its own fault. Otherwise the look was over or full before.
    had_turn: bool,
}

impl Missed {
    fn new(error: &Error) -> Self {
        Self {
            why: describe(error),
            had_turn: !limit::is_over(),
        }
    }
}

/// The changes of the tasks, as far as this look has read them.
struct Sides<'a> {
    look: &'a Look<'a>,
    /// The Git directory for merges.
    own: &'a Path,
    base: &'a str,
    room: Room,
    /// What holds as long as the sign of a task is the same, also for the next look.
    kept: BTreeMap<TaskId, Kept>,
    /// `None` in it stands for a task that has changed nothing.
    read: BTreeMap<TaskId, Result<Option<Side>, Missed>>,
    /// The tasks whose commit is there, or why it is not.
    written: BTreeMap<TaskId, Result<(), Missed>>,
}

impl Sides<'_> {
    /// The changes of `task`. If its sign says that they are those of the last look, no Git starts
    /// unless the base branch has moved, and nothing in the worktree is read.
    fn of(&mut self, task: TaskId) -> Result<Option<Side>, Missed> {
        if let Some(side) = self.read.get(&task) {
            return side.clone();
        }
        let sign = self.look.signs.get(&task).filter(|sign| sign.holds());
        let kept = self.kept.remove(&task);
        let side = if let Some(mut kept) = kept.filter(|kept| Some(&kept.sign) == sign) {
            // If this fails, such as for want of time, what was found with the last side still counts.
            if kept.base != self.base
                && let Ok(side) = self.side_of(task, &kept.commit, &kept.parents)
            {
                kept.side = side;
                self.base.clone_into(&mut kept.base);
            }
            let side = kept.side.clone();
            self.kept.insert(task, kept);
            Ok(side)
        } else {
            let read = self.commit_of(task).and_then(|(commit, parents)| {
                let side = self.side_of(task, &commit, &parents)?;
                if let Some(sign) = sign {
                    let kept = Kept {
                        sign: sign.clone(),
                        commit,
                        parents,
                        base: self.base.to_owned(),
                        side: side.clone(),
                    };
                    self.kept.insert(task, kept);
                }
                Ok(side)
            });
            let written = read.as_ref().map(drop).map_err(Missed::clone);
            self.written.insert(task, written);
            read
        };
        self.read.insert(task, side.clone());
        side
    }

    /// What the `commit` of `task`, which has these `parents`, has of its own.
    fn side_of(
        &self,
        task: TaskId,
        commit: &str,
        parents: &[String],
    ) -> Result<Option<Side>, Missed> {
        let start = { self.look.subjects[&task].as_ref() }.map(|subject| subject.start.as_deref());
        let start = start.map_err(Missed::new)?;
        let starts = starts_of(self.own, self.base, parents, start);
        let starts = starts.map_err(|error| Missed::new(&error))?;
        let commit = commit.to_owned();
        Ok((!starts.contains(&commit)).then_some(Side { commit, starts }))
    }

    /// Makes sure that Git has the commit of `task`. That of a worktree is gone after each look, and
    /// only a pair that is merged needs it.
    fn write(&mut self, task: TaskId) -> Result<(), Missed> {
        if self.look.commit(task).is_some() {
            return Ok(());
        }
        if let Some(written) = self.written.get(&task) {
            return written.clone();
        }
        let written = self.commit_of(task).and_then(|(commit, _)| {
            if { self.kept.get(&task) }.is_some_and(|kept| kept.commit == commit) {
                return Ok(());
            }
            // The next look reads it anew.
            self.kept.remove(&task);
            Err(Missed {
                why: format!("the files of task {task} have changed without its agent"),
                had_turn: true,
            })
        });
        self.written.insert(task, written.clone());
        written
    }

    /// See [`Look::commit_of`].
    fn commit_of(&mut self, task: TaskId) -> Result<(String, Vec<String>), Missed> {
        let subject = match &self.look.subjects[&task] {
            Ok(subject) => subject,
            Err(error) => return Err(Missed::new(error)),
        };
        let commit = self.look.commit_of(task, subject, &mut self.room);
        let was_full = std::mem::take(&mut self.room.was_full);
        commit.map_err(|error| {
            let missed = Missed::new(&error);
            Missed {
                had_turn: missed.had_turn && !was_full,
                ..missed
            }
        })
    }
}

/// How much a look may still write.
#[derive(Debug)]
struct Room {
    left: u64,
    all: u64,
    /// Whether something had no room.
    was_full: bool,
}

impl Room {
    fn new(all: u64) -> Self {
        Self {
            left: all,
            all,
            was_full: false,
        }
    }

    /// Takes the room for the files of one task, which have `bytes`.
    fn take(&mut self, bytes: u64) -> Result<(), Error> {
        let Some(left) = self.left.checked_sub(bytes) else {
            self.was_full = true;
            return Err(Error::other(format!(
                "the new and changed files of all tasks have more than {} MB, and a later look \
                 begins with it",
                self.all / 1_000_000
            )));
        };
        self.left = left;
        Ok(())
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

/// Where the own changes of a commit with these `parents` begin: at what is in `base` too, or in the
/// commit at which its branch started, `start`.
fn starts_of(
    own: &Path,
    base: &str,
    parents: &[String],
    start: Option<&str>,
) -> Result<Vec<String>, Error> {
    // The commit itself can be gone. What is in it does not matter, so any other one with the same
    // parents does as well, and so does an only parent.
    let commit = match parents {
        [parent] => parent.clone(),
        _ => commit_tree(apart::git_at(own), &format!("{base}^{{tree}}"), parents)?,
    };
    // The last commits that it shares with a merge of the other two.
    let shared = apart::git_at(own).args(["merge-base", "--all", &commit, base]);
    let shared = shared.args(start).text()?;
    let mut starts: Vec<_> = shared.lines().map(str::to_owned).collect();
    starts.sort();
    Ok(starts)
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
    room: &mut Room,
) -> Result<String, Error> {
    let head = &parents[0];
    let git = git.apart(own, head)?;
    git.ensure_shows_all()?;
    let left_out = left_out.paths_in(git.worktree());
    let status = git.git(STATUS).args(["--ignore-submodules=dirty"]);
    let status = status.bytes()?;
    let entries = read_status(&status);
    let entries = entries.ok_or_else(|| Error::other("Nook cannot read what Git says of it"))?;
    let entries = entries
        .into_iter()
        // Git ends only one path so: that of a repository of its own that is no submodule. A commit of
        // the task would not have it.
        .filter(|(_, path)| !path.ends_with(b"/"));
    // What the setup made is no change, also if the agent has staged it.
    let is_left_out = |(kind, path): &(&[u8], &[u8])| {
        let is_new = kind.contains(&b'?') || kind.contains(&b'A');
        is_new && is_below(&left_out, Path::new(OsStr::from_bytes(path)))
    };
    let (made, changed): (Vec<_>, Vec<_>) = entries.partition(is_left_out);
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
    // Only now, so that what is never written takes no room from the other tasks.
    room.take(size_of_plain(&git, own, &changed)?)?;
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

/// The kind and the path of each entry that [`STATUS`] printed. `None` if one is anything else.
fn read_status(printed: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    let entries = printed.split(|&byte| byte == 0);
    let entries = entries.filter(|entry| !entry.is_empty());
    entries.map(|entry| entry.split_at_checked(3)).collect()
}

/// How many bytes the files at `paths` have. Fails if Git cannot just read them: if they are too large,
/// or if one needs a filter.
fn size_of_plain(git: &TaskGit, dir: &Path, paths: &[&[u8]]) -> Result<u64, Error> {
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
        return Ok(0);
    }
    let filters = attributes(git.git([""; 0]), dir, &["filter"], &files)?;
    match first_filter(&filters) {
        Some((path, filter)) => Err(Error::other(format!("{path} needs the filter {filter:?}"))),
        None => Ok(bytes),
    }
}

/// The attributes `names` of each of `paths`: its path, the name, and the value. Fails if `git` does not
/// tell all of them.
fn attributes(
    git: Git,
    dir: &Path,
    names: &[&str],
    paths: &[impl Borrow<[u8]>],
) -> Result<Vec<String>, Error> {
    let git = git.args(["check-attr", "-z", "--stdin"]).args(names);
    let found = git.input(write_list(dir, paths)?).entries()?;
    if found.len() != 3 * names.len() * paths.len() {
        return Err(Error::other("Git does not say the attributes of each file"));
    }
    Ok(found)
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
