//! Bringing the base branch in because the repository requires a pull request to be up to date with
//! it. [`base_turn`] is the only place that decides for which task Nook does that.
//!
//! Each merge puts every other pull request behind again. So only one of them gets the base branch
//! at a time, or else the checks on GitHub would run for all of them each time.

use std::cmp::Reverse;
use std::time::{Duration, SystemTime};

use nook_words::{list, say};
use serde::{Deserialize, Serialize};

use super::at_base::BroughtIn;
use super::readiness::if_open;
use super::{BaseBranch, ByNook, Checks, Held, Readiness, Rules, Wait};
use crate::age::age;
use crate::event::unix_millis;
use crate::task::{Need, Task, TaskId, TaskState};

/// How long after a push the others wait for the merge.
const TURN: Duration = Duration::from_hours(1);

/// After so many pushes without a merge, a person decides how it goes on.
const MAX_ROUNDS: u32 = 3;

/// What holds for all tasks of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaseRow {
    pub project_is_stopped: bool,
    /// The setting `take_in_base`.
    pub nook_brings_it_in: bool,
    pub now: SystemTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BaseTurn {
    /// Nook brings the base branch in as soon as it can.
    Next,
    /// It is the turn of this task, and it does not wait for the base branch now.
    Now {
        #[serde(rename = "since_ms", with = "unix_millis")]
        since: SystemTime,
    },
    /// This one is to be merged first.
    After {
        task: TaskId,
        /// `None` if its turn has not begun.
        #[serde(default, rename = "since_ms", with = "unix_millis::optional")]
        since: Option<SystemTime>,
    },
    /// A gate of this one did not pass with what the base branch has now.
    Broken { task: TaskId },
    /// The settings leave it to a person.
    ByPerson,
}

/// For a person who looks at the task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpToDate {
    pub base: BaseBranch,
    /// How often Nook merged it since an agent worked on the task last.
    pub times: u32,
    /// `None` if there is nothing to wait for.
    pub turn: Option<BaseTurn>,
}

impl UpToDate {
    #[must_use]
    pub fn describe(&self, now: SystemTime) -> String {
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
            BaseTurn::Now { since } => {
                say!(
                    "the turn of this task began {age} ago",
                    age = age(since, now)
                )
            }
            BaseTurn::After { task, since: None } => {
                say!("nook brings {base} in after task {id}", base, id = task)
            }
            BaseTurn::After {
                task,
                since: Some(since),
            } => say!(
                "nook brings {base} in after task {id}, whose turn began {age} ago",
                base,
                id = task,
                age = age(since, now)
            ),
            BaseTurn::Broken { task } => say!(
                "a gate of task {id} did not pass with the last changes of {base}, so nook waits \
                 until {base} moves or you update one of the tasks",
                base,
                id = task
            ),
            BaseTurn::ByPerson => say!(
                "GitHub wants it up to date with {base}, and `take_in_base = false` leaves that \
                 to you: `U` or `nook task update` does it",
                base
            ),
        });
        list(times.as_deref().into_iter().chain(turn.as_deref()))
    }
}

