//! A change that was merged is in the default branch on GitHub. The one here can be behind, and
//! after a squash or a rebase it never gets the commit of the task. So nook takes the commit of the
//! base branch that GitHub named when it said that the pull request was merged, and fetches it if
//! the branch here does not have it.
//!
//! An issue that was closed without a task can be done in any commit of that branch. So the start
//! has the last one that the branch had when nook saw that the issue was closed.
//!
//! A change that is not merged is in the commit of its task that passed. To merge several makes
//! objects only: no ref moves, and no file of a worktree is written.

use std::path::Path;

use nook_protocol::dependency::{BlockerStatus, Holder};

use crate::Error;
use crate::records::pull_request::{PullRequestState, fetch};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::bases::{has_commit, is_ancestor};
use crate::repository::branch::{find_branch, resolve_branch};
use crate::repository::git::{git, merge};
use crate::run::earlier::event::{BuiltOn, Taken};
use crate::system::environment::Environment;

use event::{Conflicting, StartConflict};

pub(crate) mod base;
pub(crate) mod event;
pub(crate) mod unrecorded;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Start {
    At(BuiltOn),
    Conflict(StartConflict),
}

#[derive(Debug)]
struct Earlier {
    task: TaskId,
    state: TaskState,
    commit: Option<String>,
    /// A commit that passed, or else the one that the task started at.
    has: Option<String>,
    /// The commit of the base branch on GitHub with the changes.
    merged: Option<String>,
}

/// A commit, with the tasks whose changes are why.
#[derive(Debug)]
struct Part<'a> {
    commit: String,
    of: Vec<&'a Earlier>,
}

#[derive(Debug)]
pub(crate) struct Starts<'a> {
    pub(crate) repo: &'a Path,
    pub(crate) base: &'a str,
    /// The commit of it on GitHub, if the branch here is a part of that. It counts instead of the
    /// one here.
    pub(crate) on_github: Option<&'a str>,
    /// The environment that talks to GitHub.
    pub(crate) environment: &'a Environment,
}

/// The start cannot be found before these are done.
pub(crate) fn not_done(store: &EventStore, task: &Task) -> Result<Vec<Holder>, Error> {
    let mut ids = task.needs();
    ids.sort_unstable();
    let mut not_done = Vec::new();
    for id in ids {
        let state = store.task(id)?.state;
        if !state.is_done() {
            not_done.push(Holder { task: id, state });
        }
    }
    Ok(not_done)
}

