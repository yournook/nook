//! Which commit a task starts at that needs the changes of others.
//!
//! A change that was merged is in the default branch on GitHub. The one here can be behind,
//! and after a squash or a rebase it never gets the commit of the task. So Nook does not
//! look for the change. It takes the commit of the base branch that GitHub named when it
//! said that the pull request was merged, and that has the change however it was merged. If
//! the branch here does not have that commit, it is fetched, and the branch stays as it is.
//!
//! An issue that was closed without a task can be done in any commit of that branch. So the
//! start has the last one that the branch had when Nook saw that the issue was closed.
//!
//! A change that is not merged is in the commit of its task that passed. If the changes are
//! in several commits, Nook merges those. That makes objects only: no ref moves, and no file
//! of a worktree is written, also if there is a conflict.

pub(crate) mod event;

use std::path::Path;

use crate::Error;
use crate::bases::{has_commit, is_ancestor};
use crate::branch::resolve_branch;
use crate::dependency::BlockerStatus;
use crate::earlier::event::{BuiltOn, Taken};
use crate::environment::Environment;
use crate::git::git;
use crate::pull_request::{PullRequestState, fetch};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use event::{Conflicting, StartConflict};

/// Where a task starts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// At a commit that has the changes of every task that it needs.
    At(BuiltOn),
    /// Nowhere, because those changes do not go together.
    Conflict(StartConflict),
}

/// A task whose changes the start has to have.
#[derive(Debug)]
struct Earlier {
    task: TaskId,
    state: TaskState,
    commit: Option<String>,
    /// A commit that passed, or else the one that the task started at.
    has: Option<String>,
    /// The commit of the base branch on GitHub that has the changes.
    merged: Option<String>,
}

/// A commit that goes into the start, with the tasks whose changes are why.
#[derive(Debug)]
struct Part<'a> {
    commit: String,
    of: Vec<&'a Earlier>,
}

/// The repository and what is needed to look for a start in it.
#[derive(Debug)]
pub(crate) struct Starts<'a> {
    pub(crate) repo: &'a Path,
    /// The base branch of the project.
    pub(crate) base: &'a str,
    /// The environment that talks to GitHub.
    pub(crate) environment: &'a Environment,
}

