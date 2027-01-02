//! Bringing the base branch into a pull request that waits for nothing else, because the repository
//! requires it to be up to date. For which task that is done is decided by [`base_turn`] alone, see
//! `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`.
//!
//! The merge is an [update](crate::run::earlier) like one with the changes of earlier tasks: the
//! gates run on it, and the end of that run pushes it. If the base branch has moved again by then,
//! the newest one is brought in first, but only once. If it moves after the push, GitHub says so,
//! and a later round begins anew.

use std::collections::BTreeSet;
use std::sync::{MutexGuard, PoisonError};
use std::time::SystemTime;

use nook_protocol::event::{PushFailed, Update};
use nook_protocol::pull_request::{BaseRow, BaseTurn, PullRequestStatus, base_turn};

use super::detail_of;
use crate::Error;
use crate::records::config::{LoadedConfig, load_project};
use crate::records::pull_request::{BaseBranch, UpToDateRule, repository_with};
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::repository::github::is_rate_limit;
use crate::repository::project::{Project, ProjectName};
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

/// Whom a failure concerns that passes by itself. Nothing is recorded, and a later round tries it
/// again.
enum Passing {
    /// The next task in the row can go on meanwhile.
    ThisTask,
    EveryTask,
}

impl Scheduler {
    /// Returns whether GitHub refused to answer.
    pub(super) fn bring_base_branches_in(
        &self,
        project: &Project,
        loaded: &LoadedConfig,
    ) -> Result<bool, Error> {
        let store = self.open_store(&project.name)?;
        let of_all = BaseRow {
            project_is_stopped: store.stop()?.is_some(),
            nook_brings_it_in: loaded.config.take_in_base,
            now: SystemTime::now(),
        };
        let mut row = store.tasks()?;
        loop {
            let is_next = |task: &Task| base_turn(task, &row, of_all) == Some(BaseTurn::Next);
            let Some(next) = row.iter().position(is_next) else {
                return Ok(false);
            };
            let task = row.remove(next);
            let Some((base, commit)) = base_and_commit(&task) else {
                continue;
            };
            let id = task.id;
            let passing = match self.bring_in_if_required(project, loaded, &store, &task, &base) {
                Ok(_) => {
                    tracing::info!(task = %id, %base, "nook brings the base branch in");
                    None
                }
                Err(NotNow::Needless(why)) => {
                    tracing::info!(task = %id, %base, why, "the base branch is not brought in");
                    None
                }
                Err(NotNow::Failed(error)) => {
                    let (passing, is_refused) = (passing(&error), is_rate_limit(&error));
                    // Something else can have become known about the task meanwhile.
                    if passing.is_some() || !store.task(id)?.waits_only_for_base() {
                        let error = detail_of(&error);
                        tracing::warn!(task = %id, %base, error, "could not bring the base branch in yet");
                    } else {
                        let base = (base.as_git(), commit);
                        self.leave_base_to_user(&project.name, id, base, &error)?;
                    }
                    if is_refused {
                        return Ok(true);
                    }
                    passing
                }
            };
            match passing {
                Some(Passing::ThisTask) => {}
                Some(Passing::EveryTask) => return Ok(false),
                None => row.retain(|other| other.pull_request_base() != Some(&base)),
            }
        }
    }

    fn bring_in_if_required(
        &self,
        project: &Project,
        loaded: &LoadedConfig,
        store: &EventStore,
        task: &Task,
        base: &BaseBranch,
    ) -> Result<Task, NotNow> {
        // Otherwise GitHub would be asked, and a merge made, in each round.
        self.ensure_slot(project, &loaded.config, store, task.id)?;
        self.ensure_unchanged((project, loaded), store, task.id)?;
        let repository = repository_of(task)?;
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
        let update = Update {
            by_person: true,
            ..update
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
            if has_queue || !task.may_get_newer_base() {
                return Ok(false);
            }
            let (project, loaded) = load_project(&self.0.nook, name)?;
            if !loaded.config.take_in_base {
                return Ok(false);
            }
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

    /// `None` if the task has all of the base branch. Nothing moves and nothing is recorded, and
    /// without a free slot, nobody is asked.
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
        self.ensure_slot(project, &loaded.config, &store, id)?;
        let newest = self.newest_on_github(project, &repository_of(&task)?, &base)?;
        let recorded = task.built_on(&changes.base_commit);
        let repo = &project.git_dir;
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

    /// The commit that the API of GitHub names, once the repository has it. An agent can write where
    /// `origin` of the clone goes, but not what `gh` answers. So what only another remote
    /// has is never merged.
    fn newest_on_github(
        &self,
        project: &Project,
        repository: &str,
        base: &BaseBranch,
    ) -> Result<String, Error> {
        if self.refused_by_github().contains(&project.name) {
            return Err(Error::NoAnswer {
                what: "GitHub was not asked".to_owned(),
                detail: "it refused to answer a moment ago; try again in a few minutes".to_owned(),
            });
        }
        let (repo, environment) = (&project.git_dir, &self.0.environment);
        let remote = pulled::remote(&self.0.nook, &project.name, repo, environment);
        let remote = remote.ok_or_else(|| {
            Error::other(
                "a Git setting that says where \"origin\" is changed while an agent or a lead \
                 worked, so nook asks nobody",
            )
        })?;
        let ask = || -> Result<_, Error> {
            let fetched = pulled::newest(&remote, base.as_git())?;
            Ok((fetched, self.github(repository).tip(base.as_git())?))
        };
        let (mut fetched, mut named) = ask()?;
        if fetched != named {
            // It can have moved between the two questions.
            (fetched, named) = ask()?;
        }
        if fetched == named {
            return Ok(named);
        }
        let short = |commit: &str| commit.get(..12).unwrap_or(commit).to_owned();
        let (fetched, named) = (short(&fetched), short(&named));
        Err(Error::other(format!(
            "{base} is at {named} on GitHub and at {fetched} in \"origin\", so nook merges neither"
        )))
    }

    fn refused_by_github(&self) -> MutexGuard<'_, BTreeSet<ProjectName>> {
        { self.0.refused_by_github.lock() }.unwrap_or_else(PoisonError::into_inner)
    }

    /// So that nobody asks for the base branch during the pause after that.
    pub(super) fn note_refusal(&self, project: &ProjectName, is_refused: bool) {
        let mut refused = self.refused_by_github();
        if is_refused {
            refused.insert(project.clone());
        } else {
            refused.remove(project);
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

fn repository_of(task: &Task) -> Result<String, Error> {
    { task.pull_request.as_ref().and_then(repository_with) }
        .ok_or_else(|| Error::other("the pull request names no repository on GitHub"))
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

fn passing(error: &Error) -> Option<Passing> {
    match error {
        Error::HeldBack { .. } | Error::RunNotOver { .. } | Error::WorktreeChanged { .. } => {
            Some(Passing::ThisTask)
        }
        Error::ProjectStopped { .. } | Error::DaemonStopping => Some(Passing::EveryTask),
        _ if error.is_no_answer() || is_rate_limit(error) => Some(Passing::EveryTask),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
