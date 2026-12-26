//! Whether the pull request of a task can be merged now, and if not, why.
//!
//! [`readiness`] is the only place that decides it. The card, the details, and
//! `nook status` all say it in the words of [`Open`].
//!
//! GitHub can name another commit than the one that Nook pushed last. Either it has not
//! noticed that push yet, or somebody else pushed. The two are told apart when the answer
//! arrives, with the help of [`was_there_before_the_last_push`]. A status that is recorded
//! with another commit is therefore always about commits that Nook did not push.

use std::fmt;

use super::status::{
    Mergeability, Problem, PullRequestCheckOutcome, PullRequestState, PullRequestStatus, Rules,
    problems,
};
use crate::event::{Event, PullRequest, RecordedEvent};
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
    Open(Open),
    /// It was merged, and the task with it.
    Merged,
}

/// An open pull request that needs nothing of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// Whether its branch on GitHub has commits that Nook did not push, so no gate checked
    /// them. GitHub may merge it, but Nook does not.
    pub has_other_commits: bool,
    /// How its checks go.
    pub checks: Checks,
    /// What else stops a merge, in words.
    pub stops: Vec<String>,
}

/// How the checks of an open pull request go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    /// One of them runs.
    Run,
    /// GitHub has not decided yet about the last commit.
    Undecided,
    /// Every one passed or was skipped.
    Passed,
    /// The commit has none.
    None,
}

impl Open {
    /// Whether Nook can let GitHub merge it now.
    #[must_use]
    pub fn can_be_merged(&self) -> bool {
        !self.has_other_commits
            && self.stops.is_empty()
            && matches!(self.checks, Checks::Passed | Checks::None)
    }

    /// Whether GitHub has yet to decide something about it.
    #[must_use]
    pub fn waits(&self) -> bool {
        matches!(self.checks, Checks::Run | Checks::Undecided)
    }
}

/// What a card says about the pull request after its number.
impl fmt::Display for Open {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let checks = match self.checks {
            Checks::Run => Some("▸ checks run"),
            Checks::Undecided => Some("▸ waits for GitHub"),
            _ if self.can_be_merged() => Some("✓ ready to merge"),
            Checks::Passed => Some("✓ checks passed"),
            // It has no checks that could have passed.
            Checks::None => None,
        };
        // The checks are those of the other commits, and a narrow card cuts the end.
        let other = self.has_other_commits.then_some("has other commits");
        let stops = self.stops.iter().map(String::as_str);
        let words: Vec<&str> = other.into_iter().chain(checks).chain(stops).collect();
        f.write_str(&words.join(", "))
    }
}

/// How far `pull_request` is, from what GitHub said last. `commit` is that of the task.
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
            has_other_commits: false,
            checks: Checks::Undecided,
            stops: Vec::new(),
        });
    };
    let runs = status.checks.iter().any(|check| {
        matches!(
            check.outcome,
            PullRequestCheckOutcome::Running | PullRequestCheckOutcome::AskedAgain
        )
    });
    let is_decided = status.checks_registered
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
    let rule = match status.rules {
        Rules::NeedsApproval => Some("needs an approval".to_owned()),
        Rules::Behind => Some(format!("behind {}", status.base)),
        // A check that is required and runs blocks it too, and is shown as running.
        Rules::Blocked if checks != Checks::Run => Some("blocked by a rule".to_owned()),
        Rules::Unknown | Rules::Met | Rules::Blocked => None,
    };
    let draft = status.is_draft.then(|| "draft".to_owned());
    Readiness::Open(Open {
        has_other_commits: has_other_commits(pull_request, status),
        checks,
        stops: draft.into_iter().chain(rule).collect(),
    })
}

/// Whether `pull_request` is open and its branch has commits that Nook did not push.
fn has_other_commits(pull_request: &PullRequest, status: &PullRequestStatus) -> bool {
    status.state == PullRequestState::Open && status.commit != pull_request.commit
}