impl Starts<'_> {
    pub(crate) fn find(&self, store: &EventStore, task: &Task) -> Result<Start, Error> {
        self.find_with(store, task, None, &[])
    }

    /// [`find`](Self::find) for a `task` that is built on `start` already. A start without what the
    /// base branch had then would take back what others have merged.
    pub(crate) fn find_newer(
        &self,
        store: &EventStore,
        task: &Task,
        start: &str,
    ) -> Result<Start, Error> {
        let common = match find_branch(self.repo, self.base)? {
            Some(here) => git(self.repo, ["merge-base", start, &here]).line()?,
            None => None,
        };
        let mut has = Vec::new();
        for commit in store.history(task.id)?.bases.on_github(self.repo)? {
            if is_ancestor(self.repo, &commit, start)? {
                has.push(commit);
            }
        }
        self.find_with(store, task, common.as_deref(), &has)
    }

    /// The start has the base branch also if no earlier task has `here`, a commit of it in this
    /// repository, or one of the `named` ones, which are on GitHub.
    fn find_with(
        &self,
        store: &EventStore,
        task: &Task,
        here: Option<&str>,
        named: &[String],
    ) -> Result<Start, Error> {
        if let Some(Holder { task, state }) = not_done(store, task)?.first() {
            return Err(Error::other(format!(
                "task {task} is {state} by now, and its changes are needed"
            )));
        }
        let mut ids = task.needs();
        ids.sort_unstable();
        let earlier = ids.into_iter().map(|id| self.read(store, id));
        let earlier: Vec<Earlier> = earlier.collect::<Result<_, _>>()?;
        let mut on_github: Vec<&str> = closed_without_a_task(task).collect();
        for commit in named {
            if !self.is_in_one(commit, &earlier)? {
                on_github.push(commit);
            }
        }
        // Nobody may have pushed the commit here.
        let needs_here = match here {
            Some(commit) => !self.is_in_one(commit, &earlier)?,
            None => false,
        };
        let needs_base = needs_here || !on_github.is_empty();
        let (parts, from_github) = self.parts(&earlier, &on_github, needs_base)?;
        self.join(task.id, &parts, from_github, &earlier)
    }

    fn is_in_one(&self, commit: &str, tasks: &[Earlier]) -> Result<bool, Error> {
        for has in tasks.iter().filter_map(|task| task.has.as_deref()) {
            if has_commit(self.repo, has)? && is_ancestor(self.repo, commit, has)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn read(&self, store: &EventStore, id: TaskId) -> Result<Earlier, Error> {
        let task = store.task(id)?;
        let status = task.pull_request_status.as_ref();
        let merged = status
            .filter(|status| {
                status.state == PullRequestState::Merged && status.base.as_git() == self.base
            })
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

    /// `named` are commits of the base branch on GitHub. The base branch comes first, if a task or
    /// `needs_base` asks for it, with the newest one that GitHub named if the one here does not
    /// have that.
    fn parts<'a>(
        &self,
        earlier: &'a [Earlier],
        named: &[&str],
        needs_base: bool,
    ) -> Result<(Vec<Part<'a>>, Option<String>), Error> {
        let mut on_github = self.on_github.map(str::to_owned);
        let (here, is_here) = match (find_branch(self.repo, self.base)?, &on_github) {
            (Some(here), _) => (here, true),
            (None, Some(only_there)) => (only_there.clone(), false),
            (None, None) => (resolve_branch(self.repo, self.base)?, true),
        };
        let newest = on_github.clone().unwrap_or_else(|| here.clone());
        for named in named {
            self.take_newer(&mut on_github, named)?;
        }
        let (mut in_base, mut open) = (Vec::new(), Vec::new());
        for task in earlier {
            if let Some(named) = &task.merged {
                self.take_newer(&mut on_github, named)?;
                in_base.push(task);
            } else if let Some(commit) = &task.has {
                fetch(self.repo, self.environment, commit)?;
                if is_ancestor(self.repo, commit, &newest)? {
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
            if in_base.is_empty() && !needs_base {
                return Ok((open, None));
            }
        }
        if is_here
            && let Some(newest) = &on_github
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

    /// After a squash, a merge of a commit that one in `open` was made on top of would conflict
    /// with the change that it has.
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

    fn join(
        &self,
        id: TaskId,
        parts: &[Part<'_>],
        from_github: Option<String>,
        earlier: &[Earlier],
    ) -> Result<Start, Error> {
        let base = &parts[0].commit;
        let mut commit = base.clone();
        for (number, part) in parts.iter().enumerate().skip(1) {
            if is_ancestor(self.repo, &part.commit, &commit)? {
                continue;
            }
            if is_ancestor(self.repo, &commit, &part.commit)? {
                commit.clone_from(&part.commit);
                continue;
            }
            let merged = merge(self.repo, base, &commit, &part.commit)?;
            if !merged.files.is_empty() {
                let conflict = self.conflict(&parts[..number], part, merged.files)?;
                return Ok(Start::Conflict(conflict));
            }
            let parents = [commit.as_str(), &part.commit];
            commit = commit_tree(self.repo, &needed_by(id), &merged.tree, parents)?;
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

    /// Names those of `before` that `last` also conflicts with alone, or all if there is no such
    /// one.
    fn conflict(
        &self,
        before: &[Part<'_>],
        last: &Part<'_>,
        files: Vec<String>,
    ) -> Result<StartConflict, Error> {
        let base = &before[0].commit;
        let mut with = Vec::new();
        for part in before {
            if !merge(self.repo, base, &part.commit, &last.commit)?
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

/// The commits on GitHub for the issues that blocked the one of `task`.
fn closed_without_a_task(task: &Task) -> impl Iterator<Item = &str> {
    { task.blocked_by.iter() }.filter_map(|blocker| match &blocker.status {
        BlockerStatus::Completed { base_commit } => base_commit.as_deref(),
        _ => None,
    })
}

pub(crate) fn needed_by(id: TaskId) -> String {
    format!("Merge what task {id} needs")
}

/// No ref points to the commit yet.
pub(crate) fn commit_tree(
    repo: &Path,
    message: &str,
    tree: &str,
    parents: [&str; 2],
) -> Result<String, Error> {
    let [first, second] = parents;
    let commit_tree = ["commit-tree", tree, "-p", first, "-p", second, "-m"];
    let made = git(repo, commit_tree).args([message]).text()?;
    Ok(made.trim().to_owned())
}
