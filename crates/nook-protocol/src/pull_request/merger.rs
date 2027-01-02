//! Who merges the pull request of a task, and why, as every client says it. What may be merged is
//! decided by [`Task::merge_by_nook`].

use std::collections::BTreeSet;
use std::fmt;

use nook_words::say;
use serde::{Deserialize, Serialize};

use super::{ByNook, Never, PullRequestState, PullRequestStatus, Wait, about_other_commits};
use crate::by_hand::CommitBy;
use crate::event::Origin;
use crate::task::{Need, Task, TaskId, TaskState};
use crate::worktree::drop_task::short;

/// There is one only if the settings ask Nook to merge the task, or if it is merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merger {
    pub by: MergedBy,
    pub is_merged: bool,
    /// Why it is the person, or what Nook waits for that is not about the pull request itself.
    pub why: Vec<Why>,
    /// Whether the person can hold the task back, or let Nook merge it.
    pub can: Option<HoldChange>,
}

/// What the daemon says of each task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeReport {
    /// See [`Task::merger`]. Only `Scheduler::tasks` and `Scheduler::task_details` know whether
    /// Nook tried in vain.
    #[serde(default)]
    pub merger: Option<Merger>,
    /// See [`Task::merge_holds`].
    #[serde(default, rename = "merge_holds")]
    pub holds: Vec<MergeHold>,
}

