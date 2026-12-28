//! Finding the commits that a person adds to the branch of a task that has ended, see
//! [`crate::by_hand`].
//!
//! A round reads the branches of a project with one `git for-each-ref`, however many tasks it has,
//! and only if one of them has ended and is not closed. Only a branch that is not where the round
//! before saw it costs more. The worktree is read when somebody looks at the details of its
//! task, and by a run that takes the commits over.
//!
//! Nothing here starts a task or changes its state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};

use super::Scheduler;
use crate::Error;
use crate::branch::resolve_branch;
use crate::by_hand::{self, ByHand, WorktreeNow};
use crate::error::describe;
use crate::event::{BranchLeft, CommitsFound, Event};
use crate::git::git;
use crate::prepared::made::LeftOut;
use crate::project::{Project, ProjectName, Registry};
use crate::recovery::ensure_over;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;
use crate::text::one_line;

/// How long a person waits for what is in a worktree. Its disk can be away.
const PATIENCE: Duration = Duration::from_secs(5);

/// For each task, held while its worktree is read for a person. So a disk that does not answer keeps
/// one thread for ever, and not one for each time that somebody looks, and no other task waits.
pub(super) type Looks = HashMap<(ProjectName, TaskId), Arc<tokio::sync::Mutex<()>>>;

/// What a round found out, for the next one.
#[derive(Debug, Default)]
pub(super) struct Round {
    /// Where the branch of each task was that was looked at, or `None` without one, and the event
    /// with which the task had ended.
    pub(super) seen: HashMap<(ProjectName, TaskId), (u64, Option<String>)>,
    /// Why something could not be read, by what that is.
    failures: HashMap<String, String>,
}

impl Round {
    /// Logs why `what` could not be read, unless the round `before` had the same.
    fn note(&mut self, before: &Self, what: String, looked: Result<(), Error>) {
        let Err(error) = looked else {
            return;
        };
        let error = describe(&error);
        if before.failures.get(&what) != Some(&error) {
            tracing::warn!(error, "could not look for new commits of {what}");
        }
        self.failures.insert(what, error);
    }
}

impl Scheduler {
    /// Looks for commits in the branches of every project, with `interval` between two rounds.
    /// Never returns.
    pub(crate) async fn look_for_commits(self, interval: Duration) {
        let mut round = Round::default();
        loop {
            let this = self.clone();
            let looked = spawn_blocking(move || this.look_for_commits_after(&round)).await;
            // A panic is already reported by the panic hook.
            round = looked.unwrap_or_default();
            sleep(interval).await;
        }
    }

