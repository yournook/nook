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

use super::detail_of;
use crate::Error;
use crate::records::config::{LoadedConfig, load_at, load_project};
use crate::records::pull_request::{
    self, BaseChecks, BaseNow, ByNook, MergeMethod, MergeTarget, Mergeability, Message,
    PullRequestStatus, Rules, merge_target,
};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::bases::has_commit;
use crate::repository::git::git;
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

impl Scheduler {
    /// Merges one at most, because GitHub decides about the others anew once the base branch has
    /// moved.
    pub(super) fn merge_what_passed(&self, project: &Project) -> Result<(), Error> {
        let store = self.open_store(&project.name)?;
        let is_stopped = store.stop()?.is_some();
        let mut tasks = store.tasks()?;
        tasks.retain(|task| task.merge_by_nook(is_stopped) == ByNook::Now);
        for Task { id, .. } in tasks {
            match self.merge_if_it_still_may(project, id) {
                Ok(false) => {}
                Ok(true) => return Ok(()),
                Err(error) => {
                    let detail = describe(&error);
                    tracing::warn!(task = %id, error = detail, "could not merge the pull request");
                    if error.is_no_answer() {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }

    /// Returns whether GitHub was asked for the merge, also if it refused or did not answer.
    fn merge_if_it_still_may(&self, project: &Project, id: TaskId) -> Result<bool, Error> {
        let name = &project.name;
        let Some(answer) = self.ask_anew(name, id)? else {
            return Ok(false);
        };
        // From here on, nobody else pushes or merges it, and an update of Nook waits.
        let pushing = match Pushing::new(self, name, id) {
            Err(Error::PushInProgress { .. }) => return Ok(false),
            pushing => pushing?,
        };
        let mut store = self.open_store(name)?;
        let task = store.task(id)?;
        let is_stopped = store.stop()?.is_some();
        if !has_decided(&answer) || task.merge_by_nook(is_stopped) != ByNook::Now {
            return Ok(false);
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

    fn send(
        &self,
        store: &mut EventStore,
        project: &ProjectName,
        task: &Task,
        target: &MergeTarget,
        way: &Way,
    ) -> Result<(), Error> {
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
            (Err(error), _) => {
                let detail = describe(&error);
                tracing::warn!(task = %id, number, error = detail, "the merge has no good end");
                if !pull_request::is_refusal(&error) {
                    // The next round asks what became of it.
                    return Ok(());
                }
                // GitHub refuses what an earlier try has merged, whose answer got lost.
                if task.has_begun_to_merge() {
                    self.ask_about(project, id)?;
                }
                store.record_merge_failed(id, failed(target, &detail_of(error)))?;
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
            if held == task.is_merge_turned_off() {
                continue;
            }
            let by = HoldBy::Settings;
            let change = Event::MergeHeld(MergeHeld { held, by });
            store.record_if(task.id, vec![change], |now| {
                now.asks_nook_to_merge() && now.is_merge_turned_off() != held
            })?;
        }
        Ok(())
    }

    /// The `nook.toml` of the project counts as it is here and as it is on GitHub, because somebody
    /// else can have turned it off there.
    fn still_asks(&self, project: &Project, loaded: &LoadedConfig, task: &Task) -> bool {
        let asks = |loaded: &LoadedConfig| {
            let config = &loaded.config;
            config.auto_merge && config.auto_pull_request && task.is_made_for(loaded.base_branch())
        };
        if !asks(loaded) {
            return false;
        }
        let status = task.pull_request_status.as_ref();
        let on_github = status.and_then(|status| status.base_commit.as_ref());
        let Some(commit) = on_github.filter(|_| loaded.base_branch() == loaded.branch) else {
            return true;
        };
        let (repo, branch) = (&project.git_dir, &loaded.branch);
        // One that is not here yet is fetched before anything is merged into it.
        if *commit == loaded.config_commit || !has_commit(repo, commit).unwrap_or(true) {
            return true;
        }
        load_at(&self.0.nook, repo, branch, commit.clone()).is_ok_and(|loaded| asks(&loaded))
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

pub(super) fn base_now(
    repo: &Path,
    environment: &Environment,
    base: &str,
    commit: &str,
) -> Result<BaseNow, Error> {
    const LIST: [&str; 4] = ["ls-tree", "-z", "--name-only", "--full-tree"];
    pull_request::fetch(repo, environment, base)?;
    pull_request::fetch(repo, environment, commit)?;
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
