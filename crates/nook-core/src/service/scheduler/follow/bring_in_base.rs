//! Bringing the base branch into a pull request that waits for nothing else, because the repository
//! requires it to be up to date. For which task that is done is decided by [`base_turn`] alone, see
//! `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`.
//!
//! The merge is an [update](crate::run::earlier) like one with the changes of earlier tasks: the
//! gates run on it, and the end of that run pushes it. If the base branch has moved again by then,
//! the newest one is brought in first. If it moves after the push, GitHub says so, and a later round
//! begins anew.

use nook_protocol::event::{PushFailed, Update};
use nook_protocol::pull_request::{BaseTurn, PullRequestStatus, base_turn};

use super::detail_of;
use crate::Error;
use crate::records::config::{LoadedConfig, load_project};
use crate::records::pull_request::{BaseBranch, UpToDateRule, repository_with};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::github::is_rate_limit;
use crate::repository::project::{Project, ProjectName};
use crate::repository::remote::Remote;
use crate::run::earlier::{self, Merged};
use crate::run::recheck;
use crate::run::refs::pulled;
use crate::service::scheduler::Scheduler;
use crate::service::scheduler::run_again::{Again, Runs};
use crate::service::scheduler::update::ensure_updatable;

/// What came of it that nothing was merged, and the task needs nobody for it.
enum NotNow {
    /// GitHub does not ask for it, or has not noticed the last push of Nook yet.
    Needless(&'static str),
    Failed(Error),
}

impl From<Error> for NotNow {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl Scheduler {
    pub(super) fn bring_base_branches_in(
        &self,
        project: &Project,
        loaded: Option<&LoadedConfig>,
    ) -> Result<(), Error> {
        // Without settings, no gate can run.
        let Some(loaded) = loaded else {
            return Ok(());
        };
        let store = self.open_store(&project.name)?;
        let is_stopped = store.stop()?.is_some();
        let tasks = store.tasks()?;
        let is_next = |task: &&Task| base_turn(task, &tasks, is_stopped) == Some(BaseTurn::Next);
        for task in tasks.iter().filter(is_next) {
            let Some((base, commit)) = base_and_commit(task) else {
                continue;
            };
            let begun = self.bring_in_if_required(project, loaded, task, &base);
            let (id, base) = (task.id, base.as_git());
            match begun {
                Ok(_) => tracing::info!(task = %id, base, "nook brings the base branch in"),
                Err(NotNow::Needless(why)) => {
                    tracing::info!(task = %id, base, why, "the base branch is not brought in");
                }
                // Something else can have become known about the task meanwhile.
                Err(NotNow::Failed(error))
                    if may_pass(&error) || !store.task(id)?.waits_only_for_base() =>
                {
                    let error = detail_of(&error);
                    tracing::warn!(task = %id, base, error, "could not bring the base branch in yet");
                }
                Err(NotNow::Failed(error)) => {
                    self.leave_base_to_user(&project.name, id, (base, commit), &error)?;
                }
            }
        }
        Ok(())
    }

    fn bring_in_if_required(
        &self,
        project: &Project,
        loaded: &LoadedConfig,
        task: &Task,
        base: &BaseBranch,
    ) -> Result<Task, NotNow> {
        let repository = task.pull_request.as_ref().and_then(repository_with);
        let Some(repository) = repository else {
            return Err(Error::other("the pull request names no repository on GitHub").into());
        };
        let rule = self.github(&repository).up_to_date_rule(base.as_git())?;
        // GitHub calls a pull request behind only because of such a rule. So that counts if nobody
        // may read the rule itself.
        if rule == UpToDateRule::NotRequired {
            return Err(NotNow::Needless("no rule requires it anymore"));
        }
        let update = self.merge_base(project, loaded, task.id)?;
        let update = update.ok_or(NotNow::Needless("the pull request has all of it"))?;
        let reason = has_to_have(base);
        let name = &project.name;
        let begun = self.run_again_if_over(name, task.id, |task, history, _, _| {
            again(task, history, &update, &reason)
        });
        Ok(begun?)
    }

    /// For a person who does not want to wait until it is the turn of the task, or after a failure.
    pub(in crate::service::scheduler) fn bring_base_in_as_asked(
        &self,
        name: &ProjectName,
        id: TaskId,
    ) -> Result<Task, Error> {
        let (project, loaded) = load_project(&self.0.nook, name)?;
        let Some(update) = self.merge_base(&project, &loaded, id)? else {
            return Err(Error::other(format!(
                "the pull request of task {id} has the last changes of its base branch"
            )));
        };
        self.run_again_by_itself(name, id, |task, history, _, _| {
            let reason = "the user asked for the last changes of the base branch";
            again(task, history, &update, reason)
        })
    }

