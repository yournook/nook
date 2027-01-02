//! Merging what passed, without a person who confirms it, if both settings files ask for it. What may
//! be merged is decided by [`Task::merge_by_nook`] alone, see
//! `docs/task-model.md#what-nook-merges-by-itself`.
//!
//! Everything is asked for and looked at again right before, and a person can hold it back until
//! the [`MergeStarted`] is recorded. A daemon can be killed at any point of it. As long as there is
//! no answer, nobody knows whether GitHub has merged it, so GitHub is asked about the pull request
//! first, before the same commit is sent again. GitHub merges a pull request once.

use std::path::Path;

use nook_protocol::event::{Event, HoldBy, MergeFailed, MergeHeld, MergeStarted};
use nook_protocol::text::one_line;
use tokio::time::Instant;

use super::{Fetches, detail_of};
use crate::Error;
use crate::records::config::{LoadedConfig, load_at, load_project};
use crate::records::pull_request::{
    BaseChecks, BaseNow, ByNook, DefaultBranch, MergeMethod, MergeTarget, Mergeability, Message,
    NotMerged, PullRequestStatus, Rules, SettingsThere, Wait, merge_target,
};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::bases::{has_commit, is_ancestor};
use crate::repository::git::git;
use crate::repository::github::is_rate_limit;
use crate::repository::project::{Project, ProjectName};
use crate::service::scheduler::{Pushing, Scheduler};
use crate::system::environment::Environment;
use crate::system::error::describe;

/// How GitHub is asked for it.
enum Way {
    By(MergeMethod),
    /// The pull request has this ID.
    IntoQueue(String),
}

/// Why a task is not merged in this round, although it could be.
enum NotNow {
    /// The times between two tries get longer.
    Failed(Error),
    /// GitHub works something out at the moment, so the next round tries again.
    Undecided(Error),
}

