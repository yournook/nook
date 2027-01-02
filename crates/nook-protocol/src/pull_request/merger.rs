//! Who merges the pull request of a task, and why, as every client says it. What may be merged is
//! decided by [`Task::merge_by_nook`].

use std::fmt;

use nook_words::say;
use serde::{Deserialize, Serialize};

use super::{ByNook, Never, PullRequestStatus, Wait};
use crate::event::Origin;
use crate::project::ProjectName;
use crate::protocol::Request;
use crate::task::{Need, Seen, Task, TaskId, TaskState};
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
#[serde(rename_all = "snake_case")]
pub enum MergeHold {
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
}

impl MergeReport {
    #[must_use]
    pub fn of(task: &Task) -> Self {
        Self {
            merger: task.merger(),
            holds: task.merge_holds(),
        }
    }

    /// Lets Nook merge the task again. `self` is what the person was shown, and only that ends, if
    /// the task is still at the run that they have `seen`. So no client makes this request by itself.
    #[must_use]
    pub fn release(&self, project: ProjectName, seen: Seen) -> Request {
        let shown = self.holds.iter().filter_map(|hold| match hold {
            MergeHold::By(origin) => Some(origin.clone()),
            // They are the person's own, or what GitHub said, and end with any release.
            MergeHold::ByPerson | MergeHold::Refused(_) => None,
        });
        Request::HoldMerge {
            project,
            task: seen.task,
            run: seen.run,
            held: false,
            shown: Some(shown.collect()),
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
        match self {
            Self::ByPerson => Why::new(WhyKind::HeldByPerson, None),
            Self::By(origin) => Why::from(origin),
            Self::Refused(why) => Why::new(WhyKind::Refused, Some(why.clone())),
        }
    }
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
            Self::UnknownOrigin => say!("an older nook did not record who asked for it"),
            Self::StartedByIssue => say!("an issue started it, and no person"),
            Self::ByLead => say!("a lead started it or told it something"),
            Self::CommitByHand => say!("somebody made a commit by hand"),
            Self::FilesByHand => say!("somebody edited its files"),
            Self::FilesOfGate => say!("a gate was interrupted and left files"),
            Self::FilesInGates => say!("files changed while its gates ran"),
            Self::FilesUnseen => say!("nook could not see whether somebody edited its files"),
            Self::FilesUnwatched => say!("its agent ran while nook was not to merge"),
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
            Origin::Commit { hash, .. } => (WhyKind::CommitByHand, Some(short(hash).to_owned())),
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
        if self.state == TaskState::Merged {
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
        if !self.asks_nook_to_merge() || self.is_merge_turned_off() {
            return None;
        }
        let by_nook = self.merge_by_nook(self.project_is_stopped);
        let holds = self.merge_holds();
        let (by, why) = match &by_nook {
            ByNook::Off => return None,
            ByNook::Never(Never::Refused(_)) | ByNook::Held { .. } if !holds.is_empty() => {
                let why = holds.iter().map(|hold| self.why_held(hold));
                let why = self.too_late_for(&holds).into_iter().chain(why);
                (MergedBy::Person, why.collect())
            }
            // Releasing it would not help.
            ByNook::Never(never) => {
                return Some(Merger {
                    by: MergedBy::Person,
                    is_merged: false,
                    why: vec![never.why()],
                    can: None,
                });
            }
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

    /// Everything that a release ends, also if Nook would not merge the task then. What the person
    /// did themselves comes first, and then the rest as it came.
    #[must_use]
    pub fn merge_holds(&self) -> Vec<MergeHold> {
        let by_person = self.change_merge_holds(true, None).is_empty();
        let by_person = by_person.then_some(MergeHold::ByPerson);
        let others = self.others_in_it().iter();
        let refused = match self.merge_by_nook(false) {
            ByNook::Never(Never::Refused(why)) => Some(MergeHold::Refused(why.to_owned())),
            _ => None,
        };
        { by_person.into_iter() }
            .chain(others.cloned().map(MergeHold::By))
            .chain(refused)
            .collect()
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
        match hold {
            MergeHold::ByPerson => Why::new(
                self.kind_if_held(self.is_held_too_late(self.project_is_stopped)),
                None,
            ),
            _ => hold.why(),
        }
    }

    /// What to say before the `holds`. That of the person says it itself.
    fn too_late_for(&self, holds: &[MergeHold]) -> Option<Why> {
        let kind = if holds.contains(&MergeHold::ByPerson) {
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
