//! An event is stored as its kind and its data as JSON. Both are part of the database format, and a
//! nook reads only databases of its own `VERSION` in the store of `nook-core`. The data of an event
//! is in an `event.rs` next to the code of its feature.
//!
//! A new kind of event, a kind or a field that is renamed or removed, and a new field that is not
//! optional need a higher `VERSION` in the next release, so that no nook fails on an event that it
//! cannot read. A new kind also needs a higher [`crate::protocol::PROTOCOL_VERSION`], because a
//! client that follows a project receives the events.
//!
//! A new [`TaskState`](crate::task::TaskState), a new [`SignalKind`], a new [`Subject`], and a new
//! kind of agent ([`Agent::kind`](crate::config::Agent::kind)) need both too, because an older nook
//! cannot read an event that names one. The change itself raises neither, because then all open
//! pull requests that do so would conflict. `docs/releases.md` says how a release does it.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use crate::account::event::*;
pub use crate::agent::event::*;
use crate::by_hand::ByHand;
pub use crate::by_hand::event::*;
pub use crate::check::event::*;
pub use crate::commit::event::*;
pub use crate::config::event::*;
pub use crate::decision::event::*;
pub use crate::earlier::event::*;
use crate::issue::Issue;
pub use crate::issue::event::*;
pub use crate::judgment::NOTHING_CHECKED;
pub use crate::judgment::event::*;
pub use crate::judgment::risk::event::*;
pub use crate::left::event::*;
pub use crate::limit_wait::event::*;
pub use crate::line_note::event::*;
pub use crate::next_start::event::*;
pub use crate::note::event::*;
pub use crate::note_issue::event::*;
pub use crate::operation::event::*;
pub use crate::prepared::event::*;
pub use crate::prompt::event::*;
pub use crate::pull_request::event::*;
use crate::pull_request::{PullRequestStatus, PullRequestUnreachable};
pub use crate::queue::event::*;
pub use crate::reason::event::*;
pub use crate::recovery::event::*;
pub use crate::refs::event::*;
pub use crate::retry::event::*;
pub use crate::start::event::*;
use crate::task::TaskId;
pub use crate::task::event::*;
pub use crate::worktree::event::*;

#[cfg(any(test, feature = "samples"))]
pub mod samples;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Event {
    // The name of a kind in the database is the variant in snake case.
    TaskCreated(TaskCreated),
    StateChanged(StateChanged),
    CheckResult(CheckResult),
    CommitRecorded(CommitRecorded),
    DiffSummaryRecorded(DiffSummary),
    ProcessGroupStarted(ProcessGroupStarted),
    WorktreePrepared(WorktreePrepared),
    RefsChanged(RefsChanged),
    AgentPrompted(AgentPrompted),
    NoteLeft(AgentNote),
    ChecksPlanned(ChecksPlanned),
    CheckStarted(CheckStarted),
    CheckWaiting(CheckWaiting),
    SignalsFound(SignalsFound),
    ConfigRecorded(ConfigRecorded),
    RiskJudged(Risk),
    WorktreeCreated(WorktreeCreated),
    PullRequestRecorded(PullRequest),
    PullRequestObserved(Box<PullRequestStatus>),
    PullRequestUnreachable(PullRequestUnreachable),
    PushFailed(PushFailed),
    MergeHeld(MergeHeld),
    MergeStarted(MergeStarted),
    MergeFailed(MergeFailed),
    IssueOpened(IssueOpened),
    ProcessesLeft(ProcessesLeft),
    AgentExtended(AgentExtended),
    IssueChanged(IssueChange),
    IssueUpdated(Issue),
    Rescheduled(Rescheduled),
    BlockersChanged(BlockersChanged),
    PriorityChanged(PriorityChanged),
    OperationRefused(OperationRefused),
    SessionReported(SessionReported),
    AgentUnheard(AgentUnheard),
    EndAnnounced(EndAnnounced),
    DoneSaid(DoneSaid),
    StartConflicted(StartConflict),
    StartFound(BuiltOn),
    ChangesTaken(BuiltOn),
    UpdatePrepared(Box<Update>),
    UpdateConflicted(Box<UpdateConflict>),
    StartFailed(StartFailed),
    AccountTaken(AccountTaken),
    ConversationLeft(ConversationLeft),
    PromptChanged(PromptChanged),
    PromptAdded(PromptAdded),
    AgentStarted(AgentStarted),
    ResumeDeclined(ResumeDeclined),
    BranchLeft(BranchLeft),
    CommitsFound(CommitsFound),
    CommitsTaken(Box<ByHand>),
    LineNoted(LineNoted),
    LineNoteSettled(LineNoteSettled),
    LineNotesFollowed(LineNotesFollowed),
    ReasonsSeen(ReasonsSeen),
}

/// On the wire it reads
/// `{"seq":5,"task":1,"recorded_at_ms":1700000000000,"kind":"state_changed","data":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedEvent {
    pub seq: u64,
    pub task: TaskId,
    /// To the millisecond.
    #[serde(rename = "recorded_at_ms", with = "unix_millis")]
    pub recorded_at: SystemTime,
    #[serde(flatten)]
    pub event: Event,
}

/// This is 0 for a time before the epoch.
#[must_use]
pub fn to_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

#[must_use]
pub fn from_millis(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// As a whole number of milliseconds since the epoch.
#[allow(clippy::missing_errors_doc, reason = "serde calls these")]
pub mod unix_millis {
    use std::time::SystemTime;

    use serde::{Deserialize, Deserializer, Serializer};

    use super::{from_millis, to_millis};

    pub fn serialize<S: Serializer>(time: &SystemTime, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(to_millis(*time))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<SystemTime, D::Error> {
        i64::deserialize(deserializer).map(from_millis)
    }

    pub mod optional {
        use std::time::SystemTime;

        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        use super::{from_millis, to_millis};

        #[allow(
            clippy::ref_option,
            clippy::trivially_copy_pass_by_ref,
            reason = "serde calls it so"
        )]
        pub fn serialize<S: Serializer>(
            time: &Option<SystemTime>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            time.map(to_millis).serialize(serializer)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<SystemTime>, D::Error> {
            Option::<i64>::deserialize(deserializer).map(|millis| millis.map(from_millis))
        }
    }
}

/// As a whole number of milliseconds.
#[allow(clippy::missing_errors_doc, reason = "serde calls these")]
pub mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }
}
