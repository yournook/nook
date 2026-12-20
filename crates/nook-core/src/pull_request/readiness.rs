//! Whether the pull request of a task can be merged now, and if not, why.
//!
//! [`readiness`] is the only place that decides it. The card, the details, and
//! `nook status` all say it in the words of [`Open`].

use std::fmt;

use super::status::{
    Mergeability, Problem, PullRequestCheckOutcome, PullRequestStatus, Rules, problems,
};
use crate::event::PullRequest;
use crate::task::TaskState;

/// How far the pull request of a task is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness<'a> {
    /// No pull request has the last commit of the task, or the task is not Passed: it works
    /// again, waits for the user, or was closed without a merge.
    NotPushed,
    /// It needs the user, with the most important reason first.
    NeedsYou(Vec<Problem<'a>>),
    /// It is open, and nothing is wrong with it.
    Open(Open<'a>),
    /// It was merged, and the task with it.
    Merged,
}

/// An open pull request that needs nothing of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open<'a> {
    /// How its checks go.
    pub checks: Checks,
    /// What stops a merge, other than the checks.
    pub stops: Vec<Stop<'a>>,
}

/// How the checks of an open pull request go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    /// One of them runs.
    Run,
    /// GitHub has not decided yet about the last commit that Nook pushed.
    Undecided,
    /// Every one passed or was skipped.
    Passed,
    /// The commit has none.
    None,
}

/// What stops GitHub from merging a pull request, though nothing is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop<'a> {
    /// It is a draft.
    Draft,
    /// The repository requires an approval that it does not have.
    NeedsApproval,
    /// The repository requires it to be up to date with this base branch.
    Behind(&'a str),
    /// Another rule of the repository.
    Blocked,
}

impl Open<'_> {
    /// Whether GitHub merges it now.
    #[must_use]
    pub fn can_be_merged(&self) -> bool {
        self.stops.is_empty() && matches!(self.checks, Checks::Passed | Checks::None)
    }

    /// Whether GitHub has yet to decide something about it.
    #[must_use]
    pub fn waits(&self) -> bool {
        matches!(self.checks, Checks::Run | Checks::Undecided)
    }
}

/// What a card says about the pull request after its number.
impl fmt::Display for Open<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let checks = match self.checks {
            Checks::Run => Some("▸ checks run"),
            Checks::Undecided => Some("▸ waits for GitHub"),
            _ if self.stops.is_empty() => Some("✓ ready to merge"),
            Checks::Passed => Some("✓ checks passed"),
            // It has no checks that could have passed.
            Checks::None => None,
        };
        let stops = self.stops.iter().map(ToString::to_string);
        let words: Vec<String> = checks.map(str::to_owned).into_iter().chain(stops).collect();
        f.write_str(&words.join(", "))
    }
}

impl fmt::Display for Stop<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Draft => f.write_str("draft"),
            Self::NeedsApproval => f.write_str("needs an approval"),
            Self::Behind(base) => write!(f, "behind {base}"),
            Self::Blocked => f.write_str("blocked by a rule"),
        }
    }
}