/// Whose turn it is, as `task` sees it, which is one of `tasks`. `None` if it waits for nobody and
/// nobody waits for it.
///
/// Nook brings the base branch into the one that is [`BaseTurn::Next`].
#[must_use]
pub fn base_turn(task: &Task, tasks: &[Task], row: BaseRow) -> Option<BaseTurn> {
    let BaseRow {
        project_is_stopped,
        nook_brings_it_in,
        now,
    } = row;
    if !task.waits_only_for_base() {
        let since = task.turn_since(now).filter(|_| task.holds_the_others(now));
        return since.map(|since| BaseTurn::Now { since });
    }
    if !nook_brings_it_in {
        return Some(BaseTurn::ByPerson);
    }
    if project_is_stopped {
        return None;
    }
    let is_by_nook = |task: &Task| task.is_for_nook_to_merge(project_is_stopped);
    // One that is under way stays first, so that what was done for it is not in vain.
    let order = |task: &Task| {
        (
            task.is_held_by_person(),
            Reverse(is_by_nook(task)),
            task.turn_since(now).is_none(),
            task.in_row_since(now),
            task.id,
        )
    };
    let base = task.pull_request_base();
    let others =
        || { tasks.iter() }.filter(|it| it.id != task.id && it.pull_request_base() == base);
    // A person can take their time with a merge, which must not hold up those that Nook does.
    let is_before =
        |other: &Task| other.can_be_merged_next(now) && (is_by_nook(other) || !is_by_nook(task));
    let after = |other: &Task, since| BaseTurn::After {
        task: other.id,
        since,
    };
    if let Some(first) = others().find(|it| it.is_getting_base(now)) {
        return Some(after(first, first.turn_since(now)));
    }
    if let Some(broken) = broken_by_base(task, tasks) {
        return Some(BaseTurn::Broken { task: broken });
    }
    if let Some(first) = others().find(|it| is_before(it)) {
        return Some(after(
            first,
            first.turn_since(now).or(first.at_base.pushed_at),
        ));
    }
    let waiting = others().filter(|it| it.waits_only_for_base());
    let first = waiting.min_by_key(|it| order(it));
    let first = first.filter(|first| order(first) < order(task));
    Some(first.map_or(BaseTurn::Next, |it| after(it, it.turn_since(now))))
}

/// The task whose gates say what is broken in the commit that `task` would get. Once a person
/// updated another one since, they want to know it of that one too.
fn broken_by_base(task: &Task, tasks: &[Task]) -> Option<TaskId> {
    let status = task.open_status()?;
    let is_open = |it: &&Task| !it.state.is_closed();
    let broke = |it: &Task| {
        let broke = it.at_base.broke.as_ref()?;
        let is_it = broke.base == status.base && Some(&broke.tip) == status.base_commit.as_ref();
        is_it.then_some((broke.event, it.id))
    };
    let (event, id) = { tasks.iter().filter(is_open) }.filter_map(broke).max()?;
    let was_asked_since =
        |it: &Task| it.pull_request_base() == Some(&status.base) && it.at_base.asked > Some(event);
    (!tasks.iter().any(was_asked_since)).then_some(id)
}

impl Task {
    /// Nothing but the base branch is missing for a merge, whoever does that. GitHub says so only
    /// if the rule is there and everything else that it requires is met.
    #[must_use]
    pub fn waits_only_for_base(&self) -> bool {
        self.lacks_only_base() && !self.needs_person()
    }

    /// For a person who does not want to wait for the other tasks, or after Nook failed to do it,
    /// stopped doing it, or did it and the task did not pass.
    #[must_use]
    pub fn may_bring_base_in(&self) -> bool {
        let is_about_base = |need: &Need<'_>| matches!(need, Need::BaseFailed | Need::BaseMoves);
        self.did_not_pass_with_base()
            || self.lacks_only_base() && self.needs_from_person().iter().all(is_about_base)
    }

    /// What an update that a person asks for now merges, or `None` if that is about the tasks that
    /// it needs.
    #[must_use]
    pub fn base_for_update(&self) -> Option<&BaseBranch> {
        self.pull_request_base()
            .filter(|_| self.may_bring_base_in())
    }

