//! Bringing the base branch in because the repository requires a pull request to be up to date with
//! it. [`base_turn`] is the only place that decides for which task Nook does that.
//!
//! Each merge puts every other pull request behind again. So only one of them gets the base branch
//! at a time, or else the checks on GitHub would run for all of them each time.

use std::cmp::Reverse;

use nook_words::{list, say};
use serde::{Deserialize, Serialize};

use super::readiness::if_open;
use super::{BaseBranch, ByNook, Checks, Held, Readiness, Rules, Wait};
use crate::event::Update;
use crate::task::{Need, Task, TaskId, TaskState};

/// What Nook merged for that since the last agent of the task began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroughtIn {
    pub base: BaseBranch,
    /// The last merge, which the task has as its commit once its gates begin.
    pub commit: String,
    /// More than once if the base branch moved again before the pull request was merged.
    pub times: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BaseTurn {
    Next,
    /// This one is to be merged first.
    After {
        task: TaskId,
    },
}

/// For a person who looks at the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpToDate {
    pub base: BaseBranch,
    /// See [`BroughtIn::times`].
    pub times: u32,
    /// `None` if the pull request does not wait for the base branch, or if Nook does not bring that
    /// in by itself.
    pub turn: Option<BaseTurn>,
}

impl UpToDate {
    #[must_use]
    pub fn describe(&self) -> String {
        let base = &self.base;
        let times = (self.times > 0).then(|| {
            say!(
                one "nook brought {base} in {count} time",
                many "nook brought {base} in {count} times",
                count = self.times,
                base
            )
        });
        let turn = self.turn.map(|turn| match turn {
            BaseTurn::Next => say!("nook brings {base} in next", base),
            BaseTurn::After { task } => {
                say!("nook brings {base} in after task {id}", base, id = task)
            }
        });
        list(times.as_deref().into_iter().chain(turn.as_deref()))
    }
}

/// When Nook brings the base branch into `task`, which is one of `tasks`. `None` if the pull request
/// does not wait for that, or waits for something else too.
#[must_use]
pub fn base_turn(task: &Task, tasks: &[Task], project_is_stopped: bool) -> Option<BaseTurn> {
    if project_is_stopped || !task.waits_only_for_base() {
        return None;
    }
    let is_by_nook = |task: &Task| task.is_for_nook_to_merge(project_is_stopped);
    // One that is under way stays first, so that what was done for it is not in vain.
    let order = |task: &Task| {
        let is_begun = task.brought_in.is_some();
        (
            task.is_held_by_person(),
            Reverse(is_by_nook(task)),
            Reverse(is_begun),
            task.id,
        )
    };
    let base = task.pull_request_base();
    let others =
        || { tasks.iter() }.filter(|it| it.id != task.id && it.pull_request_base() == base);
    // A person can take their time with a merge, which must not hold up those that Nook does.
    let is_before =
        |other: &Task| other.can_be_merged_next() && (is_by_nook(other) || !is_by_nook(task));
    let first = { others().find(|it| it.is_getting_base()) }
        .or_else(|| others().find(|it| is_before(it)))
        .or_else(|| {
            let waiting = others().filter(|it| it.waits_only_for_base());
            let first = waiting.min_by_key(|it| order(it))?;
            (order(first) < order(task)).then_some(first)
        });
    Some(first.map_or(BaseTurn::Next, |first| BaseTurn::After { task: first.id }))
}

impl Task {
    /// Nothing but the base branch is missing for a merge, whoever does that. GitHub says so only
    /// if the rule is there and everything else that it requires is met.
    #[must_use]
    pub fn waits_only_for_base(&self) -> bool {
        self.lacks_only_base() && !self.needs_person()
    }

    /// Also if Nook failed to do it, so that a person can have it tried again, or does not want to
    /// wait for the other tasks.
    #[must_use]
    pub fn may_bring_base_in(&self) -> bool {
        let needs = self.needs_from_person();
        self.lacks_only_base() && needs.iter().all(|need| *need == Need::BaseFailed)
    }

    /// What an update that a person asks for now merges, or `None` if that is about the tasks that
    /// it needs.
    #[must_use]
    pub fn base_for_update(&self) -> Option<&BaseBranch> {
        self.pull_request_base()
            .filter(|_| self.may_bring_base_in())
    }