/// What holds a task back until a person releases it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeHold {
    /// That of the event that said it last. So a release names what a person has read, and an equal
    /// reason that came later has another number. One event can give two reasons.
    pub number: u64,
    pub what: HeldFor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldFor {
    ByPerson,
    /// Not all of it is from a person who asked for it and an agent of Nook who wrote it.
    By(Origin),
    /// GitHub refused the merge, or said something else than Nook expects.
    Refused(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergedBy {
    Nook,
    /// On GitHub, or in Nook.
    Person,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldChange {
    Hold,
    /// Nook merges the task then, as soon as nothing else keeps it from that.
    Release,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Why {
    pub kind: WhyKind,
    pub text: String,
    /// It can have words of GitHub, or the name of a file.
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum WhyKind {
    HeldByPerson,
    /// The merge queue has it, and nobody here can keep GitHub from merging it there.
    HeldInQueue,
    /// Nook had sent the merge before, and GitHub has not answered.
    HeldTooLate,
    /// The same two if something else than the person holds it back.
    QueueMayMerge,
    GithubMayMerge,
    UnknownOrigin,
    StartedByIssue,
    ByLead,
    CommitByHand,
    CommitUnknown,
    FilesByHand,
    /// A gate was interrupted, and nobody can tell whether it left them or somebody else.
    FilesOfGate,
    /// The same of gates that could not go on for another reason.
    FilesInGates,
    FilesUnseen,
    FilesUnwatched,
    NeededPerson,
    Refused,
    TakenOutOfQueue,
    HadConflict,
    SettingsNotThere,
    ChangesCi,
    SkipsCi,
    MessagesUnread,
    NotPassed,
    NothingRan,
    /// From here to the next note, Nook has nothing that it could merge.
    PullRequestClosed,
    OtherCommits,
    DidNotPass,
    /// Nook could merge it, but leaves it to a person.
    OtherBase,
    OpenComment,
    Unread,
    OtherChanges,
    /// From here on, it is what Nook waits for.
    EarlierTask,
    ChangesRequested,
    ProjectStopped,
    TriesAgain,
}

/// What the details and `nook status` say beside the word for it.
impl fmt::Display for Merger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self.by {
            MergedBy::Nook if self.is_merged => say!("nook merged it").to_owned(),
            MergedBy::Person if self.is_merged => say!("a person merged it").to_owned(),
            _ if self.why.is_empty() => say!("nook merges it by itself").to_owned(),
            _ if self.is_held_too_late() => all_of(&self.why),
            MergedBy::Nook => say!(
                "nook merges it by itself, but {why}",
                why = all_of(&self.why)
            ),
            MergedBy::Person if self.is_out_of_reach() => {
                say!(
                    "nook does not merge it, because {why}",
                    why = all_of(&self.why)
                )
            }
            MergedBy::Person => say!("you merge it, because {why}", why = all_of(&self.why)),
        };
        f.write_str(&text)
    }
}

impl Merger {
    /// It is held back, and can be merged all the same.
    #[must_use]
    pub fn is_held_too_late(&self) -> bool {
        self.why.iter().any(|why| why.kind.is_too_late())
    }

    /// A person could not merge it either.
    fn is_out_of_reach(&self) -> bool {
        let kinds = [WhyKind::PullRequestClosed, WhyKind::DidNotPass];
        self.why.iter().any(|why| kinds.contains(&why.kind))
    }
}

impl Merger {
    /// To release the task would not help.
    fn only_person(why: Why) -> Self {
        Self {
            by: MergedBy::Person,
            is_merged: false,
            why: vec![why],
            can: None,
        }
    }
}

impl MergeReport {
    #[must_use]
    pub fn of(task: &Task) -> Self {
        Self {
            merger: task.merger(),
            holds: task.merge_holds(),
        }
    }
}

pub(crate) fn all_of(reasons: &[Why]) -> String {
    let all: Vec<_> = reasons.iter().map(Why::to_string).collect();
    all.join("; ")
}

impl MergeHold {
    #[must_use]
    pub fn why(&self) -> Why {
        match &self.what {
            HeldFor::ByPerson => Why::new(WhyKind::HeldByPerson, None),
            HeldFor::By(origin) => Why::from(origin),
            HeldFor::Refused(why) => Why::new(WhyKind::Refused, Some(why.clone())),
        }
    }
}

/// For a release of all `holds`.
#[must_use]
pub fn numbers_of(holds: &[MergeHold]) -> Vec<u64> {
    let numbers: BTreeSet<u64> = holds.iter().map(|hold| hold.number).collect();
    numbers.into_iter().collect()
}

/// The command for a release of what has these numbers. Without any, it says what holds the task
/// and asks.
#[must_use]
pub fn command_to_release(task: TaskId, numbers: &[u64]) -> String {
    let numbers: Vec<_> = numbers.iter().map(u64::to_string).collect();
    let command = format!(
        "nook task hold-merge {task} --release {}",
        numbers.join(",")
    );
    command.trim_end().to_owned()
}

impl WhyKind {
    fn is_too_late(self) -> bool {
        matches!(
            self,
            Self::HeldInQueue | Self::HeldTooLate | Self::QueueMayMerge | Self::GithubMayMerge
        )
    }

    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::HeldByPerson => say!("you hold it back"),
            Self::HeldInQueue => {
                say!("you hold it back, but the merge queue may still merge it")
            }
            Self::HeldTooLate => say!("you hold it back, but GitHub may still merge it"),
            Self::QueueMayMerge => {
                say!("it is held back, but the merge queue may still merge it")
            }
            Self::GithubMayMerge => say!("it is held back, but GitHub may still merge it"),
            Self::UnknownOrigin => say!("an earlier nook did not record who started it"),
            Self::StartedByIssue => say!("its text is from an issue"),
            Self::ByLead => say!("a lead started it or wrote something for it"),
            Self::CommitByHand => say!("you made a commit"),
            Self::CommitUnknown => say!("nook cannot tell who made a commit"),
            Self::FilesByHand => say!("nook cannot tell who changed its files"),
            Self::FilesOfGate => say!("files changed after a gate was interrupted"),
            Self::FilesInGates => say!("files changed while its gates ran"),
            Self::FilesUnseen => say!("nook could not look whether somebody changed its files"),
            Self::FilesUnwatched => {
                say!("an agent ran before nook looked whether somebody changed its files")
            }
            Self::NeededPerson => say!("it needed you before"),
            Self::Refused => say!("nook could not merge it"),
            Self::TakenOutOfQueue => say!("somebody took it out of the merge queue"),
            Self::HadConflict => say!("it had a conflict"),
            Self::SettingsNotThere => {
                say!("its settings are not in the default branch on GitHub")
            }
            Self::ChangesCi => say!("it changes what GitHub checks"),
            Self::SkipsCi => say!("its title or a commit tells GitHub to run no checks"),
            Self::MessagesUnread => say!("nook could not read the messages of its commits"),
            Self::NotPassed => say!("not all that GitHub ran ended well"),
            Self::NothingRan => say!("no check ran on GitHub"),
            Self::PullRequestClosed => say!("its pull request is closed"),
            Self::OtherCommits => say!("it has commits that nook did not push"),
            Self::DidNotPass => say!("the task did not pass"),
            Self::OtherBase => say!("it goes into another branch now"),
            Self::OpenComment => say!("a comment on a line is not resolved"),
            Self::Unread => say!("GitHub has more about it than nook reads"),
            Self::OtherChanges => say!("GitHub compares it with another commit than the gates did"),
            Self::EarlierTask => say!("nook merges it after another task"),
            Self::ChangesRequested => say!("nook waits until a reviewer agrees"),
            Self::ProjectStopped => say!("the project is stopped"),
            Self::TriesAgain => say!("nook could not merge it yet and tries again"),
        }
    }
}

impl Why {
    fn new(kind: WhyKind, detail: Option<String>) -> Self {
        Self {
            kind,
            text: kind.text().to_owned(),
            detail,
        }
    }
}

/// In the language of who reads it, and not in that of the daemon. The detail is not cleaned for a
/// terminal.
impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.text())?;
        match &self.detail {
            Some(detail) => write!(f, " ({detail})"),
            None => Ok(()),
        }
    }
}