    /// One round after the round `before`.
    pub(super) fn look_for_commits_after(&self, before: &Round) -> Round {
        let mut round = Round::default();
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                round.note(before, "every project".to_owned(), Err(error));
                return round;
            }
        };
        for project in registry.projects() {
            if self.look_for_database(&project.name) == Some(true) {
                let looked = self.look_in_project(&project, before, &mut round);
                round.note(before, format!("project {}", project.name), looked);
            }
        }
        round
    }

    fn look_in_project(
        &self,
        project: &Project,
        before: &Round,
        round: &mut Round,
    ) -> Result<(), Error> {
        let store = self.open_store(&project.name)?;
        let mut tasks = store.tasks()?;
        tasks.retain(Task::takes_commits);
        if tasks.is_empty() {
            return Ok(());
        }
        let heads = heads(&project.git_dir)?;
        for task in tasks {
            let key = (project.name.clone(), task.id);
            let now = (task.state_event, heads.get(&task.branch).cloned());
            let is_noted = before.seen.get(&key) == Some(&now);
            let looked = if is_noted {
                Ok(true)
            } else {
                self.note_commits(&project.name, &project.git_dir, task.id)
            };
            // Otherwise the next round looks again, also if the branch does not move.
            if let Ok(true) = looked {
                round.seen.insert(key, now);
            }
            let what = format!("task {} of project {}", task.id, project.name);
            round.note(before, what, looked.map(drop));
        }
        Ok(())
    }

    /// [Notes](Self::note_commits_of_ended) the commits of the task `id`, unless a run is not over.
    /// Whether it is.
    fn note_commits(&self, project: &ProjectName, repo: &Path, id: TaskId) -> Result<bool, Error> {
        // First, because what is recorded at the end of a run says whose the commits are.
        let is_over = self.is_over(project, id)?;
        if is_over {
            self.note_commits_of_ended(project, repo, id)?;
        }
        Ok(is_over)
    }

    /// Records what the branch of the task `id`, whose last run is over, has besides the recorded
    /// commit, if that is something else than what was found last. Looks until both are the same,
    /// because somebody else can look at the same time and record what is older.
    fn note_commits_of_ended(
        &self,
        project: &ProjectName,
        repo: &Path,
        id: TaskId,
    ) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        loop {
            let task = store.task(id)?;
            if !task.takes_commits() {
                return Ok(());
            }
            let history = store.history(id)?;
            // The daemon was killed before it could record it, or was one that did not. What comes
            // from now on is not from the run, but nobody knows who made what is there.
            if history.left.is_none()
                && let Some(left) = left_now(repo, &task, false)?
            {
                record_left(&mut store, &task, left)?;
                continue;
            }
            let by_hand = by_hand::look(repo, &task.branch, &history)?.map(Box::new);
            if by_hand == task.by_hand {
                return Ok(());
            }
            record_found(&mut store, &task, by_hand)?;
        }
    }

    /// [Notes](Self::note_commits_of_ended) the commits with which another run of the task `id` goes
    /// on, because nobody could tell later whose they are.
    ///
    /// # Errors
    ///
    /// Fails only if nobody `asked` for the run and Git cannot tell whether a person works on the
    /// task. A person does not lose their run to that.
    pub(super) fn note_commits_before_run(
        &self,
        project: &ProjectName,
        repo: &Path,
        id: TaskId,
        asked: bool,
    ) -> Result<(), Error> {
        let noted = self.note_commits_of_ended(project, repo, id);
        if asked {
            log(id, noted);
            return Ok(());
        }
        noted
    }

    /// [Notes](Self::note_commits) the commits of the task `id` now and not only in the next round,
    /// which tries again if this fails.
    pub(super) fn note_new_commits(&self, project: &ProjectName, id: TaskId) {
        let registered = Registry::load(&self.0.nook).and_then(|it| it.find_by_name(project));
        let noted = registered.and_then(|it| self.note_commits(project, &it.git_dir, id));
        log(id, noted.map(drop));
    }

    /// What the branch of `task`, which has this `history`, has now besides the recorded commit, if
    /// it can be taken over.
    pub(super) fn new_commits(
        &self,
        project: &ProjectName,
        task: &Task,
        history: &History,
    ) -> Result<Option<ByHand>, Error> {
        if !task.takes_commits() {
            return Ok(None);
        }
        let project = Registry::load(&self.0.nook)?.find_by_name(project)?;
        by_hand::look(&project.git_dir, &task.branch, history)
    }

    /// Records where the branch of the task `id` is, whose run in the repository `repo` is over. If
    /// that fails, nobody can tell later who made a commit.
    pub(super) async fn note_where_it_left(
        &self,
        project: &ProjectName,
        repo: PathBuf,
        id: TaskId,
    ) {
        let project = project.clone();
        let noted = self.blocking(move |this| this.note_left(&project, &repo, id));
        if let Err(error) = noted.await {
            let error = describe(&error);
            tracing::warn!(task = %id, error, "could not record where the branch is");
        }
    }

    fn note_left(&self, project: &ProjectName, repo: &Path, id: TaskId) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        let task = store.task(id)?;
        if !task.takes_commits() {
            return Ok(());
        }
        let history = store.history(id)?;
        let is_quiet = history.left_running.is_empty()
            && ensure_over(&task, history.process_group.clone()).is_ok();
        // If the run did nothing, what the branch got since the one before it is not from a run.
        let left = match history.left {
            Some(left) => Some(BranchLeft {
                is_quiet: is_quiet && left.is_quiet,
                ..left
            }),
            None => left_now(repo, &task, is_quiet)?,
        };
        left.map_or(Ok(()), |left| record_left(&mut store, &task, left))
    }

    /// What is in the worktree of the task `id` besides its commits, for a person who looks at the
    /// task, or `None` if there is nothing to say. New commits are recorded too.
    pub(super) async fn look_at_worktree(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Option<WorktreeNow> {
        let one_at_a_time = {
            let looks = self.0.looks.lock();
            let mut looks = looks.unwrap_or_else(PoisonError::into_inner);
            Arc::clone(looks.entry((project.clone(), id)).or_default())
        };
        let (this, project) = (self.clone(), project.clone());
        let read = async {
            let turn = one_at_a_time.lock_owned().await;
            let read = move || {
                let _turn = turn;
                this.worktree_now(&project, id)
            };
            spawn_blocking(read)
                .await
                .expect("reading the worktree does not panic")
        };
        let too_long = || Err(Error::other("reading the worktree takes too long"));
        let looked = timeout(PATIENCE, read).await.unwrap_or_else(|_| too_long());
        let now = looked.unwrap_or_else(|error| WorktreeNow {
            not_known: Some(one_line(&describe(&error))),
            ..WorktreeNow::default()
        });
        Some(now).filter(|now| !now.is_empty())
    }

    fn worktree_now(&self, project: &ProjectName, id: TaskId) -> Result<WorktreeNow, Error> {
        let registered = Registry::load(&self.0.nook)?.find_by_name(project)?;
        self.note_commits(project, &registered.git_dir, id)?;
        let store = self.open_store(project)?;
        let task = store.task(id)?;
        if !task.takes_commits() {
            return Ok(WorktreeNow::default());
        }
        let history = store.history(id)?;
        if !history.has_recorded_worktree() {
            return Ok(WorktreeNow::default());
        }
        // Not that of a run, which can begin meanwhile, nor one that is made from its name.
        let index = self.0.nook.task_index(project, id);
        let index = index.with_file_name(format!("look-{id}"));
        let git = TaskGit::reopen_as_it_is(id, &registered.git_dir, &task.worktree, index)?;
        let left_out = history.worktree();
        let left_out = left_out.map(|config| LeftOut::new(config, history.placed.as_ref()));
        by_hand::worktree_now(&git, &task.branch, &left_out.unwrap_or_default())
    }
}