/// What the user has to know about the commits of `pull_request` that Nook did not push, if
/// it has some, and what they can do unless something is wrong with it.
pub(crate) fn about_other_commits(
    readiness: &Readiness<'_>,
    pull_request: Option<&PullRequest>,
    status: Option<&PullRequestStatus>,
) -> Option<&'static str> {
    if !has_other_commits(pull_request?, status?) {
        return None;
    }
    match readiness {
        Readiness::Open(_) => Some("no gate checked them, so merge it on GitHub"),
        Readiness::NeedsYou(_) => Some("no gate checked them"),
        Readiness::NotPushed | Readiness::Merged => None,
    }
}

/// Whether `commit` was on the branch on GitHub before the last push of Nook, as far as the
/// `events` of the task say: Nook pushed it, or GitHub named it last before that push.
pub(crate) fn was_there_before_the_last_push(events: &[RecordedEvent], commit: &str) -> bool {
    let mut named = None;
    let mut named_before_push = None;
    for recorded in events {
        match &recorded.event {
            Event::PullRequestRecorded(pushed) if pushed.commit == commit => return true,
            Event::PullRequestRecorded(_) => named_before_push = named,
            Event::PullRequestObserved(status) => named = Some(status.commit.as_str()),
            _ => {}
        }
    }
    named_before_push == Some(commit)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::pull_request::event::samples::sample_pull_request;
    use crate::pull_request::{
        Conflict, JobEnd, JobEnded, PullRequestCheck, Review, ReviewVerdict,
    };
    use crate::store::fixture::recorded;

    fn pull_request() -> PullRequest {
        PullRequest {
            commit: "c0de".to_owned(),
            ..sample_pull_request()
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
            job_end: None,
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

    fn open(status: &PullRequestStatus) -> Open {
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
        // What GitHub says about an earlier commit does not count, not even its rules.
        let older = PullRequestStatus {
            commit: "01d".to_owned(),
            rules: Rules::Behind,
            ..decided()
        };
        let older = with_check(older, PullRequestCheckOutcome::Passed);
        let older = older.before_checks("c0de".to_owned());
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
        let settled = |now| {
            let mut status = decided().before_checks("c0de".to_owned());
            status.settle_checks(pushed, now);
            status.checks_registered
        };
        assert!(!settled(pushed));
        assert!(!settled(pushed + Duration::from_secs(119)));
        assert!(settled(pushed + Duration::from_secs(120)));
        // A clock that went back.
        assert!(!settled(pushed - Duration::from_secs(600)));
    }

    /// `status`, but about a commit that Nook did not push.
    fn elsewhere(status: PullRequestStatus) -> PullRequestStatus {
        PullRequestStatus {
            commit: "f00d".to_owned(),
            ..status
        }
    }

    #[test]
    fn commits_from_elsewhere_are_named_first_and_stop_the_merge() {
        use PullRequestCheckOutcome::{Passed, Running};
        let rules = |rules| PullRequestStatus { rules, ..decided() };
        let draft = PullRequestStatus {
            is_draft: true,
            ..rules(Rules::NeedsApproval)
        };
        let unregistered = PullRequestStatus {
            checks_registered: false,
            ..decided()
        };
        let cases = [
            (
                with_check(decided(), Passed),
                "has other commits, ✓ checks passed",
                false,
            ),
            (decided(), "has other commits", false),
            (
                with_check(decided(), Running),
                "has other commits, ▸ checks run",
                true,
            ),
            (unregistered, "has other commits, ▸ waits for GitHub", true),
            (
                with_check(rules(Rules::Behind), Passed),
                "has other commits, ✓ checks passed, behind main",
                false,
            ),
            (draft, "has other commits, draft, needs an approval", false),
        ];
        for (status, words, waits) in cases {
            let status = elsewhere(status);
            assert_eq!(said(&status), words);
            let open = open(&status);
            assert!(open.has_other_commits, "{words}");
            assert!(!open.can_be_merged(), "{words}");
            assert_eq!(open.waits(), waits, "{words}");
        }
        // Another stop is no such commit.
        assert!(!open(&rules(Rules::Behind)).has_other_commits);
        assert!(!open(&decided()).has_other_commits);
    }

    #[test]
    fn a_check_that_was_cut_off_comes_before_one_that_failed() {
        let words = |status: &PullRequestStatus| -> Vec<String> {
            match of(status) {
                Readiness::NeedsYou(problems) => problems.iter().map(ToString::to_string).collect(),
                other => panic!("{other:?}"),
            }
        };
        let once = with_check(decided(), PullRequestCheckOutcome::CutOff);
        assert_eq!(words(&once), ["CI cut off, no result: test"]);

        let mut both = with_check(once, PullRequestCheckOutcome::Failed);
        both.checks[1].name = "lint".to_owned();
        assert_eq!(
            words(&both),
            ["CI cut off, no result: test", "CI failed: lint"]
        );

        // The one that was cut off most often is the first of all.
        let mut three = with_check(both, PullRequestCheckOutcome::CutOff);
        three.checks[2].name = "mutants".to_owned();
        three.checks[2].job_end = Some(JobEnd {
            run: 1,
            how: JobEnded::CutOff,
            step: None,
            seconds: None,
            cut_off_before: vec![None],
        });
        assert_eq!(
            words(&three),
            [
                "CI cut off 2 times, maybe by the code: mutants",
                "CI cut off, no result: test",
                "CI failed: lint"
            ]
        );
    }

    #[test]
    fn a_check_that_was_asked_for_again_counts_as_running() {
        let asked = with_check(decided(), PullRequestCheckOutcome::AskedAgain);
        let Readiness::Open(open) = of(&asked) else {
            panic!("{:?}", of(&asked))
        };
        assert_eq!(open.to_string(), "▸ checks run");
    }

    #[test]
    fn something_wrong_with_commits_from_elsewhere_needs_the_user() {
        let failed = with_check(decided(), PullRequestCheckOutcome::Failed);
        let failed = elsewhere(failed);
        let Readiness::NeedsYou(problems) = of(&failed) else {
            panic!("{:?}", of(&failed))
        };
        let words: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(words, ["CI failed: test"]);
    }

    #[test]
    fn the_user_learns_what_to_do_about_commits_from_elsewhere() {
        let pull_request = pull_request();
        let about = |state, status: Option<&PullRequestStatus>| {
            let readiness = readiness(state, Some("c0de"), Some(&pull_request), status);
            about_other_commits(&readiness, Some(&pull_request), status)
        };
        let other = elsewhere(decided());
        assert_eq!(
            about(TaskState::Passed, Some(&other)),
            Some("no gate checked them, so merge it on GitHub")
        );
        // It cannot be merged there either.
        let failed = with_check(other.clone(), PullRequestCheckOutcome::Failed);
        assert_eq!(
            about(TaskState::Passed, Some(&failed)),
            Some("no gate checked them")
        );
        assert_eq!(about(TaskState::Passed, Some(&decided())), None);
        assert_eq!(about(TaskState::Passed, None), None);
        assert_eq!(about(TaskState::Running, Some(&other)), None);
        assert_eq!(about(TaskState::Merged, Some(&other)), None);
        let closed = PullRequestStatus {
            state: PullRequestState::Closed,
            ..other
        };
        assert_eq!(about(TaskState::Passed, Some(&closed)), None);
    }

    #[test]
    fn github_is_behind_if_it_names_what_was_there_before_the_last_push() {
        let pushed = |commit: &str| {
            Event::PullRequestRecorded(PullRequest {
                commit: commit.to_owned(),
                ..pull_request()
            })
        };
        let named = |commit: &str| {
            Event::PullRequestObserved(Box::new(PullRequestStatus {
                commit: commit.to_owned(),
                ..decided()
            }))
        };
        let history = recorded([
            pushed("1"),
            named("early"),
            named("before"),
            pushed("2"),
            named("after"),
        ]);
        let was_there = |commit| was_there_before_the_last_push(&history, commit);
        assert!(was_there("1"));
        assert!(was_there("2"));
        assert!(was_there("before"));
        assert!(!was_there("early"));
        assert!(!was_there("after"));
        assert!(!was_there("unknown"));
    }
}