    /// Whether the gates run once more instead of the push of a merge that is not the newest anymore:
    /// GitHub would run its checks for a commit that it cannot merge. If that is not possible, what
    /// passed is pushed, and a later round finds out why.
    pub(in crate::service::scheduler) fn brings_newer_base_in(
        &self,
        name: &ProjectName,
        id: TaskId,
    ) -> bool {
        let begin = || -> Result<bool, Error> {
            let task = self.open_store(name)?.task(id)?;
            let has_queue = { task.pull_request_status.as_ref() }
                .is_some_and(PullRequestStatus::has_merge_queue);
            if has_queue || !task.has_base_to_push() {
                return Ok(false);
            }
            let (project, loaded) = load_project(&self.0.nook, name)?;
            let Some(update) = self.merge_base(&project, &loaded, id)? else {
                return Ok(false);
            };
            let Some(base) = &update.base else {
                return Ok(false);
            };
            let reason = has_to_have(base);
            self.run_again_if_over(name, id, |task, history, _, _| {
                again(task, history, &update, &reason)
            })?;
            Ok(true)
        };
        begin().unwrap_or_else(|error| {
            let error = detail_of(&error);
            tracing::info!(task = %id, error, "the newest base branch is not brought in yet");
            false
        })
    }

    /// `None` if the task has all of the base branch. Nothing moves and nothing is recorded.
    fn merge_base(
        &self,
        project: &Project,
        loaded: &LoadedConfig,
        id: TaskId,
    ) -> Result<Option<Update>, Error> {
        let store = self.open_store(&project.name)?;
        let (task, history) = (store.task(id)?, store.history(id)?);
        ensure_may_get_base(&task, &history)?;
        let (commit, changes) = recheck::verified(id, &history)?;
        let Some((base, _)) = base_and_commit(&task) else {
            return Err(Error::other(format!("task {id} has no open pull request")));
        };
        // The merge makes commits, and Nook tries it again and again.
        self.ensure_room(project, &loaded.config, &store, id)?;
        let (repo, environment) = (&project.git_dir, &self.0.environment);
        let remote = pulled::remote(&self.0.nook, &project.name, repo, environment);
        let Some(remote) = remote.filter(Remote::is_github) else {
            return Err(Error::other("the remote \"origin\" is not on GitHub"));
        };
        let newest = pulled::newest(&remote, base.as_git())?;
        let recorded = task.built_on(&changes.base_commit);
        let merged = earlier::update_to((repo, id, base.as_git()), newest, commit, &recorded)?;
        match merged {
            Some(Merged::To(update)) => Ok(Some(Update {
                for_pull_request: true,
                ..update
            })),
            Some(Merged::Nothing) => Ok(None),
            Some(Merged::Conflict(conflict)) => Err(Error::other(format!(
                "it conflicts in {}",
                conflict.files.join(", ")
            ))),
            None => Err(Error::other(format!(
                "{base} on GitHub lacks commits that the task started from"
            ))),
        }
    }

    fn leave_base_to_user(
        &self,
        project: &ProjectName,
        id: TaskId,
        (base, commit): (&str, String),
        error: &Error,
    ) -> Result<(), Error> {
        let detail = detail_of(error);
        tracing::warn!(task = %id, base, error = detail, "could not bring the base branch in");
        let failed = PushFailed {
            commit,
            detail,
            in_update: true,
            tries_again: false,
            base: Some(base.into()),
        };
        self.open_store(project)?.record_push_failed(id, failed)
    }
}

fn base_and_commit(task: &Task) -> Option<(BaseBranch, String)> {
    let status = task.pull_request_status.as_ref()?;
    Some((status.base.clone(), task.commit.clone()?))
}

fn has_to_have(base: &BaseBranch) -> String {
    format!("its pull request has to be up to date with {base}")
}

/// Also with a merge that is not pushed yet.
fn may_get_base(task: &Task) -> bool {
    task.may_bring_base_in() || task.has_base_to_push()
}

fn ensure_may_get_base(task: &Task, history: &History) -> Result<(), Error> {
    if may_get_base(task) {
        return Ok(());
    }
    ensure_updatable(task, history)
}

fn again(task: &Task, history: &History, update: &Update, reason: &str) -> Result<Again, Error> {
    let id = task.id;
    ensure_may_get_base(task, history)?;
    let (now, _) = recheck::verified(id, history)?;
    if now != update.commit || !may_get_base(task) {
        return Err(Error::other(format!(
            "task {id} has changed by now, so it was not updated; try again"
        )));
    }
    Ok(Again {
        reason: reason.to_owned(),
        runs: Runs::Update(update.clone()),
    })
}

/// A later round tries it again, and nobody has to do anything.
fn may_pass(error: &Error) -> bool {
    matches!(
        error,
        Error::HeldBack { .. } | Error::ProjectStopped { .. } | Error::RunNotOver { .. }
    ) || error.is_no_answer()
        || is_rate_limit(error)
}