/// Where the branch of `task` is, or `None` if its run did not get as far as making it.
fn left_now(repo: &Path, task: &Task, is_quiet: bool) -> Result<Option<BranchLeft>, Error> {
    match resolve_branch(repo, &task.branch) {
        Err(Error::BranchNotFound { .. }) => Ok(None),
        resolved => resolved.map(|commit| Some(BranchLeft { commit, is_quiet })),
    }
}

/// Records where a run left the branch of `task`, unless another one has begun.
fn record_left(store: &mut EventStore, task: &Task, left: BranchLeft) -> Result<(), Error> {
    store.record_if(task.id, vec![Event::BranchLeft(left)], |now| {
        now.state_event == task.state_event
    })
}

/// Records what a look at the branch found, unless something else was recorded since `task` was
/// read before that look.
fn record_found(
    store: &mut EventStore,
    task: &Task,
    by_hand: Option<Box<ByHand>>,
) -> Result<(), Error> {
    let found = Event::CommitsFound(CommitsFound { by_hand });
    store.record_if(task.id, vec![found], |now| {
        now.state_event == task.state_event && now.by_hand == task.by_hand
    })
}

fn log(id: TaskId, noted: Result<(), Error>) {
    if let Err(error) = noted {
        let error = describe(&error);
        tracing::warn!(task = %id, error, "could not look for new commits");
    }
}

/// The commit of every branch of the repository `repo`.
fn heads(repo: &Path) -> Result<HashMap<String, String>, Error> {
    const BRANCHES: &str = "refs/heads/";
    let format = "--format=%(objectname) %(refname)";
    let refs = git(repo, ["for-each-ref", format, BRANCHES]).text()?;
    let heads = refs.lines().filter_map(|line| {
        let (commit, name) = line.split_once(' ')?;
        Some((name.strip_prefix(BRANCHES)?.to_owned(), commit.to_owned()))
    });
    Ok(heads.collect())
}

#[cfg(test)]
mod tests;
