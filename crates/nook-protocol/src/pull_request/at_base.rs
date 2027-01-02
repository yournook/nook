//! What happened to a task because its pull request has to be up to date with its base branch. What
//! follows from that, [`super::up_to_date`] decides.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::BaseBranch;
use crate::event::{Event, RecordedEvent, StateChanged, Update, unix_millis};
use crate::task::{Task, TaskState};

/// What the events say about it, see [`fold`](crate::task::fold).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AtBase {
    pub(super) brought_in: Option<BroughtIn>,
    pub(super) broke: Option<Broke>,
    /// The event of the last update that a person asked for.
    pub(super) asked: Option<u64>,
    /// `None` also as soon as Nook merged the base branch again.
    #[serde(rename = "pushed_at_ms", with = "unix_millis::optional")]
    pub(super) pushed_at: Option<SystemTime>,
    /// Since that push.
    #[serde(rename = "merge_failed_at_ms", with = "unix_millis::optional")]
    pub(super) merge_failed_at: Option<SystemTime>,
}

/// What Nook merged for the pull request since an agent worked on the task last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct BroughtIn {
    pub(super) base: BaseBranch,
    /// What was merged of it last.
    pub(super) tip: String,
    /// The last merge, which the task has as its commit once its gates begin.
    pub(super) commit: String,
    pub(super) times: u32,
    /// How many of them were made since the last push or since a person asked for one.
    pub(super) unpushed: u32,
    /// How many were pushed since a person asked for one.
    pub(super) rounds: u32,
    /// When the turn of the task began.
    #[serde(rename = "since_ms", with = "unix_millis")]
    pub(super) since: SystemTime,
}

/// A gate did not pass with this commit of the base branch, and did before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Broke {
    pub(super) base: BaseBranch,
    pub(super) tip: String,
    pub(super) event: u64,
}

impl AtBase {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn note_push(&mut self, commit: &str, at: SystemTime) {
        self.pushed_at = Some(at);
        self.merge_failed_at = None;
        if let Some(merge) = self.brought_in.as_mut().filter(|it| it.commit == commit) {
            merge.unpushed = 0;
            merge.rounds = merge.rounds.saturating_add(1);
        }
    }
}

impl Task {
    /// Everything else that the event says about `self` is known by then.
    pub(crate) fn note_at_base(&mut self, recorded: &RecordedEvent) {
        let (event, at) = (recorded.seq, recorded.recorded_at);
        match &recorded.event {
            Event::StateChanged(change) => self.note_end_with_base(change, event),
            Event::UpdatePrepared(update) => self.note_base(update, event, at),
            Event::PullRequestRecorded(pushed) => self.at_base.note_push(&pushed.commit, at),
            Event::MergeFailed(_) => self.at_base.merge_failed_at = Some(at),
            _ => {}
        }
    }

    fn note_base(&mut self, update: &Update, event: u64, at: SystemTime) {
        let Some(base) = update.base.as_ref().filter(|_| update.for_pull_request) else {
            return;
        };
        let goes_on = self.turn_ended(at).is_none();
        let at_base = &mut *self.at_base;
        let before = at_base.brought_in.take();
        let since = { before.as_ref() }.map(|it| it.since).filter(|_| goes_on);
        let of_nook = before.as_ref().filter(|_| !update.by_person);
        at_base.brought_in = Some(BroughtIn {
            base: base.clone(),
            tip: update.built_on.start.clone(),
            commit: update.merged.clone(),
            times: before.as_ref().map_or(0, |it| it.times).saturating_add(1),
            unpushed: of_nook.map_or(0, |it| it.unpushed).saturating_add(1),
            rounds: of_nook.map_or(0, |it| it.rounds),
            since: since.unwrap_or(at),
        });
        if update.by_person {
            at_base.asked = Some(event);
        }
        (at_base.pushed_at, at_base.merge_failed_at) = (None, None);
    }

    fn note_end_with_base(&mut self, change: &StateChanged, event: u64) {
        if change.from == TaskState::Running && !change.goes_back() {
            self.at_base.brought_in = None;
        }
        if !self.has_base_as_commit() {
            return;
        }
        match self.state {
            TaskState::Passed => self.at_base.broke = None,
            TaskState::Failed | TaskState::NeedsReview
                if change.from == TaskState::Verifying && self.checks_passed == Some(false) =>
            {
                let brought_in = self.at_base.brought_in.as_ref();
                self.at_base.broke = brought_in.map(|it| Broke {
                    base: it.base.clone(),
                    tip: it.tip.clone(),
                    event,
                });
            }
            _ => {}
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{AtBase, Broke, BroughtIn};

    #[must_use]
    pub fn sample_at_base() -> AtBase {
        let since = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
        AtBase {
            brought_in: Some(BroughtIn {
                base: "main".into(),
                tip: "ba5e2".to_owned(),
                commit: "c0ffee".to_owned(),
                times: 2,
                unpushed: 1,
                rounds: 1,
                since,
            }),
            broke: Some(Broke {
                base: "main".into(),
                tip: "ba5e2".to_owned(),
                event: 41,
            }),
            asked: Some(40),
            pushed_at: Some(since),
            merge_failed_at: Some(since),
        }
    }
}