impl From<&Origin> for Why {
    fn from(origin: &Origin) -> Self {
        let (kind, detail) = match origin {
            Origin::Unknown => (WhyKind::UnknownOrigin, None),
            Origin::Issue => (WhyKind::StartedByIssue, None),
            Origin::Lead => (WhyKind::ByLead, None),
            Origin::Commit { hash, by } => {
                let kind = match by {
                    CommitBy::Person => WhyKind::CommitByHand,
                    CommitBy::Agent | CommitBy::Unknown => WhyKind::CommitUnknown,
                };
                (kind, Some(short(hash).to_owned()))
            }
            Origin::Files { names, more } => (WhyKind::FilesByHand, Some(some_of(names, *more))),
            Origin::InGates {
                names,
                more,
                is_interrupted,
            } => {
                let kind = if *is_interrupted {
                    WhyKind::FilesOfGate
                } else {
                    WhyKind::FilesInGates
                };
                (kind, Some(some_of(names, *more)))
            }
            Origin::Unseen { why } => (WhyKind::FilesUnseen, Some(why.clone())),
            Origin::Unwatched => (WhyKind::FilesUnwatched, None),
        };
        Self::new(kind, detail)
    }
}

fn some_of(names: &[String], more: usize) -> String {
    let names = names.join(", ");
    match more {
        0 => names,
        _ => say!("{names} and {more} more", names, more),
    }
}

impl Never<'_> {
    fn why(self) -> Why {
        let (kind, detail) = match self {
            Self::NeededPerson => (WhyKind::NeededPerson, None),
            Self::Refused(why) => (WhyKind::Refused, Some(why.to_owned())),
            Self::TakenOutOfQueue => (WhyKind::TakenOutOfQueue, None),
            Self::HadConflict => (WhyKind::HadConflict, None),
            Self::SettingsNotThere => (WhyKind::SettingsNotThere, None),
            Self::ChangesCi(file) => (WhyKind::ChangesCi, Some(file.to_owned())),
            Self::SkipsCi => (WhyKind::SkipsCi, None),
            Self::MessagesUnread => (WhyKind::MessagesUnread, None),
            Self::NotPassed(what) => {
                let said = [&what.workflow, &what.ended].map(|it| it.as_deref());
                let said: Vec<_> = said.into_iter().flatten().collect();
                let said = (!said.is_empty()).then(|| said.join(": "));
                (WhyKind::NotPassed, said)
            }
            Self::NothingRan => (WhyKind::NothingRan, None),
        };
        Why::new(kind, detail)
    }
}

impl Wait<'_> {
    /// `None` if the pull request or the task says it already.
    fn why(self) -> Option<(MergedBy, Why)> {
        use MergedBy::{Nook, Person};
        let (by, kind, detail) = match self {
            Self::Verdict
            | Self::Person
            | Self::Readiness
            | Self::NoAnswer
            | Self::Checks
            | Self::BaseMoved
            | Self::BaseUnknown => return None,
            Self::OtherBase(base) => (Person, WhyKind::OtherBase, Some(base.to_string())),
            Self::Comment(by) => (Person, WhyKind::OpenComment, Some(by.to_owned())),
            Self::Unread => (Person, WhyKind::Unread, None),
            Self::OtherChanges => (Person, WhyKind::OtherChanges, None),
            Self::EarlierTask(id) => (Nook, WhyKind::EarlierTask, Some(task(id))),
            Self::ChangesRequested(by) => (Nook, WhyKind::ChangesRequested, Some(by.to_owned())),
            Self::NotDone(why) => (Nook, WhyKind::TriesAgain, Some(why.to_owned())),
        };
        Some((by, Why::new(kind, detail)))
    }
}

fn task(id: TaskId) -> String {
    say!("task {id}", id)
}