    fn lacks_only_base(&self) -> bool {
        let Some((pull_request, status)) = self.pull_request.as_ref().zip(self.open_status())
        else {
            return false;
        };
        let open = if_open(pull_request, status);
        let has_earlier = { self.earlier.iter() }.any(|it| !it.is_merged() && it.now.is_some());
        status.rules == Rules::Behind
            && !status.has_merge_queue()
            && !status.is_draft
            && !status.is_before_base_moved
            && !open.has_other_commits
            && matches!(open.checks, Checks::Passed | Checks::None)
            && self.pull_request_unreachable.is_none()
            && self.commit.as_ref() == Some(&pull_request.commit)
            && self.by_hand.is_none()
            && !has_earlier
            && self.state == TaskState::Passed
    }

    /// The commit that passed is a merge that Nook made for the pull request, which lacks it. So
    /// Nook pushes it whatever the settings say about a first push.
    #[must_use]
    pub fn has_base_to_push(&self) -> bool {
        let is_passed = self.state == TaskState::Passed && self.has_base_as_commit();
        is_passed && self.open_status().is_some() && super::lacks_commit(self)
    }

    /// Nook merged the base branch, and the gates, the push, or the checks on GitHub are not over.
    fn is_getting_base(&self) -> bool {
        if self.state == TaskState::Verifying {
            return self.brought_in.is_some();
        }
        let waits = match self.pull_request_readiness() {
            Readiness::Open(open) => open.waits(),
            Readiness::NotPushed => self.has_base_to_push(),
            Readiness::NeedsYou(_) | Readiness::Merged => false,
        };
        self.has_base_as_commit() && waits && !self.needs_person()
    }

    /// The commit of the task is a merge that Nook made for the pull request. So what is new in it is
    /// from the base branch, and not from an agent.
    #[must_use]
    pub fn has_base_as_commit(&self) -> bool {
        let merged = self.brought_in.as_ref().map(|it| &it.commit);
        merged.is_some() && merged == self.commit.as_ref()
    }

    fn can_be_merged_next(&self) -> bool {
        self.pull_request_to_merge().is_ok() && !self.needs_person() && !self.is_held_by_person()
    }

    /// Nook merges it, or would if it were up to date, without a person who does something first.
    fn is_for_nook_to_merge(&self, project_is_stopped: bool) -> bool {
        let passes = |wait: &Wait<'_>| matches!(wait, Wait::Checks | Wait::BaseMoved);
        match self.merge_by_nook(project_is_stopped) {
            ByNook::NotYet(Wait::Readiness) => { self.open_status() }.is_some_and(|status| {
                status
                    .keeps_nook_from_merging()
                    .is_none_or(|it| passes(&it))
            }),
            ByNook::Now | ByNook::NotYet(Wait::BaseUnknown | Wait::NoAnswer | Wait::NotDone(_)) => {
                true
            }
            ByNook::NotYet(wait) => passes(&wait),
            ByNook::Off | ByNook::Never(_) | ByNook::Held(_) => false,
        }
    }

    fn is_held_by_person(&self) -> bool {
        let ByNook::Held(holds) = self.merge_by_nook(false) else {
            return false;
        };
        let is_it = |hold: &Held<'_>| matches!(hold, Held::ByPerson { .. });
        holds.iter().any(is_it)
    }

    /// After a push, GitHub has not said it again yet.
    fn pull_request_base(&self) -> Option<&BaseBranch> {
        let is_open = self.pull_request.is_some() && self.pull_request_status.is_none();
        let brought_in = self.brought_in.as_ref().filter(|_| is_open);
        { self.open_status().map(|status| &status.base) }.or(brought_in.map(|it| &it.base))
    }

    pub(crate) fn note_base(&mut self, update: &Update) {
        let Some(base) = update.base.as_ref().filter(|_| update.for_pull_request) else {
            return;
        };
        let before = self.brought_in.as_ref().map_or(0, |it| it.times);
        self.brought_in = Some(Box::new(BroughtIn {
            base: base.clone(),
            commit: update.merged.clone(),
            times: before.saturating_add(1),
        }));
    }

    /// `self` is one of `tasks`. `None` if there is nothing to say.
    #[must_use]
    pub fn up_to_date(&self, tasks: &[Self], project_is_stopped: bool) -> Option<UpToDate> {
        if self.state.is_closed() {
            return None;
        }
        let turn = base_turn(self, tasks, project_is_stopped);
        let brought_in = self.brought_in.as_ref();
        let base = match turn {
            Some(_) => self.pull_request_base()?,
            None => &brought_in?.base,
        };
        Some(UpToDate {
            base: base.clone(),
            times: brought_in.map_or(0, |it| it.times),
            turn,
        })
    }
}

#[cfg(test)]
mod tests;
