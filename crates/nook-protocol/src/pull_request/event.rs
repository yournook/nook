//! What GitHub says about the pull request is in `status.rs`.

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::by_hand::CommitBy;

use super::{BaseBranch, MergeMethod};

/// The commit of the task was pushed and is in this open pull request. Recorded after each push,
/// once GitHub has told which pull request it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    /// Its title when it was recorded.
    pub title: String,
    /// The last one that Nook pushed to it.
    pub commit: String,
}

/// Nook could not push a Passed task on its own, or could not open its pull request. It leaves that
/// to the user from then on, unless it `tries_again`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushFailed {
    /// The one that the pull request lacks.
    pub commit: String,
    /// Why, and whether only the pull request is missing.
    pub detail: String,
    /// Whether the update before the push failed, see [`crate::earlier`]. The task then needs the
    /// user.
    pub in_update: bool,
    /// There was only no connection. Nook does it again once GitHub answers.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tries_again: bool,
}

impl PushFailed {
    #[must_use]
    pub fn told(&self) -> String {
        let detail = &self.detail;
        if self.tries_again {
            say!("nook tries again: {detail}", detail)
        } else {
            detail.clone()
        }
    }
}

/// Whether Nook may merge the task by itself has changed. Each of [`HoldBy`] is a hold of its own,
/// and the end of one leaves the others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeHeld {
    /// `false` if that one is over.
    pub held: bool,
    pub by: HoldBy,
    /// What [`HoldBy::Nobody`] is about. Each is a hold of its own too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<Origin>,
    /// The [number](super::FromOthers::number) of the one that is over. An older Nook did not say
    /// it, and then all of them are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<u64>,
}

impl MergeHeld {
    /// Something in the task is from `origin`, and not from a person who asked for it or from its
    /// agent.
    #[must_use]
    pub fn because(origin: Origin) -> Self {
        Self {
            held: true,
            by: HoldBy::Nobody,
            what: Some(origin),
            ends: None,
        }
    }
}

/// Where something in a task came from that is not from a person who asked for it and not from an
/// agent of Nook who wrote it: what it was asked, or what was written in its worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// An older Nook did not record it.
    #[default]
    Unknown,
    /// An issue with a label.
    Issue,
    /// A lead started the task or its agent, or wrote a text for it.
    Lead,
    /// Nook cannot say that a run of the task left the branch at this commit. `by` is a person if
    /// they made it after the run.
    Commit { hash: String, by: CommitBy },
    /// Somebody changed them between two steps of the task.
    Files {
        /// The first ones, relative to the worktree and safe to print in a terminal. An unfinished
        /// merge is one of them.
        names: Vec<String>,
        /// How many others there are.
        more: usize,
    },
    /// Nook could not look whether somebody changed something.
    Unseen { why: String },
    /// An agent ran without the setting, so Nook did not look.
    Unwatched,
}

impl Origin {
    /// For a person who decides whether Nook may merge the task.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Unknown => say!("an earlier nook did not record who started it").to_owned(),
            Self::Issue => say!("its text is from an issue").to_owned(),
            Self::Lead => say!("a lead started it or wrote something for it").to_owned(),
            Self::Commit { hash, by } => {
                let hash = hash.get(..7).unwrap_or(hash);
                match by {
                    CommitBy::Person => say!("you made commit {hash}", hash),
                    CommitBy::Agent | CommitBy::Unknown => {
                        say!("nook cannot tell who made commit {hash}", hash)
                    }
                }
            }
            Self::Files { names, more: 0 } => {
                let names = names.join(", ");
                say!("nook cannot tell who changed {names}", names)
            }
            Self::Files { names, more } => {
                let names = names.join(", ");
                say!(
                    one "nook cannot tell who changed {names} and {count} more file",
                    many "nook cannot tell who changed {names} and {count} more files",
                    count = more,
                    names
                )
            }
            Self::Unseen { why } => {
                say!(
                    "nook could not look whether somebody changed its files: {why}",
                    why
                )
            }
            Self::Unwatched => {
                say!("an agent ran before nook looked whether somebody changed its files")
                    .to_owned()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldBy {
    Person,
    /// What the task is asked came from elsewhere, such as from an issue with a label or from a
    /// lead, and no person started it. Or somebody wrote something in it by hand, which Nook cannot
    /// tell apart. That is over only if a person allows the merge.
    Nobody,
    /// One of the two files does not ask for it anymore, or cannot be read, or the tasks go into
    /// another branch now.
    Settings,
}

/// Nook begins to merge the pull request by itself, or to put it into the merge queue. Recorded
/// before GitHub is asked for that, because its answer can get lost. GitHub does not tell a merge
/// by Nook from one by the person, whose login it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeStarted {
    pub number: u64,
    pub commit: String,
    /// The branch on GitHub that it goes into.
    pub base: BaseBranch,
    /// `None` for the merge queue, whose settings say how.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<MergeMethod>,
}

/// GitHub refused what [`MergeStarted`] says, or Nook found before that a person has to do it, or a
/// person does it now because nobody knew what became of it. Nook does not try it again with this
/// commit, unless a person says with [`MergeHeld`] that it may.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeFailed {
    pub commit: String,
    pub detail: String,
    /// Nobody refused it. The task was held back after Nook had asked for the merge, and GitHub says
    /// now that the pull request is open. So Nook may ask again once nothing holds the task back.
    #[serde(default)]
    pub was_held: bool,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{HoldBy, MergeFailed, MergeHeld, MergeStarted, Origin, PullRequest, PushFailed};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::pull_request::{
        BaseChecks, BaseNow, Comment, Conflict, DefaultBranch, IfNookMerges, MergeMethod,
        MergeQueue, Mergeability, NotPassed, PullRequestCheck, PullRequestCheckOutcome,
        PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
        SettingsThere,
    };
    use std::time::{Duration, UNIX_EPOCH};