impl Task {
    /// `None` if Nook merges nothing by itself here, because one of the two files does not ask for
    /// it or the task is closed without a merge.
    #[must_use]
    pub fn merger(&self) -> Option<Merger> {
        let is_on = self.asks_nook_to_merge() && !self.is_merge_turned_off();
        let status = self.pull_request_status.as_ref();
        let is_merged = status.is_some_and(|it| it.state == PullRequestState::Merged);
        if self.state == TaskState::Merged || is_on && is_merged {
            let by = if self.was_merged_by_nook() {
                MergedBy::Nook
            } else {
                MergedBy::Person
            };
            return Some(Merger {
                by,
                is_merged: true,
                why: Vec::new(),
                can: None,
            });
        }
        if !is_on {
            return None;
        }
        if let Some(kind) = self.nothing_to_merge() {
            return Some(Merger::only_person(Why::new(kind, None)));
        }
        let by_nook = match self.merge_by_nook(self.project_is_stopped) {
            ByNook::NotYet(wait @ (Wait::Readiness | Wait::NoAnswer)) => {
                ByNook::NotYet(self.keeps_nook_from_it_later().unwrap_or(wait))
            }
            other => other,
        };
        let holds = self.merge_holds();
        let (by, why) = match &by_nook {
            ByNook::Off => return None,
            ByNook::Never(Never::Refused(_)) | ByNook::Held { .. } if !holds.is_empty() => {
                let why = holds.iter().map(|hold| self.why_held(hold));
                let why = self.too_late_for(&holds).into_iter().chain(why);
                (MergedBy::Person, why.collect())
            }
            ByNook::Never(never) => return Some(Merger::only_person(never.why())),
            ByNook::Held { .. } => {
                let why = Why::new(WhyKind::ProjectStopped, None);
                (MergedBy::Nook, vec![why])
            }
            ByNook::NotYet(wait) => wait
                .why()
                .map_or((MergedBy::Nook, Vec::new()), |(by, why)| (by, vec![why])),
            ByNook::Now => (MergedBy::Nook, Vec::new()),
        };
        let can = if holds.is_empty() {
            HoldChange::Hold
        } else {
            HoldChange::Release
        };
        Some(Merger {
            by,
            is_merged: false,
            why,
            can: Some(can),
        })
    }

    /// There is no open pull request with a commit that the gates passed, unless GitHub can still
    /// merge the one that it has.
    fn nothing_to_merge(&self) -> Option<WhyKind> {
        let status = self.pull_request_status.as_ref();
        if status.is_some_and(|it| it.state == PullRequestState::Closed) {
            return Some(WhyKind::PullRequestClosed);
        }
        if self.is_in_merge_queue() || self.is_held_too_late(self.project_is_stopped) {
            return None;
        }
        let pushed = self.pull_request.as_ref();
        if about_other_commits(&self.readiness_on_github(), pushed, status).is_some() {
            return Some(WhyKind::OtherCommits);
        }
        let has_stopped = matches!(self.state, TaskState::Failed | TaskState::Error);
        (has_stopped && self.next_start().is_none()).then_some(WhyKind::DidNotPass)
    }

    /// What to say beside the state of a task before it is ready: that Nook will not merge it. That
    /// it did not pass is the state itself.
    #[must_use]
    pub fn left_to_person(&self) -> Option<Merger> {
        let merger = self.merger().filter(|_| self.state != TaskState::Passed)?;
        let is_new = merger.why.iter().all(|why| why.kind != WhyKind::DidNotPass);
        (merger.by == MergedBy::Person && !merger.is_merged && is_new).then_some(merger)
    }

    /// Before the person holds it back: whether that comes too late to keep GitHub from the merge.
    #[must_use]
    pub fn if_held_now(&self) -> Why {
        Why::new(self.kind_if_held(self.has_begun_to_merge()), None)
    }

    /// Whether nothing is left to do for the task but the merge, and only a person does that.
    pub(crate) fn need_of_merge(&self) -> Option<Need<'_>> {
        self.pull_request_to_merge().ok()?;
        if self.is_held_too_late(self.project_is_stopped) {
            // Nook finds out first what became of the merge that it sent.
            return None;
        }
        let merger = self.merger()?;
        (merger.by == MergedBy::Person).then_some(Need::Merge(merger.why))
    }

    /// Whether the person has to merge it and nothing else.
    #[must_use]
    pub fn needs_only_merge(&self) -> bool {
        matches!(self.needs_from_person()[..], [Need::Merge(_)])
    }

    fn why_held(&self, hold: &MergeHold) -> Why {
        match hold.what {
            HeldFor::ByPerson => Why::new(
                self.kind_if_held(self.is_held_too_late(self.project_is_stopped)),
                None,
            ),
            _ => hold.why(),
        }
    }

    /// What to say before the `holds`. That of the person says it itself.
    fn too_late_for(&self, holds: &[MergeHold]) -> Option<Why> {
        let kind = if holds.iter().any(|hold| hold.what == HeldFor::ByPerson) {
            return None;
        } else if self.is_in_merge_queue() {
            WhyKind::QueueMayMerge
        } else if self.is_held_too_late(self.project_is_stopped) {
            WhyKind::GithubMayMerge
        } else {
            return None;
        };
        Some(Why::new(kind, None))
    }

    /// The queue merges it whoever put it there.
    fn kind_if_held(&self, is_sent: bool) -> WhyKind {
        if self.is_in_merge_queue() {
            WhyKind::HeldInQueue
        } else if is_sent {
            WhyKind::HeldTooLate
        } else {
            WhyKind::HeldByPerson
        }
    }

    fn is_in_merge_queue(&self) -> bool {
        let status = self.pull_request_status.as_ref();
        status.is_some_and(PullRequestStatus::is_in_merge_queue)
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples;
#[cfg(test)]
mod tests;