/// How far `pull_request` is, from what GitHub said last. `commit` is that of the task.
/// What GitHub says counts only for the last commit that Nook pushed.
pub(crate) fn readiness<'a>(
    state: TaskState,
    commit: Option<&str>,
    pull_request: Option<&PullRequest>,
    status: Option<&'a PullRequestStatus>,
) -> Readiness<'a> {
    match state {
        TaskState::Merged => return Readiness::Merged,
        TaskState::Passed => {}
        _ => return Readiness::NotPushed,
    }
    let found = problems(state, commit, pull_request, status);
    if !found.is_empty() {
        return Readiness::NeedsYou(found);
    }
    let Some(pull_request) = pull_request else {
        return Readiness::NotPushed;
    };
    if commit.is_some_and(|commit| commit != pull_request.commit) {
        return Readiness::NotPushed;
    }
    // One that is closed or merged needs the user.
    let Some(status) = status else {
        return Readiness::Open(Open {
            checks: Checks::Undecided,
            stops: Vec::new(),
        });
    };
    let is_last = status.commit == pull_request.commit;
    let runs = status
        .checks
        .iter()
        .any(|check| check.outcome == PullRequestCheckOutcome::Running);
    let is_decided = is_last
        && status.checks_registered
        && status.mergeability != Mergeability::Unknown
        && status.rules != Rules::Unknown;
    let checks = if runs {
        Checks::Run
    } else if !is_decided {
        Checks::Undecided
    } else if status.checks.is_empty() {
        Checks::None
    } else {
        Checks::Passed
    };
    let mut stops = Vec::new();
    if status.is_draft {
        stops.push(Stop::Draft);
    }
    match status.rules {
        _ if !is_last => {}
        Rules::NeedsApproval => stops.push(Stop::NeedsApproval),
        Rules::Behind => stops.push(Stop::Behind(&status.base)),
        // A check that is required and runs blocks it too, and is shown as running.
        Rules::Blocked if checks != Checks::Run => stops.push(Stop::Blocked),
        Rules::Unknown | Rules::Met | Rules::Blocked => {}
    }
    Readiness::Open(Open { checks, stops })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::pull_request::{
        Conflict, PullRequestCheck, PullRequestState, Review, ReviewVerdict,
    };

    fn pull_request() -> PullRequest {
        PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix it".to_owned(),
            commit: "c0de".to_owned(),
        }
    }

    /// An open pull request with the last commit, about which GitHub has decided that
    /// nothing stops it, and that has no checks.
    fn decided() -> PullRequestStatus {
        PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0de".to_owned(),
            base: "main".to_owned(),
            base_commit: Some("ba5e".to_owned()),
            mergeability: Mergeability::Clean,
            checks: Vec::new(),
            reviews: Vec::new(),
            comments: Vec::new(),
            has_more: false,
            is_draft: false,
            rules: Rules::Met,
            checks_registered: true,
        }
    }

    fn with_check(
        mut status: PullRequestStatus,
        outcome: PullRequestCheckOutcome,
    ) -> PullRequestStatus {
        status.checks.push(PullRequestCheck {
            name: "test".to_owned(),
            outcome,
            url: None,
            job: None,
            log: None,
        });
        status
    }

    fn of(status: &PullRequestStatus) -> Readiness<'_> {
        let pull_request = pull_request();
        readiness(
            TaskState::Passed,
            Some("c0de"),
            Some(&pull_request),
            Some(status),
        )
    }

    fn open(status: &PullRequestStatus) -> Open<'_> {
        match of(status) {
            Readiness::Open(open) => open,
            other => panic!("not open: {other:?}"),
        }
    }

    /// What a card says after the number of an open pull request.
    fn said(status: &PullRequestStatus) -> String {
        open(status).to_string()
    }

    #[test]
    fn each_open_pull_request_says_whether_it_can_be_merged() {
        use PullRequestCheckOutcome::{Passed, Running};
        let draft = || PullRequestStatus {
            is_draft: true,
            ..decided()
        };
        let rules = |rules| PullRequestStatus { rules, ..decided() };
        let passed = |status| with_check(status, Passed);
        let both = PullRequestStatus {
            is_draft: true,
            ..rules(Rules::NeedsApproval)
        };
        let cases = [
            (with_check(decided(), Running), "▸ checks run", false),
            (passed(decided()), "✓ ready to merge", true),
            (decided(), "✓ ready to merge", true),
            (passed(draft()), "✓ checks passed, draft", false),
            (
                passed(rules(Rules::NeedsApproval)),
                "✓ checks passed, needs an approval",
                false,
            ),
            (
                passed(rules(Rules::Behind)),
                "✓ checks passed, behind main",
                false,
            ),
            (
                passed(rules(Rules::Blocked)),
                "✓ checks passed, blocked by a rule",
                false,
            ),
            // Nothing could have passed.
            (draft(), "draft", false),
            (rules(Rules::NeedsApproval), "needs an approval", false),
            (both, "draft, needs an approval", false),
            (with_check(draft(), Running), "▸ checks run, draft", false),
            // A check that is required and runs blocks it, and is shown as running.
            (
                with_check(rules(Rules::Blocked), Running),
                "▸ checks run",
                false,
            ),
        ];
        for (status, words, can_be_merged) in cases {
            assert_eq!(said(&status), words);
            let open = open(&status);
            assert_eq!(open.can_be_merged(), can_be_merged, "{words}");
            assert_eq!(open.waits(), words.starts_with('▸'), "{words}");
        }
    }

    #[test]
    fn nothing_counts_until_github_has_decided_about_the_last_commit() {
        let waits = "▸ waits for GitHub";
        // Right after a push, GitHub may not have registered the checks yet.
        let pushed = decided().before_checks("c0de".to_owned());
        assert_eq!(said(&pushed), waits);
        assert!(!open(&pushed).can_be_merged());
        let unregistered = PullRequestStatus {
            checks_registered: false,
            ..decided()
        };
        assert_eq!(said(&unregistered), waits);
        let mergeability = PullRequestStatus {
            mergeability: Mergeability::Unknown,
            ..decided()
        };
        assert_eq!(said(&mergeability), waits);
        let rules = PullRequestStatus {
            rules: Rules::Unknown,
            ..decided()
        };
        assert_eq!(said(&rules), waits);
        // What GitHub says about another commit does not count, not even its rules.
        let older = PullRequestStatus {
            commit: "01d".to_owned(),
            rules: Rules::Behind,
            ..decided()
        };
        let older = with_check(older, PullRequestCheckOutcome::Passed);
        assert_eq!(said(&older), waits);
        // A draft is one whatever the commit is.
        let draft = PullRequestStatus {
            is_draft: true,
            ..older
        };
        assert_eq!(said(&draft), "▸ waits for GitHub, draft");
        // GitHub was not asked yet.
        let pull_request = pull_request();
        let asked = readiness(TaskState::Passed, Some("c0de"), Some(&pull_request), None);
        let Readiness::Open(open) = asked else {
            panic!("{asked:?}")
        };
        assert_eq!(open.to_string(), waits);
    }

    #[test]
    fn a_task_without_its_commit_in_an_open_pull_request_has_none_to_merge() {
        let status = decided();
        let pull_request = pull_request();
        let open = Some(&pull_request);
        for (state, commit, pull_request) in [
            (TaskState::Passed, Some("1a7e"), open),
            (TaskState::Passed, Some("c0de"), None),
            (TaskState::Running, Some("c0de"), open),
            (TaskState::NeedsReview, Some("c0de"), open),
            (TaskState::Verifying, None, open),
            (TaskState::Dropped, Some("c0de"), open),
            (TaskState::Cleaned, Some("c0de"), open),
        ] {
            let found = readiness(state, commit, pull_request, Some(&status));
            assert_eq!(found, Readiness::NotPushed, "{state} {commit:?}");
        }
        // A task that changed nothing has no commit of its own.
        let unchanged = readiness(TaskState::Passed, None, open, Some(&status));
        assert!(matches!(unchanged, Readiness::Open(_)), "{unchanged:?}");
        let merged = readiness(TaskState::Merged, Some("c0de"), open, Some(&status));
        assert_eq!(merged, Readiness::Merged);
        // A pull request from an earlier run needs nobody while the task works again.
        let closed = PullRequestStatus {
            state: PullRequestState::Closed,
            ..decided()
        };
        let again = readiness(TaskState::Running, Some("c0de"), open, Some(&closed));
        assert_eq!(again, Readiness::NotPushed);
    }

    #[test]
    fn a_pull_request_that_needs_the_user_says_why_first() {
        let conflict = PullRequestStatus {
            mergeability: Mergeability::Conflict(Conflict {
                base_commit: "ba5e".to_owned(),
                files: None,
            }),
            ..decided()
        };
        let mut status = with_check(conflict, PullRequestCheckOutcome::Failed);
        status.reviews.push(Review {
            id: "1".to_owned(),
            author: "mika".to_owned(),
            verdict: ReviewVerdict::ChangesRequested,
            is_answered: false,
        });
        let Readiness::NeedsYou(problems) = of(&status) else {
            panic!("{:?}", of(&status))
        };
        let words: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(
            words,
            [
                "conflicts with main",
                "changes requested",
                "CI failed: test"
            ]
        );
        let closed = PullRequestStatus {
            state: PullRequestState::Closed,
            ..decided()
        };
        assert_eq!(of(&closed), Readiness::NeedsYou(vec![Problem::Closed]));
    }

    #[test]
    fn what_github_decided_about_a_commit_holds_until_it_decides_again() {
        let known = PullRequestStatus {
            rules: Rules::NeedsApproval,
            ..decided()
        };
        let undecided = PullRequestStatus {
            rules: Rules::Unknown,
            checks_registered: false,
            ..decided()
        };
        let after = undecided.clone().after(&known);
        assert_eq!(
            (after.rules, after.checks_registered),
            (Rules::NeedsApproval, true)
        );
        let again = PullRequestStatus {
            rules: Rules::Met,
            ..undecided.clone()
        };
        assert_eq!(again.after(&known).rules, Rules::Met);
        // Not for another commit.
        let other = PullRequestStatus {
            commit: "f00d".to_owned(),
            ..undecided
        };
        let after = other.after(&known);
        assert_eq!(
            (after.rules, after.checks_registered),
            (Rules::Unknown, false)
        );
    }

    #[test]
    fn github_has_decided_nothing_about_a_commit_it_does_not_know_yet() {
        let known = PullRequestStatus {
            rules: Rules::NeedsApproval,
            ..with_check(decided(), PullRequestCheckOutcome::Failed)
        };
        let behind = known.clone().before_checks("f00d".to_owned());
        assert_eq!(
            behind,
            PullRequestStatus {
                commit: "f00d".to_owned(),
                mergeability: Mergeability::Unknown,
                checks: Vec::new(),
                rules: Rules::Unknown,
                checks_registered: false,
                ..known
            }
        );
    }

    #[test]
    fn a_commit_without_checks_has_none_two_minutes_after_the_push() {
        let pushed = UNIX_EPOCH + Duration::from_secs(1000);
        let settled = |commit: &str, waited: u64| {
            let mut status = decided().before_checks("c0de".to_owned());
            status.settle_checks(commit, pushed, pushed + Duration::from_secs(waited));
            status.checks_registered
        };
        assert!(!settled("c0de", 0));
        assert!(!settled("c0de", 119));
        assert!(settled("c0de", 120));
        // GitHub has not told about the commit that Nook pushed yet.
        assert!(!settled("f00d", 600));
        // A clock that went back.
        let mut status = decided().before_checks("c0de".to_owned());
        status.settle_checks("c0de", pushed, pushed - Duration::from_secs(600));
        assert!(!status.checks_registered);
    }
}