    fn did_not_pass_with_base(&self) -> bool {
        let state = self.verdict_state();
        self.has_base_as_commit()
            && matches!(state, TaskState::Failed | TaskState::NeedsReview)
            && self.rejection().is_none()
            && self.by_hand.is_none()
            && self.open_status().is_some()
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

    /// Nook brought the base branch in and pushed it again and again, and each time it moved before
    /// the merge.
    pub(crate) fn is_outrun_by_base(&self) -> bool {
        let rounds = self.at_base.brought_in.as_ref().map_or(0, |it| it.rounds);
        rounds >= MAX_ROUNDS && self.lacks_only_base()
    }

    /// The commit that passed is a merge that Nook made for the pull request, which lacks it. So
    /// Nook pushes it whatever the settings say about a first push.
    #[must_use]
    pub fn has_base_to_push(&self) -> bool {
        let is_passed = self.state == TaskState::Passed && self.has_base_as_commit();
        is_passed && self.open_status().is_some() && super::lacks_commit(self)
    }

    /// Whether Nook brings the base branch in once more instead of the push, if that has moved
    /// again. Only once, because it can move during each run of the gates, and never after a person
    /// approved what there is.
    #[must_use]
    pub fn may_get_newer_base(&self) -> bool {
        let is_approved = self.previous_state == Some(TaskState::NeedsReview);
        let unpushed = self.at_base.brought_in.as_ref().map(|it| it.unpushed);
        self.has_base_to_push() && unpushed == Some(1) && !is_approved
    }

    /// Nook merged the base branch, and the gates, the push, or the checks on GitHub are not over.
    fn is_getting_base(&self, now: SystemTime) -> bool {
        if self.state == TaskState::Verifying {
            return self.at_base.brought_in.is_some();
        }
        let is_not_pushed = { self.push_failed.as_ref() }.is_some_and(|it| !it.tries_again);
        let waits = match self.pull_request_readiness() {
            Readiness::Open(open) => open.waits(),
            Readiness::NotPushed => self.has_base_to_push() && !is_not_pushed,
            Readiness::NeedsYou(_) | Readiness::Merged => false,
        };
        let is_passed = self.state == TaskState::Passed && self.has_base_as_commit();
        is_passed && waits && !self.needs_person() && self.turn_ended(now).is_none()
    }

    /// The commit of the task is a merge that Nook made for the pull request. So what is new in it is
    /// from the base branch, and not from an agent.
    #[must_use]
    pub fn has_base_as_commit(&self) -> bool {
        let merged = self.at_base.brought_in.as_ref().map(|it| &it.commit);
        merged.is_some() && merged == self.commit.as_ref()
    }

    fn can_be_merged_next(&self, now: SystemTime) -> bool {
        self.pull_request_to_merge().is_ok()
            && !self.needs_person()
            && !self.is_held_by_person()
            && self.turn_ended(now).is_none()
    }

    fn holds_the_others(&self, now: SystemTime) -> bool {
        self.is_getting_base(now) || self.can_be_merged_next(now)
    }

    /// When the others stopped waiting for its merge.
    pub(super) fn turn_ended(&self, now: SystemTime) -> Option<SystemTime> {
        let at_base = &self.at_base;
        let late = at_base.pushed_at.map(|at| at + TURN);
        { at_base.merge_failed_at }.or(late.filter(|late| *late <= now))
    }

    /// When Nook began to bring the base branch in, unless that turn is over.
    fn turn_since(&self, now: SystemTime) -> Option<SystemTime> {
        let brought_in = self.at_base.brought_in.as_ref()?;
        self.turn_ended(now).is_none().then_some(brought_in.since)
    }

    /// After its turn, it begins at the end of the row.
    fn in_row_since(&self, now: SystemTime) -> Option<SystemTime> {
        let had_turn = self.at_base.brought_in.is_some();
        { self.turn_ended(now).filter(|_| had_turn) }.or(self.at_base.pushed_at)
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
    #[must_use]
    pub fn pull_request_base(&self) -> Option<&BaseBranch> {
        let is_open = self.pull_request.is_some() && self.pull_request_status.is_none();
        let brought_in = self.at_base.brought_in.as_ref().filter(|_| is_open);
        { self.open_status().map(|status| &status.base) }.or(brought_in.map(|it| &it.base))
    }

    /// `self` is one of `tasks`. `None` if there is nothing to say.
    #[must_use]
    pub fn up_to_date(&self, tasks: &[Self], row: BaseRow) -> Option<UpToDate> {
        if self.state.is_closed() {
            return None;
        }
        let turn = base_turn(self, tasks, row);
        let brought_in: Option<&BroughtIn> = self.at_base.brought_in.as_ref();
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