    #[must_use]
    pub fn sample_pull_request() -> PullRequest {
        PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix it".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    #[must_use]
    pub fn sample_status() -> PullRequestStatus {
        let check = |name: &str, outcome, job: Option<u64>| PullRequestCheck {
            name: name.to_owned(),
            outcome,
            url: Some("https://github.com/yournook/app/actions/runs/1/job/2".to_owned()),
            job,
            proves_nothing: job.is_none(),
            log: job.map(|job| format!("/n/projects/app/logs/7/pull-request/{job}.log").into()),
        };
        PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0ffee".to_owned(),
            base: "main".into(),
            base_commit: Some("ba5e2".to_owned()),
            mergeability: Mergeability::Conflict(Conflict {
                base_commit: "ba5e2".to_owned(),
                files: Some(vec!["src/lib.rs".to_owned()]),
            }),
            checks: vec![
                check("build", PullRequestCheckOutcome::Passed, None),
                check("test", PullRequestCheckOutcome::Failed, Some(2)),
                check("lint", PullRequestCheckOutcome::Running, None),
            ],
            reviews: vec![
                Review {
                    id: "PRR_1".to_owned(),
                    author: "mika".to_owned(),
                    verdict: ReviewVerdict::ChangesRequested,
                    is_answered: false,
                },
                Review {
                    id: "PRR_2".to_owned(),
                    author: "noor".to_owned(),
                    verdict: ReviewVerdict::Approved,
                    is_answered: true,
                },
            ],
            comments: vec![
                Comment {
                    author: "mika".to_owned(),
                    path: Some("src/lib.rs".to_owned()),
                    line: Some(12),
                    body: "Why 3?".to_owned(),
                    by_member: true,
                },
                Comment {
                    author: "noor".to_owned(),
                    path: None,
                    line: None,
                    body: "Nice.".to_owned(),
                    by_member: false,
                },
            ],
            has_more: false,
            is_draft: true,
            rules: Rules::NeedsApproval,
            checks_registered: true,
            had_time_for_checks: true,
            has_checks_to_come: false,
            has_open_suite: true,
            is_before_base_moved: true,
            base_now: Some(BaseNow {
                checks: BaseChecks::Workflows,
                merge_base: Some("ba5e".to_owned()),
            }),
            if_nook_merges: Some(Box::new(IfNookMerges {
                not_passed: Some(NotPassed {
                    workflow: Some("Tests".to_owned()),
                    ended: Some("cancelled".to_owned()),
                }),
                default_branch: Some(DefaultBranch {
                    name: "main".to_owned(),
                    commit: "ba5e".to_owned(),
                }),
                settings: Some(SettingsThere {
                    commit: "ba5e".to_owned(),
                    are_there: true,
                }),
            })),
            merge_queue: MergeQueue::TakenOut {
                id: "RFMQE_1".to_owned(),
                commit: "01d".to_owned(),
                reason: Some("failed checks".to_owned()),
            },
        }
    }

    #[must_use]
    pub fn sample_unreachable() -> PullRequestUnreachable {
        PullRequestUnreachable {
            last_answer: UNIX_EPOCH + Duration::from_millis(1_700_000_000_456),
            detail: "no answer after 60 seconds".to_owned(),
        }
    }

    #[must_use]
    pub fn sample_push_failed() -> PushFailed {
        PushFailed {
            commit: "c0ffee".to_owned(),
            detail: "the repository has no remote".to_owned(),
            in_update: false,
            tries_again: false,
        }
    }

    #[must_use]
    pub fn sample_merge_started() -> MergeStarted {
        MergeStarted {
            number: 40,
            commit: "c0ffee".to_owned(),
            base: "main".into(),
            method: Some(MergeMethod::Squash),
        }
    }

    #[must_use]
    pub fn sample_merge_failed() -> MergeFailed {
        MergeFailed {
            commit: "c0ffee".to_owned(),
            detail: "pull request #40 was not merged: a rule does not allow it".to_owned(),
            was_held: false,
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        vec![
            sample_recorded(23, Event::PullRequestRecorded(sample_pull_request())),
            sample_recorded(24, Event::PullRequestObserved(Box::new(sample_status()))),
            sample_recorded(25, Event::PullRequestUnreachable(sample_unreachable())),
            sample_recorded(26, Event::PushFailed(sample_push_failed())),
            sample_recorded(
                27,
                Event::MergeHeld(MergeHeld {
                    held: true,
                    by: HoldBy::Settings,
                    what: None,
                    ends: None,
                }),
            ),
            sample_recorded(
                27,
                Event::MergeHeld(MergeHeld::because(Origin::Files {
                    names: vec!["src/lib.rs".to_owned()],
                    more: 2,
                })),
            ),
            sample_recorded(
                28,
                Event::MergeHeld(MergeHeld {
                    held: false,
                    by: HoldBy::Nobody,
                    what: Some(Origin::Lead),
                    ends: Some(3),
                }),
            ),
            sample_recorded(28, Event::MergeStarted(sample_merge_started())),
            sample_recorded(29, Event::MergeFailed(sample_merge_failed())),
        ]
    }
}

#[cfg(test)]
mod tests;
