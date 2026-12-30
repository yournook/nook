//! The events recorded for a task.
//!
//! An event is stored as its kind and its data as JSON. Both are part of the
//! database format, and a nook reads only databases of its own `VERSION` in
//! [`crate::store`].
//!
//! The data of an event is in an `event.rs` next to the code of its feature, and
//! [`Event`] has one line for each kind.
//!
//! A new kind of event is a new variant of [`Event`]. The next release then has a higher
//! `VERSION`, so that no nook fails on an event that it cannot read. The same goes for a
//! kind or a field that is renamed or removed, and for a new field that is not optional.
//!
//! Events are also part of the wire protocol, where a client that follows a
//! project receives them as they are recorded. After a new kind of event, the next
//! release therefore also raises [`crate::protocol::PROTOCOL_VERSION`], so that a
//! client that does not know the kind never meets it.
//!
//! A new [`TaskState`], a new [`SignalKind`], a new [`Subject`], and a new kind of agent
//! ([`Agent::kind`](crate::config::Agent::kind)) need both too, because an older nook cannot
//! read an event that names one. The change itself raises neither, because then all open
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
pub use crate::during::event::*;
pub use crate::earlier::event::*;
pub use crate::file_plan::event::*;
use crate::issue::Issue;
pub use crate::issue::event::*;
pub use crate::judgment::NOTHING_CHECKED;
pub use crate::judgment::event::*;
pub use crate::judgment::risk::event::*;
pub use crate::lead::event::*;
pub use crate::left::event::*;
pub use crate::limit_wait::event::*;
pub use crate::next_start::event::*;
pub use crate::note::event::*;
pub use crate::note_issue::event::*;
pub use crate::operation::event::*;
pub use crate::prepared::event::*;
pub use crate::prompt::event::*;
pub use crate::pull_request::closing::NotDropped;
pub use crate::pull_request::event::*;
pub use crate::pull_request::rerun::{AskedBy, CheckAgain, ChecksNotRunAgain, ChecksRunAgain};
use crate::pull_request::{PullRequestStatus, PullRequestUnreachable};
pub use crate::queue::event::*;
pub use crate::recovery::event::*;
pub use crate::refs::event::*;
pub use crate::retry::event::*;
pub use crate::retry_stop::event::*;
pub use crate::start::event::*;
pub use crate::taken_in::event::*;
use crate::task::TaskId;
#[cfg(doc)]
use crate::task::TaskState;
pub use crate::task::event::*;
pub use crate::worktree::event::*;

/// Something that happened to a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Event {
    // One line for each kind. Its name in the database is the variant in snake case.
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
    StartConflicted(StartConflict),
    StartFound(BuiltOn),
    ChangesTaken(BuiltOn),
    UpdatePrepared(Box<Update>),
    UpdateConflicted(Box<UpdateConflict>),
    TaskTakenIn(TaskTakenIn),
    StartFailed(StartFailed),
    AgentSentBack(AgentSentBack),
    GateWithoutResult(GateWithoutResult),
    ChecksRunAgain(ChecksRunAgain),
    ChecksNotRunAgain(ChecksNotRunAgain),
    AccountTaken(AccountTaken),
    Replanned(Box<Replanned>),
    ReposGiven(crate::reach::ReposGiven),
    ReposCompared(crate::reach::ReposCompared),
    ConversationLeft(ConversationLeft),
    PromptChanged(PromptChanged),
    PromptAdded(PromptAdded),
    NotDropped(NotDropped),
    AgentStarted(AgentStarted),
    ResumeDeclined(ResumeDeclined),
    RetriesAllowed(RetriesAllowed),
    RetryTakenOver(RetryTakenOver),
    BranchLeft(BranchLeft),
    CommitsFound(CommitsFound),
    /// The run that begins takes these commits over.
    CommitsTaken(Box<ByHand>),
    LeadActed(Box<LeadActed>),
}

/// An event as stored.
///
/// On the wire it reads
/// `{"seq":5,"task":1,"recorded_at_ms":1700000000000,"kind":"state_changed","data":{...}}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedEvent {
    /// The position of the event among all events of the project, from 1.
    pub seq: u64,
    /// The task the event belongs to.
    pub task: TaskId,
    /// When the event was recorded, to the millisecond.
    #[serde(rename = "recorded_at_ms", with = "unix_millis")]
    pub recorded_at: SystemTime,
    /// The event.
    #[serde(flatten)]
    pub event: Event,
}

/// The milliseconds since the epoch that stand for `time`, or 0 for a time
/// before the epoch.
pub(crate) fn to_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| {
        i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
    })
}

/// The time that `millis` milliseconds since the epoch stand for.
pub(crate) fn from_millis(millis: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(millis).unwrap_or(0))
}

/// Stores a [`SystemTime`] as a whole number of milliseconds since the epoch.
pub(crate) mod unix_millis {
    use std::time::SystemTime;

    use serde::{Deserialize, Deserializer, Serializer};

    use super::{from_millis, to_millis};

    pub(crate) fn serialize<S: Serializer>(
        time: &SystemTime,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(to_millis(*time))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<SystemTime, D::Error> {
        i64::deserialize(deserializer).map(from_millis)
    }

    /// The same for a time that may be missing.
    pub(crate) mod optional {
        use std::time::SystemTime;

        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        use super::{from_millis, to_millis};

        #[allow(
            clippy::ref_option,
            clippy::trivially_copy_pass_by_ref,
            reason = "serde calls it so"
        )]
        pub(crate) fn serialize<S: Serializer>(
            time: &Option<SystemTime>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            time.map(to_millis).serialize(serializer)
        }

        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<SystemTime>, D::Error> {
            Option::<i64>::deserialize(deserializer).map(|millis| millis.map(from_millis))
        }
    }
}

/// Stores a [`Duration`] as a whole number of milliseconds.
pub(crate) mod millis {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(
        duration: &Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Duration, D::Error> {
        u64::deserialize(deserializer).map(Duration::from_millis)
    }
}