impl From<Error> for NotNow {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl Scheduler {
    /// Merges one at most, because GitHub decides about the others anew once the base branch has
    /// moved. One that GitHub cannot merge keeps no other one from it, unless GitHub answers
    /// nobody.
    pub(super) fn merge_what_passed(&self, project: &Project) -> Result<(), Error> {
        let name = &project.name;
        let store = self.open_store(name)?;
        let is_stopped = store.stop()?.is_some();
        let tasks = store.tasks()?;
        for task in tasks.iter().filter(|it| it.is_held_too_late(is_stopped)) {
            self.find_end_of_merge(name, task, is_stopped)?;
        }
        let of = |is_it: fn(&ByNook<'_>) -> bool| {
            let tasks = tasks.iter();
            tasks.filter(move |task| is_it(&task.merge_by_nook(is_stopped)))
        };
        let tried = of(|it| matches!(it, ByNook::Now | ByNook::NotYet(Wait::BaseUnknown)));
        self.keep_unmerged(name, &tasks, &tried.map(|task| task.id).collect::<Vec<_>>());

        let now = Instant::now();
        let mut tasks =
            of(|it| *it == ByNook::Now).filter(|it| self.is_due_to_merge(name, it, now));
        while let Some(task) = tasks.next() {
            match self.merge_if_it_still_may(project, task.id) {
                Ok(false) => {}
                Ok(true) => return Ok(()),
                Err(NotNow::Undecided(why)) => self.note_not_merged_yet(name, task, &why),
                Err(NotNow::Failed(why)) => {
                    self.note_not_merged(name, task, &why, Instant::now());
                    if why.is_no_answer() || is_rate_limit(&why) {
                        for task in tasks {
                            self.note_not_merged(name, task, &why, Instant::now());
                        }
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    /// Nook asked for the merge before `task` was held back, and sends nothing more. Once GitHub says
    /// that the pull request is open, nothing comes of that merge anymore.
    fn find_end_of_merge(
        &self,
        project: &ProjectName,
        task: &Task,
        is_stopped: bool,
    ) -> Result<(), Error> {
        let status = match self.ask_anew(project, task.id) {
            Ok(Some(status)) => status,
            Ok(None) => return Ok(()),
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(task = %task.id, error, "nobody knows whether it is merged");
                return Ok(());
            }
        };
        if status.is_in_merge_queue() {
            // The queue says later what became of it.
            return Ok(());
        }
        let ended = Event::MergeFailed(MergeFailed {
            commit: status.commit,
            detail: "GitHub has not merged it, and it is held back".to_owned(),
            was_held: true,
        });
        let mut store = self.open_store(project)?;
        // It can be merged, or they can have released it meanwhile.
        store.record_if(task.id, vec![ended], |now| now.is_held_too_late(is_stopped))
    }

    /// Returns whether GitHub was asked for the merge and has decided. Then a next round can begin
    /// at once. If it may not be merged anymore, the task says why.
    fn merge_if_it_still_may(&self, project: &Project, id: TaskId) -> Result<bool, NotNow> {
        let name = &project.name;
        let Some(answer) = self.ask_anew(name, id)? else {
            let why = "GitHub does not show the pull request";
            return Err(Error::other(why).into());
        };
        // From here on, nobody else pushes or merges it, and an update of Nook waits.
        let pushing = match Pushing::new(self, name, id) {
            Err(Error::PushInProgress { .. }) => return Ok(false),
            pushing => pushing?,
        };
        let mut store = self.open_store(name)?;
        let task = store.task(id)?;
        let is_stopped = store.stop()?.is_some();
        if task.merge_by_nook(is_stopped) != ByNook::Now {
            return Ok(false);
        }
        if !has_decided(&answer) {
            let why = "GitHub has not decided yet whether it can be merged";
            return Err(NotNow::Undecided(Error::other(why)));
        }
        let target = self.merge_target_now(name, id)?;
        if target.commit != answer.commit {
            return Ok(false);
        }
        let way = match self.way_of_merging(project, &task, &target)? {
            Ok(way) => way,
            Err(why) => {
                store.record_merge_failed(id, failed(&target, &why))?;
                return Ok(false);
            }
        };
        // The last thing that is read, because it can have been changed while GitHub was asked.
        let loaded = load_project(&self.0.nook, name).map(|(_, loaded)| loaded);
        self.note_merge_settings(project, loaded.as_ref().ok(), &mut store)?;
        let started = MergeStarted {
            number: target.number,
            commit: target.commit.clone(),
            base: target.base.as_str().into(),
            method: match way {
                Way::By(method) => Some(method),
                Way::IntoQueue(_) => None,
            },
        };
        let is_as_judged = |now: &Task| merge_target(now).is_ok_and(|now| now == target);
        if !store.record_merge_started(id, started, is_as_judged)? {
            return Ok(false);
        }
        self.send(&mut store, name, &task, &target, &way)?;
        drop(pushing);
        self.after_the_end(name, id)?;
        Ok(true)
    }

    /// Without a clear answer, nobody knows whether it is merged, so the next try asks that first.
    fn send(
        &self,
        store: &mut EventStore,
        project: &ProjectName,
        task: &Task,
        target: &MergeTarget,
        way: &Way,
    ) -> Result<(), NotNow> {
        let github = self.github(&target.repository);
        let (id, number) = (task.id, target.number);
        let sent = match way {
            Way::By(method) => {
                let message = Message::of(*method, task, target);
                github.try_merge(target, *method, message.as_ref())
            }
            Way::IntoQueue(pull_request) => github.try_enqueue(target, pull_request),
        };
        match (sent, way) {
            (Ok(()), Way::By(_)) => {
                tracing::info!(task = %id, number, "nook merged the pull request");
            }
            (Ok(()), Way::IntoQueue(_)) => {
                tracing::info!(task = %id, number, "nook put the pull request into the merge queue");
            }
            (Err(NotMerged::BaseMoved(why)), _) => return Err(NotNow::Undecided(why)),
            (Err(NotMerged::Unknown(why)), _) => return Err(NotNow::Failed(why)),
            (Err(NotMerged::Refused(why)), _) => {
                let why = detail_of(&why);
                tracing::warn!(task = %id, number, error = why, "GitHub refused the merge");
                // GitHub refuses what an earlier try has merged, whose answer got lost.
                if task.has_begun_to_merge() {
                    self.ask_about(project, id)?;
                }
                store.record_merge_failed(id, failed(target, &why))?;
            }
        }
        Ok(())
    }

    /// The way that GitHub offers a person first, or why one of them has to do it.
    fn way_of_merging(
        &self,
        project: &Project,
        task: &Task,
        target: &MergeTarget,
    ) -> Result<Result<Way, String>, Error> {
        let github = self.github(&target.repository);
        let (way, may_rebase) = if target.into_queue {
            let before = github.look_before_queue(target)?;
            if before.skips_ci {
                let why = "the message that GitHub would write for the merge tells it to run no \
                           checks";
                return Ok(Err(why.to_owned()));
            }
            (Way::IntoQueue(before.id), before.may_rebase)
        } else {
            let methods = github.merge_methods()?;
            let method = methods.first().copied();
            let method = method.ok_or_else(|| Error::other("GitHub allows no way of merging"))?;
            (Way::By(method), method == MergeMethod::Rebase)
        };
        if may_rebase && has_merge_commits(&project.git_dir, task, target)? {
            let why = "a rebase leaves out the merge commits of the branch, and what was decided \
                       in them";
            return Ok(Err(why.to_owned()));
        }
        Ok(Ok(way))
    }

    /// Whether both files still ask for the merge. `None` says that one of them cannot be read.
    pub(super) fn note_merge_settings(
        &self,
        project: &Project,
        loaded: Option<&LoadedConfig>,
        store: &mut EventStore,
    ) -> Result<(), Error> {
        for task in store.tasks()? {
            if !task.asks_nook_to_merge() {
                continue;
            }
            let held = !loaded.is_some_and(|loaded| self.still_asks(project, loaded, &task));
            let is_new =
                |task: &Task| task.asks_nook_to_merge() && task.is_merge_turned_off() != held;
            if !is_new(&task) {
                continue;
            }
            let by = HoldBy::Settings;
            let change = Event::MergeHeld(MergeHeld {
                held,
                by,
                what: None,
                ends: None,
            });
            store.record_if(task.id, vec![change], is_new)?;
        }
        Ok(())
    }

    /// The `nook.toml` of the project counts as it is here and as it is in the default branch on
    /// GitHub, because somebody else can have turned it off there.
    fn still_asks(&self, project: &Project, loaded: &LoadedConfig, task: &Task) -> bool {
        let asks = |loaded: &LoadedConfig| {
            let config = &loaded.config;
            config.auto_merge && config.auto_pull_request && task.is_made_for(loaded.base_branch())
        };
        if !asks(loaded) {
            return false;
        }
        let status = task.pull_request_status.as_ref();
        let more = status.and_then(|status| status.if_nook_merges.as_ref());
        let on_github = more.and_then(|more| more.default_branch.as_ref());
        let Some(DefaultBranch { name, commit }) = on_github else {
            return true;
        };
        let repo = &project.git_dir;
        // Nothing is merged before Nook has looked at that commit, and it is here then.
        if *commit == loaded.config_commit || !has_commit(repo, commit).unwrap_or(true) {
            return true;
        }
        load_at(&self.0.nook, repo, name, commit.clone()).is_ok_and(|loaded| asks(&loaded))
    }
}

/// What GitHub said before counts for a person, who is asked. Here, it has to say it now.
fn has_decided(answer: &PullRequestStatus) -> bool {
    answer.mergeability != Mergeability::Unknown && answer.rules != Rules::Unknown
}

fn failed(target: &MergeTarget, detail: &str) -> MergeFailed {
    MergeFailed {
        commit: target.commit.clone(),
        detail: one_line(detail),
        was_held: false,
    }
}

fn has_merge_commits(repo: &Path, task: &Task, target: &MergeTarget) -> Result<bool, Error> {
    let status = task.pull_request_status.as_ref();
    let base = status.and_then(|status| status.base_now.as_ref());
    // Without one, it is not merged anyway.
    let Some(since) = base.and_then(|base| base.merge_base.as_ref()) else {
        return Ok(true);
    };
    let commits = format!("{since}..{}", target.commit);
    let found = git(repo, ["rev-list", "--merges", "--max-count=1", &commits]).line()?;
    Ok(found.is_some())
}

/// Fills in what Nook has to know of the repository before it merges the last commit of `task`.
pub(super) fn look(
    repo: &Path,
    environment: &Environment,
    task: &Task,
    status: &mut PullRequestStatus,
    fetches: &mut Fetches,
) -> Result<(), Error> {
    let mut get = |commit: &str| fetches.get(repo, environment, commit);
    if status.base_now.is_none()
        && let Some(base) = &status.base_commit
    {
        status.base_now = Some(base_now(repo, &mut get, base, &status.commit)?);
    }
    if let (Some(more), Some(used)) = (&mut status.if_nook_merges, task.settings_to_merge_with())
        && let Some(DefaultBranch { commit, .. }) = &more.default_branch
        && { more.settings.as_ref() }.is_none_or(|known| known.commit != used)
    {
        get(commit)?;
        more.settings = Some(SettingsThere {
            commit: used.to_owned(),
            are_there: is_ancestor(repo, used, commit)?,
        });
    }
    Ok(())
}

fn base_now(
    repo: &Path,
    mut get: impl FnMut(&str) -> Result<(), Error>,
    base: &str,
    commit: &str,
) -> Result<BaseNow, Error> {
    const LIST: [&str; 4] = ["ls-tree", "-z", "--name-only", "--full-tree"];
    get(base)?;
    get(commit)?;
    let root = git(repo, LIST).args([base]).entries()?;
    let workflows = git(repo, LIST)
        .args([base, ".github/workflows/"])
        .entries()?;
    let common = git(repo, ["merge-base", "--all", base, commit]).find()?;
    let common = String::from_utf8_lossy(&common.unwrap_or_default()).into_owned();
    let mut common = common.lines();
    let first = common.next().map(str::to_owned);
    Ok(BaseNow {
        checks: BaseChecks::of(&root, &workflows),
        merge_base: first.filter(|_| common.next().is_none()),
    })
}

#[cfg(test)]
mod tests;