impl Starts<'_> {
    /// Finds where `task` starts, from the tasks that it needs as they are in `store`.
    ///
    /// # Errors
    ///
    /// Fails if one of them is not done, if a commit is neither here nor on GitHub, and if
    /// git fails.
    pub(crate) fn find(&self, store: &EventStore, task: &Task) -> Result<Start, Error> {
        let mut ids = task.needs();
        ids.sort_unstable();
        let earlier = ids.into_iter().map(|id| self.read(store, id));
        let earlier: Vec<Earlier> = earlier.collect::<Result<_, _>>()?;
        let closed: Vec<&str> = closed_without_a_task(task).collect();
        let (parts, from_github) = self.parts(&earlier, &closed)?;
        self.join(task.id, &parts, from_github, &earlier)
    }

    /// Finds where the branch of `task` started, which exists although nothing about it is
    /// recorded, because the daemon was killed right after it had made the worktree. That is
    /// looked for with the start that the task would get now.
    ///
    /// # Errors
    ///
    /// Fails as [`find`](Self::find) does, and if it cannot be known, because the tasks that it
    /// needs or the base branch have changed too much since.
    pub(crate) fn find_of_branch(&self, store: &EventStore, task: &Task) -> Result<BuiltOn, Error> {
        let start = match self.find(store, task)? {
            Start::At(now) => self.in_branch(store, task, now)?,
            Start::Conflict(_) => None,
        };
        start.ok_or_else(|| {
            let needs = task.needs().into_iter().map(|id| format!("task {id}"));
            let parts = needs.chain([format!("the branch {:?}", self.base)]);
            Error::other(format!(
                "the daemon was killed before it recorded where the branch {:?} started, and Nook \
                 cannot find out which changes of {} it has, which would count as changes of this \
                 task; request a new task instead",
                task.branch,
                parts.collect::<Vec<_>>().join(" and ")
            ))
        })
    }

    /// `now`, where `task` would start now, but with the commit that its branch started at.
    /// `None` if no commit of the branch is known to have what `task` needs and nothing else.
    fn in_branch(
        &self,
        store: &EventStore,
        task: &Task,
        now: BuiltOn,
    ) -> Result<Option<BuiltOn>, Error> {
        let head = resolve_branch(self.repo, &task.branch)?;
        let mut start = self.with_files_of(&now.start, &head)?;
        if start.is_none() {
            // The base branch can have moved on, or an earlier task can have been merged.
            start = self.in_common(&now.start, &head)?;
            if let Some(common) = &start
                && !self.has_needs(store, task, common)?
            {
                start = None;
            }
        }
        let Some(start) = start else {
            return Ok(None);
        };
        let from_github = match now.from_github {
            Some(named) if is_ancestor(self.repo, &named, &start)? => Some(named),
            _ => None,
        };
        Ok(Some(BuiltOn {
            start,
            of: now.of,
            from_github,
        }))
    }

    /// The commit that has everything that the branch at `head` has in common with `start` and with
    /// the base branch. `None` if there is none: with two such commits, each lacks what the other
    /// one has, and that would count as work of the task.
    fn in_common(&self, start: &str, head: &str) -> Result<Option<String>, Error> {
        let base = resolve_branch(self.repo, self.base)?;
        let all = git(self.repo, ["merge-base", "--all", head, start, &base]).line()?;
        Ok(all.filter(|all| !all.contains('\n')))
    }

    /// Whether `commit` has the changes of every task that `task` needs, and those of the issues
    /// that were closed without one.
    fn has_needs(&self, store: &EventStore, task: &Task, commit: &str) -> Result<bool, Error> {
        for closed in closed_without_a_task(task) {
            if !is_ancestor(self.repo, closed, commit)? {
                return Ok(false);
            }
        }
        for id in task.needs() {
            let earlier = self.read(store, id)?;
            let mut is_in = earlier.has.is_none();
            for with_changes in [earlier.has, earlier.merged].iter().flatten() {
                is_in |= has_commit(self.repo, with_changes)?
                    && is_ancestor(self.repo, with_changes, commit)?;
            }
            if !is_in {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The first commit of the branch at `head` that has the same files as `start`, but is not in
    /// its history. If the start is a merge that Nook makes, it is another commit each time.
    fn with_files_of(&self, start: &str, head: &str) -> Result<Option<String>, Error> {
        let tree = format!("{start}^{{tree}}");
        let tree = git(self.repo, ["rev-parse", "--verify", &tree]).text()?;
        let args = [
            "rev-list",
            "--first-parent",
            "--reverse",
            "--no-commit-header",
            "--format=%H %T",
            head,
            "--not",
            start,
        ];
        let commits = git(self.repo, args).text()?;
        let mut commits = commits.lines().filter_map(|line| line.split_once(' '));
        let found = commits.find(|(_, of)| *of == tree.trim());
        Ok(found.map(|(commit, _)| commit.to_owned()))
    }

    fn read(&self, store: &EventStore, id: TaskId) -> Result<Earlier, Error> {
        let task = store.task(id)?;
        if !task.state.is_done() {
            return Err(Error::other(format!(
                "task {id} is {} by now, and its changes are needed",
                task.state
            )));
        }
        let status = task.pull_request_status.as_ref();
        let merged = status
            .filter(|status| status.state == PullRequestState::Merged && status.base == self.base)
            // One that has more than its pull request had is not Merged.
            .filter(|_| task.state == TaskState::Merged)
            .and_then(|status| status.base_commit.clone());
        let has = match &task.commit {
            Some(commit) => Some(commit.clone()),
            None => store.history(id)?.base_commit,
        };
        Ok(Earlier {
            task: id,
            state: task.state,
            commit: task.commit,
            has,
            merged,
        })
    }

    /// The commits that have the changes of `earlier` and those in `closed`, commits of the
    /// base branch on GitHub. The base branch comes first. With them is the newest one that
    /// GitHub named, if the base branch here does not have it.
    fn parts<'a>(
        &self,
        earlier: &'a [Earlier],
        closed: &[&str],
    ) -> Result<(Vec<Part<'a>>, Option<String>), Error> {
        let here = resolve_branch(self.repo, self.base)?;
        let mut on_github: Option<String> = None;
        for named in closed {
            self.take_newer(&mut on_github, named)?;
        }
        let (mut in_base, mut open) = (Vec::new(), Vec::new());
        for task in earlier {
            if let Some(named) = &task.merged {
                self.take_newer(&mut on_github, named)?;
                in_base.push(task);
            } else if let Some(commit) = &task.has {
                fetch(self.repo, self.environment, commit)?;
                if is_ancestor(self.repo, commit, &here)? {
                    in_base.push(task);
                } else {
                    let of = vec![task];
                    let commit = commit.clone();
                    open.push(Part { commit, of });
                }
            }
        }
        if !open.is_empty() {
            in_base = self.not_in(in_base, &open)?;
            if in_base.is_empty() && closed.is_empty() {
                return Ok((open, None));
            }
        }
        if let Some(newest) = &on_github
            && is_ancestor(self.repo, newest, &here)?
        {
            on_github = None;
        }
        let base = Part {
            commit: on_github.clone().unwrap_or(here),
            of: in_base,
        };
        Ok((std::iter::once(base).chain(open).collect(), on_github))
    }

    /// Fetches `named`, a commit of the base branch on GitHub, which becomes the `newest` one
    /// if it has that.
    fn take_newer(&self, newest: &mut Option<String>, named: &str) -> Result<(), Error> {
        fetch(self.repo, self.environment, named)?;
        let is_newer = match newest {
            Some(newest) => is_ancestor(self.repo, newest, named)?,
            None => true,
        };
        if is_newer {
            *newest = Some(named.to_owned());
        }
        Ok(())
    }

    /// Those of `tasks` that no commit in `open` was made on top of. After a squash, a merge
    /// of such a commit with the base branch would conflict with the change that it has.
    fn not_in<'a>(
        &self,
        tasks: Vec<&'a Earlier>,
        open: &[Part<'_>],
    ) -> Result<Vec<&'a Earlier>, Error> {
        let mut left = Vec::new();
        for task in tasks {
            let mut is_in = false;
            if let Some(commit) = &task.has
                && has_commit(self.repo, commit)?
            {
                for part in open {
                    is_in |= is_ancestor(self.repo, commit, &part.commit)?;
                }
            }
            if !is_in {
                left.push(task);
            }
        }
        Ok(left)
    }

    /// Merges `parts` one after the other, for the task `id` that needs `earlier`.
    fn join(
        &self,
        id: TaskId,
        parts: &[Part<'_>],
        from_github: Option<String>,
        earlier: &[Earlier],
    ) -> Result<Start, Error> {
        let mut commit = parts[0].commit.clone();
        for (number, part) in parts.iter().enumerate().skip(1) {
            if is_ancestor(self.repo, &part.commit, &commit)? {
                continue;
            }
            if is_ancestor(self.repo, &commit, &part.commit)? {
                commit.clone_from(&part.commit);
                continue;
            }
            let merged = merge(self.repo, &commit, &part.commit)?;
            if !merged.files.is_empty() {
                let conflict = self.conflict(&parts[..number], part, merged.files)?;
                return Ok(Start::Conflict(conflict));
            }
            commit = commit_tree(self.repo, id, &merged.tree, [&commit, &part.commit])?;
        }
        let of = earlier.iter().map(|earlier| Taken {
            task: earlier.task,
            commit: earlier.commit.clone(),
        });
        Ok(Start::At(BuiltOn {
            start: commit,
            of: of.collect(),
            from_github,
        }))
    }

    /// The conflict in `files` between `last` and what `before` have together: with those of
    /// them that it also conflicts with alone, or with all if there is no such one.
    fn conflict(
        &self,
        before: &[Part<'_>],
        last: &Part<'_>,
        files: Vec<String>,
    ) -> Result<StartConflict, Error> {
        let mut with = Vec::new();
        for part in before {
            if !merge(self.repo, &part.commit, &last.commit)?
                .files
                .is_empty()
            {
                with.push(part);
            }
        }
        if with.is_empty() {
            with.extend(before);
        }
        let tasks = with.into_iter().chain([last]).flat_map(|part| &part.of);
        let mut tasks: Vec<_> = tasks
            .map(|earlier| Conflicting {
                task: earlier.task,
                state: earlier.state,
                commit: earlier.commit.clone(),
            })
            .collect();
        tasks.sort_unstable_by_key(|conflicting| conflicting.task);
        Ok(StartConflict { tasks, files })
    }
}

/// The commits of the base branch on GitHub that have the changes of the issues that blocked the
/// one of `task` and were closed without a task.
fn closed_without_a_task(task: &Task) -> impl Iterator<Item = &str> {
    { task.blocked_by.iter() }.filter_map(|blocker| match &blocker.status {
        BlockerStatus::Completed { base_commit } => base_commit.as_deref(),
        _ => None,
    })
}

/// What a merge of two commits gives.
#[derive(Debug)]
pub(crate) struct Merged {
    /// The hash of the tree, in which a file in conflict has the marks of it.
    pub(crate) tree: String,
    /// The files in conflict.
    pub(crate) files: Vec<String>,
}

/// Makes a merge commit of `parents` with the files of `tree` in `repo`, for the task `id`. No
/// ref points to it yet.
pub(crate) fn commit_tree(
    repo: &Path,
    id: TaskId,
    tree: &str,
    parents: [&str; 2],
) -> Result<String, Error> {
    let message = format!("Merge what task {id} needs");
    let [first, second] = parents;
    let commit_tree = ["commit-tree", tree, "-p", first, "-p", second, "-m"];
    let made = git(repo, commit_tree).args([&message]).text()?;
    Ok(made.trim().to_owned())
}

/// Merges `theirs` into `ours`. Changes nothing but the objects of the repository.
pub(crate) fn merge(repo: &Path, ours: &str, theirs: &str) -> Result<Merged, Error> {
    let args = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        "-z",
        ours,
        theirs,
    ];
    let mut merge = git(repo, args);
    let output = merge.output()?;
    // It ends with 1 if there is a conflict.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(merge.failure(&output));
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let mut entries = output.split('\0').filter(|entry| !entry.is_empty());
    let tree = entries.next().unwrap_or_default().to_owned();
    let files = entries.map(str::to_owned).collect();
    Ok(Merged { tree, files })
}
