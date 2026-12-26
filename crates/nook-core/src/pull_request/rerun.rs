//! Running the checks of a pull request on GitHub again that did not succeed.
//!
//! Only a person asks for it. Running until the checks pass would hide a flaky test.
//!
//! That it was asked for is recorded before GitHub is asked. If the daemon is killed in
//! between, or the answer is lost, the task says that it was asked for, and what GitHub shows
//! later says whether the checks run. If GitHub refuses, that is recorded too, and the
//! checks are what they were before.
//!
//! GitHub shows the old result for a moment. Until it shows another one, the checks count as
//! running, but at most for [`STARTED_WITHIN`], or as long as another job of the commit runs,
//! which one of them may need.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use super::end::no_open_pull_request;
use super::status::{
    Problem, PullRequestCheck, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
};
use crate::Error;
use crate::event::{Event, unix_millis};
use crate::github::GitHub;
use crate::store::EventStore;
use crate::task::{Task, TaskId};

/// How long GitHub may take to show that the checks run again. After that, the old result
/// counts again.
pub(crate) const STARTED_WITHIN: Duration = Duration::from_secs(120);

/// The data of [`Event::ChecksRunAgain`]. GitHub is asked to run these checks again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksRunAgain {
    /// The commit that they ran on.
    pub commit: String,
    /// Who asked for it.
    pub by: AskedBy,
    /// The checks that did not succeed. Those that need them run again too.
    pub checks: Vec<CheckAgain>,
}

/// Who asked to run checks again. Nook never does it by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskedBy {
    /// The user, on the command line or in the terminal UI.
    User,
}

/// A check that is to run again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckAgain {
    /// Its name.
    pub name: String,
    /// The job that did not succeed.
    pub job: u64,
    /// The run on GitHub Actions that the job belongs to.
    pub run: u64,
    /// Whether it was cut off. Otherwise it failed.
    pub was_cut_off: bool,
}

/// The data of [`Event::ChecksNotRunAgain`]. GitHub refused to run some checks again, right
/// after [`Event::ChecksRunAgain`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksNotRunAgain {
    /// The runs that GitHub refused.
    pub runs: Vec<u64>,
    /// Why, in the words of GitHub.
    pub why: String,
}

/// What is known about one time that checks were to run again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiRerun {
    /// What was asked for.
    #[serde(flatten)]
    pub asked: ChecksRunAgain,
    /// When, in milliseconds since the epoch.
    #[serde(rename = "asked_at_ms", with = "unix_millis")]
    pub asked_at: SystemTime,
    /// What GitHub refused of it.
    pub refused: Option<ChecksNotRunAgain>,
}

/// What came of asking GitHub to run checks again. The answer to
/// [`Request::RerunCi`](crate::protocol::Request::RerunCi).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RerunAnswer {
    /// The checks that run again.
    pub checks: Vec<String>,
    /// The others that did not succeed, which only their own app can run again.
    pub elsewhere: Vec<String>,
    /// Those of GitHub Actions of which GitHub does not say how they ended. They run again only
    /// if they belong to the same run as one of `checks`.
    pub unknown: Vec<String>,
    /// What GitHub refused, if it did not refuse all of it.
    pub refused: Option<String>,
}

impl PullRequestCheck {
    /// Whether it ended without success.
    fn has_not_succeeded(&self) -> bool {
        matches!(
            self.outcome,
            PullRequestCheckOutcome::Failed | PullRequestCheckOutcome::CutOff
        )
    }
}

impl PullRequestStatus {
    /// Counts the checks that `asked` names as asked for again.
    pub(crate) fn ask_again(&mut self, asked: &ChecksRunAgain) {
        if self.commit != asked.commit {
            return;
        }
        for check in &mut self.checks {
            if asked
                .checks
                .iter()
                .any(|again| Some(again.job) == check.job)
            {
                check.outcome = PullRequestCheckOutcome::AskedAgain;
            }
        }
    }

    /// Gives the checks of the refused `runs` the result back that they had.
    pub(crate) fn not_again(&mut self, runs: &[u64]) {
        for check in &mut self.checks {
            if check.outcome == PullRequestCheckOutcome::AskedAgain
                && let Some(end) = &check.job_end
                && runs.contains(&end.run)
            {
                check.outcome = end.outcome();
            }
        }
    }

    /// Keeps each check of `before` that was asked for again as long as GitHub shows its old
    /// job, or nothing in its place. `self` is a newer answer about the same commit.
    pub(crate) fn keep_asked(&mut self, before: &Self) {
        if self.commit != before.commit {
            return;
        }
        let count = |status: &Self, name: &str| {
            let checks = status.checks.iter();
            checks.filter(|check| check.name == name).count()
        };
        let asked =
            |check: &&PullRequestCheck| check.outcome == PullRequestCheckOutcome::AskedAgain;
        for known in before.checks.iter().filter(asked) {
            if let Some(old) = self.checks.iter_mut().find(|check| check.job == known.job) {
                *old = known.clone();
            } else if count(self, &known.name) < count(before, &known.name) {
                self.checks.push(known.clone());
            }
        }
    }

    /// Whether GitHub does not show yet that a check runs that was asked for again.
    pub(crate) fn waits_for_a_rerun(&self) -> bool {
        let mut checks = self.checks.iter();
        checks.any(|check| check.outcome == PullRequestCheckOutcome::AskedAgain)
    }

    /// Whether a job of GitHub Actions runs. A check that needs another one starts only after
    /// it, however long that takes.
    pub(crate) fn has_a_job_running(&self) -> bool {
        use PullRequestCheckOutcome::{Running, RunningAgain};
        let mut checks = self.checks.iter();
        checks.any(|check| check.job.is_some() && matches!(check.outcome, Running | RunningAgain))
    }
}

/// The names of `some` checks after a space, or nothing if they are `all` that there are.
fn unless_all(some: &[&CheckAgain], all: usize) -> String {
    if some.len() == all {
        return String::new();
    }
    let names: Vec<&str> = some.iter().map(|check| check.name.as_str()).collect();
    format!(" {}", names.join(", "))
}

impl CiRerun {
    /// Whether GitHub still shows the old result of `again` in `status`, although it had long
    /// enough.
    fn did_not_start(&self, again: &CheckAgain, status: &PullRequestStatus) -> bool {
        let mut checks = status.checks.iter();
        status.commit == self.asked.commit
            && checks.any(|check| check.job == Some(again.job) && check.has_not_succeeded())
    }

    /// Who had which checks run again on which commit, how they had ended, and what became of
    /// it if they did not start. `status` is what GitHub says now.
    #[must_use]
    pub fn describe(&self, status: Option<&PullRequestStatus>) -> String {
        let ended = self.asked.checks.iter().map(|check| {
            let how = if check.was_cut_off {
                "was cut off"
            } else {
                "failed"
            };
            format!("{} {how}", check.name)
        });
        let ended: Vec<String> = ended.collect();
        let by = match self.asked.by {
            AskedBy::User => "you",
        };
        let commit = self.asked.commit.get(..7).unwrap_or(&self.asked.commit);
        let mut text = format!("by {by} on {commit}: {}", ended.join(", "));
        let all = self.asked.checks.len();
        let is_refused = |check: &&CheckAgain| {
            let refused = self.refused.as_ref();
            refused.is_some_and(|refused| refused.runs.contains(&check.run))
        };
        let (refused, accepted): (Vec<_>, Vec<_>) = self.asked.checks.iter().partition(is_refused);
        if let Some(ChecksNotRunAgain { why, .. }) = &self.refused {
            let _ = write!(text, "; GitHub refused{}: {why}", unless_all(&refused, all));
        }
        let late: Vec<_> = { accepted.into_iter() }
            .filter(|again| status.is_some_and(|status| self.did_not_start(again, status)))
            .collect();
        match late.len() {
            0 => {}
            some if some == all => text += "; GitHub did not start them",
            _ => {
                let _ = write!(text, "; GitHub did not start{}", unless_all(&late, all));
            }
        }
        text
    }
}

impl Task {
    /// Takes in that checks of its pull request are to run again.
    pub(crate) fn ask_checks_again(&mut self, asked: &ChecksRunAgain) {
        if let Some(status) = &mut self.pull_request_status {
            status.ask_again(asked);
        }
    }

    /// Takes in what GitHub refused of that.
    pub(crate) fn refuse_checks_again(&mut self, refused: &ChecksNotRunAgain) {
        if let Some(status) = &mut self.pull_request_status {
            status.not_again(&refused.runs);
        }
    }

    /// The checks of its pull request that GitHub can run again: those of GitHub Actions that
    /// did not succeed on the commit of the task.
    ///
    /// # Errors
    ///
    /// Fails if there is none, and says why.
    pub fn checks_to_run_again(&self) -> Result<Vec<&PullRequestCheck>, Error> {
        let id = self.id;
        let (Some(open), Some(status)) = (&self.pull_request, &self.pull_request_status) else {
            return Err(no_open_pull_request(id));
        };
        if !self.state.is_finished() || self.state.is_closed() {
            return Err(Error::other(format!(
                "task {id} is {}, so its checks on GitHub cannot run again now",
                self.state
            )));
        }
        if status.state != PullRequestState::Open {
            return Err(no_open_pull_request(id));
        }
        let number = open.number;
        let has_other = self.commit.as_ref().is_some_and(|it| *it != open.commit);
        if has_other || status.commit != open.commit {
            return Err(Error::other(format!(
                "pull request #{number} has another commit than task {id}, so its checks do not \
                 run again"
            )));
        }
        let (on_actions, elsewhere): (Vec<_>, Vec<_>) = { status.checks.iter() }
            .filter(|check| check.has_not_succeeded())
            .partition(|check| check.job.is_some());
        if !on_actions.is_empty() {
            return Ok(on_actions);
        }
        Err(Error::other(if status.waits_for_a_rerun() {
            format!("the checks of pull request #{number} were asked to run again already")
        } else if elsewhere.is_empty() {
            format!("no check of pull request #{number} has failed or was cut off")
        } else {
            let names: Vec<&str> = elsewhere.iter().map(|check| check.name.as_str()).collect();
            format!(
                "Nook can only run checks of GitHub Actions again, and these are of another app: {}",
                names.join(", ")
            )
        }))
    }

    /// The names of the checks that did not succeed and that only their own app can run again.
    pub(crate) fn checks_elsewhere(&self) -> Vec<String> {
        let checks = { self.pull_request_status.iter() }.flat_map(|status| &status.checks);
        checks
            .filter(|check| check.has_not_succeeded() && check.job.is_none())
            .map(|check| check.name.clone())
            .collect()
    }

    /// Whether running the checks again is offered before a fix: at least one of them was cut
    /// off, and none was cut off more than once on this commit.
    #[must_use]
    pub fn runs_ci_again_first(&self) -> bool {
        let Ok(checks) = self.checks_to_run_again() else {
            return false;
        };
        let was_cut_off = checks.iter().any(|check| check.times_cut_off() > 0);
        let mut problems = self.pull_request_problems().into_iter();
        was_cut_off
            && !problems.any(|it| matches!(it, Problem::ChecksCutOff(_, times) if times > 1))
    }
}

/// The runs of `checks`, each once.
pub(crate) fn runs_of(checks: &[CheckAgain]) -> BTreeSet<u64> {
    checks.iter().map(|check| check.run).collect()
}

/// A run as GitHub shows it.
#[derive(Debug, Deserialize)]
struct Run {
    status: String,
}

impl GitHub<'_> {
    /// Whether the run `id` on GitHub Actions has ended.
    pub(crate) fn has_ended(&self, id: u64) -> Result<bool, Error> {
        let run: Run = self.get(&format!("actions/runs/{id}"))?;
        Ok(run.status == "completed")
    }

    /// Runs the jobs of the run `id` again that did not succeed, and those that need them.
    pub(crate) fn rerun_failed_jobs(&self, id: u64) -> Result<(), Error> {
        self.post(&format!("actions/runs/{id}/rerun-failed-jobs"))
    }
}

/// Whether GitHub did nothing for sure after `error`. An answer that was lost, or a fault of
/// GitHub, leaves that open.
pub(crate) fn is_refusal(error: &Error) -> bool {
    match error {
        Error::GitHub { detail } => detail.contains("(HTTP 4"),
        // There is no `gh`, no login, or no access.
        _ => true,
    }
}

impl EventStore {
    /// Records that checks are to run again, unless something else is known about the pull
    /// request than `task` says. Returns whether it did.
    pub(crate) fn record_checks_run_again(
        &mut self,
        task: &Task,
        asked: ChecksRunAgain,
    ) -> Result<bool, Error> {
        let mut is_recorded = false;
        self.record_if(task.id, vec![Event::ChecksRunAgain(asked)], |now| {
            is_recorded = now.state == task.state
                && now.commit == task.commit
                && now.pull_request == task.pull_request
                && now.pull_request_status == task.pull_request_status;
            is_recorded
        })?;
        Ok(is_recorded)
    }

    /// Records that GitHub refused to run checks again.
    pub(crate) fn record_checks_not_run_again(
        &mut self,
        id: TaskId,
        refused: ChecksNotRunAgain,
    ) -> Result<(), Error> {
        self.record(id, Event::ChecksNotRunAgain(refused))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{AskedBy, CheckAgain, ChecksNotRunAgain, ChecksRunAgain, CiRerun};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::pull_request::event::samples::sample_status;
    use crate::pull_request::{JobEnd, JobEnded, PullRequestCheckOutcome};

    pub(crate) fn sample_asked() -> ChecksRunAgain {
        ChecksRunAgain {
            commit: "c0ffee".to_owned(),
            by: AskedBy::User,
            checks: vec![CheckAgain {
                name: "test".to_owned(),
                job: 2,
                run: 1,
                was_cut_off: true,
            }],
        }
    }

    pub(crate) fn sample_rerun() -> CiRerun {
        CiRerun {
            asked: sample_asked(),
            asked_at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
            refused: None,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        let mut status = sample_status();
        status.checks.truncate(2);
        status.checks[1].outcome = PullRequestCheckOutcome::CutOff;
        status.checks[1].job_end = Some(JobEnd {
            run: 1,
            how: JobEnded::CutOff,
            step: Some("Test".to_owned()),
            seconds: Some(90),
            cut_off_before: vec![Some(60), None],
        });
        let refused = ChecksNotRunAgain {
            runs: vec![1],
            why: "This workflow run is too old (HTTP 403)".to_owned(),
        };
        vec![
            sample_recorded(63, Event::PullRequestObserved(Box::new(status))),
            sample_recorded(64, Event::ChecksRunAgain(sample_asked())),
            sample_recorded(65, Event::ChecksNotRunAgain(refused)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use PullRequestCheckOutcome::{AskedAgain, CutOff, Failed, Passed, Running, RunningAgain};

    use super::samples::{sample_asked, sample_rerun};
    use super::*;
    use crate::pull_request::event::samples::{sample_pull_request, sample_status};
    use crate::pull_request::{JobEnd, JobEnded, Mergeability};
    use crate::store::fixture::{Fixture, created};
    use crate::task::TaskState;
    use crate::task::samples::task;

    /// The check `name` of the job `job` in the run 1, which was cut off `before` this time.
    fn check(
        name: &str,
        job: u64,
        outcome: PullRequestCheckOutcome,
        before: usize,
    ) -> PullRequestCheck {
        let how = if outcome == Failed {
            JobEnded::Failed
        } else {
            JobEnded::CutOff
        };
        PullRequestCheck {
            name: name.to_owned(),
            outcome,
            url: None,
            job: Some(job),
            log: None,
            job_end: Some(JobEnd {
                run: 1,
                how,
                step: None,
                seconds: None,
                cut_off_before: vec![None; before],
            }),
        }
    }

    /// One of another app.
    fn elsewhere(name: &str, outcome: PullRequestCheckOutcome) -> PullRequestCheck {
        PullRequestCheck {
            job: None,
            job_end: None,
            ..check(name, 0, outcome, 0)
        }
    }

    fn status(checks: Vec<PullRequestCheck>) -> PullRequestStatus {
        PullRequestStatus {
            mergeability: Mergeability::Clean,
            reviews: Vec::new(),
            checks,
            ..sample_status()
        }
    }

    fn with(checks: Vec<PullRequestCheck>) -> Task {
        Task {
            commit: Some("c0ffee".to_owned()),
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(status(checks)),
            ..task(TaskState::Passed)
        }
    }

    fn outcomes(status: &PullRequestStatus) -> Vec<(&str, PullRequestCheckOutcome)> {
        let checks = status.checks.iter();
        checks.map(|it| (it.name.as_str(), it.outcome)).collect()
    }

    fn refusal(task: &Task) -> String {
        assert!(!task.runs_ci_again_first());
        task.checks_to_run_again().unwrap_err().to_string()
    }

    #[test]
    fn only_checks_of_github_actions_that_did_not_succeed_run_again() {
        let task = with(vec![
            check("cut", 1, CutOff, 0),
            check("broken", 2, Failed, 0),
            check("fine", 3, Passed, 0),
            check("busy", 4, Running, 0),
            elsewhere("app", Failed),
            elsewhere("fine app", Passed),
        ]);
        let again = task.checks_to_run_again().unwrap();
        let jobs: Vec<_> = again.iter().map(|check| check.job).collect();
        assert_eq!(jobs, [Some(1), Some(2)]);
        assert_eq!(task.checks_elsewhere(), ["app"]);
    }

    #[test]
    fn it_is_refused_with_the_reason() {
        let broken = || with(vec![check("test", 1, Failed, 0)]);
        assert!(broken().checks_to_run_again().is_ok());
        for state in [TaskState::Running, TaskState::Merged] {
            let task = Task { state, ..broken() };
            let expected =
                format!("task 1 is {state}, so its checks on GitHub cannot run again now");
            assert_eq!(refusal(&task), expected);
        }

        let other =
            "pull request #40 has another commit than task 1, so its checks do not run again";
        let moved = Task {
            commit: Some("c2".to_owned()),
            ..broken()
        };
        assert_eq!(refusal(&moved), other);
        let mut pushed_elsewhere = broken();
        let named = pushed_elsewhere.pull_request_status.as_mut().unwrap();
        named.commit = "c2".to_owned();
        assert_eq!(refusal(&pushed_elsewhere), other);

        let none = no_open_pull_request(TaskId::new(1).unwrap()).to_string();
        assert_eq!(refusal(&task(TaskState::Passed)), none);
        let mut closed = broken();
        closed.pull_request_status.as_mut().unwrap().state = PullRequestState::Closed;
        assert_eq!(refusal(&closed), none);

        assert_eq!(
            refusal(&with(vec![elsewhere("a", CutOff), elsewhere("b", Failed)])),
            "Nook can only run checks of GitHub Actions again, and these are of another app: a, b"
        );
        assert_eq!(
            refusal(&with(vec![check("test", 1, Passed, 0)])),
            "no check of pull request #40 has failed or was cut off"
        );
        assert_eq!(
            refusal(&with(vec![check("test", 1, AskedAgain, 0)])),
            "the checks of pull request #40 were asked to run again already"
        );
    }

    #[test]
    fn running_again_comes_first_only_after_the_first_time_that_a_check_was_cut_off() {
        let first = |checks| with(checks).runs_ci_again_first();
        let failed = || check("b", 2, Failed, 0);
        assert!(first(vec![check("a", 1, CutOff, 0)]));
        assert!(first(vec![check("a", 1, CutOff, 0), failed()]));
        assert!(!first(vec![failed()]));
        assert!(!first(vec![check("a", 1, CutOff, 1)]));
        assert!(!first(vec![
            check("a", 1, CutOff, 1),
            check("b", 2, CutOff, 0)
        ]));
        // Running that one again is for its own app.
        assert!(!first(vec![elsewhere("a", CutOff), failed()]));
    }

    #[test]
    fn what_was_asked_for_counts_for_its_jobs_on_its_commit_only() {
        let asked = sample_asked();
        let checks = || vec![check("other", 1, Failed, 0), check("test", 2, CutOff, 0)];
        let mut now = status(checks());
        now.ask_again(&asked);
        assert_eq!(outcomes(&now), [("other", Failed), ("test", AskedAgain)]);
        assert!(now.waits_for_a_rerun());

        let mut newer = PullRequestStatus {
            commit: "c2".to_owned(),
            ..status(checks())
        };
        newer.ask_again(&asked);
        assert_eq!(outcomes(&newer), [("other", Failed), ("test", CutOff)]);
        assert!(!newer.waits_for_a_rerun());
    }

    #[test]
    fn only_the_refused_run_gets_its_results_back() {
        let mut second = check("lint", 3, Failed, 0);
        second.job_end.as_mut().unwrap().run = 2;
        second.outcome = AskedAgain;
        let mut asked = status(vec![check("test", 2, AskedAgain, 0), second]);
        asked.not_again(&[2]);
        assert_eq!(outcomes(&asked), [("test", AskedAgain), ("lint", Failed)]);
        asked.not_again(&[1]);
        assert_eq!(outcomes(&asked), [("test", CutOff), ("lint", Failed)]);
    }

    #[test]
    fn a_check_waits_until_github_shows_another_job_in_its_place() {
        let ok = || check("ok", 1, Passed, 0);
        let before = status(vec![check("test", 2, AskedAgain, 0), ok()]);
        let kept = |checks| {
            let mut now = status(checks);
            now.keep_asked(&before);
            let checks = now.checks.iter();
            let mut found: Vec<_> = checks.map(|check| (check.job, check.outcome)).collect();
            found.sort_by_key(|(job, _)| *job);
            found
        };
        let waits = [(Some(1), Passed), (Some(2), AskedAgain)];
        assert_eq!(kept(vec![ok(), check("test", 2, Failed, 0)]), waits);
        // It is not in the list for a moment.
        assert_eq!(kept(vec![ok()]), waits);
        let runs = [(Some(1), Passed), (Some(7), Running)];
        assert_eq!(kept(vec![ok(), check("test", 7, Running, 0)]), runs);

        let mut newer = PullRequestStatus {
            commit: "c2".to_owned(),
            ..status(Vec::new())
        };
        newer.keep_asked(&before);
        assert_eq!(newer.checks, []);
    }

    #[test]
    fn the_details_say_who_asked_and_what_became_of_it() {
        let mut rerun = sample_rerun();
        let still = status(vec![check("test", 2, CutOff, 0)]);
        let waits = status(vec![check("test", 2, AskedAgain, 0)]);
        let passed = status(vec![check("test", 7, Passed, 0)]);
        let asked = "by you on c0ffee: test was cut off";
        for status in [None, Some(&waits), Some(&passed)] {
            assert_eq!(rerun.describe(status), asked);
        }
        let did_not_start = format!("{asked}; GitHub did not start them");
        assert_eq!(rerun.describe(Some(&still)), did_not_start);
        let newer = PullRequestStatus {
            commit: "c2".to_owned(),
            ..still.clone()
        };
        assert_eq!(rerun.describe(Some(&newer)), asked);

        rerun.refused = Some(ChecksNotRunAgain {
            runs: vec![1],
            why: "too old".to_owned(),
        });
        rerun.asked.checks[0].was_cut_off = false;
        rerun.asked.commit = "c0ffee1234".to_owned();
        assert_eq!(
            rerun.describe(Some(&still)),
            "by you on c0ffee1: test failed; GitHub refused: too old"
        );
    }

    #[test]
    fn the_details_name_the_checks_that_were_refused_and_those_that_did_not_start() {
        let mut rerun = sample_rerun();
        rerun.asked.checks.push(CheckAgain {
            name: "lint".to_owned(),
            job: 3,
            run: 2,
            was_cut_off: false,
        });
        let asked = "by you on c0ffee: test was cut off, lint failed";
        // The first one runs.
        let only_lint = status(vec![
            check("test", 7, Running, 0),
            check("lint", 3, Failed, 0),
        ]);
        assert_eq!(
            rerun.describe(Some(&only_lint)),
            format!("{asked}; GitHub did not start lint")
        );
        let none = status(vec![
            check("test", 2, CutOff, 0),
            check("lint", 3, Failed, 0),
        ]);
        assert_eq!(
            rerun.describe(Some(&none)),
            format!("{asked}; GitHub did not start them")
        );

        rerun.refused = Some(ChecksNotRunAgain {
            runs: vec![1],
            why: "too old".to_owned(),
        });
        let refused = format!("{asked}; GitHub refused test: too old");
        assert_eq!(rerun.describe(None), refused);
        assert_eq!(
            rerun.describe(Some(&none)),
            format!("{refused}; GitHub did not start lint")
        );
    }

    #[test]
    fn only_a_job_of_github_actions_is_one_that_a_check_can_wait_for() {
        let runs = |checks| status(checks).has_a_job_running();
        assert!(runs(vec![check("test", 1, Running, 0)]));
        assert!(runs(vec![check("test", 1, RunningAgain, 0)]));
        assert!(!runs(vec![elsewhere("app", Running)]));
        assert!(!runs(vec![
            check("a", 1, AskedAgain, 0),
            check("b", 2, Passed, 0)
        ]));
    }

    #[test]
    fn nothing_is_recorded_if_something_else_became_known() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .record_pull_request(id, sample_pull_request())
            .unwrap();
        let mut known = status(vec![
            check("test", 2, CutOff, 0),
            check("lint", 3, Running, 0),
        ]);
        let observed = |status: &PullRequestStatus| {
            let status = Box::new(status.clone());
            Event::PullRequestObserved(status)
        };
        store.record(id, observed(&known)).unwrap();
        let now = store.task(id).unwrap();
        for seen in [
            Task {
                state: TaskState::Failed,
                ..now.clone()
            },
            Task {
                commit: Some("c2".to_owned()),
                ..now.clone()
            },
            Task {
                pull_request: None,
                ..now.clone()
            },
            Task {
                pull_request_status: None,
                ..now.clone()
            },
        ] {
            assert!(
                !store
                    .record_checks_run_again(&seen, sample_asked())
                    .unwrap()
            );
        }
        assert_eq!(store.task(id).unwrap(), now);
        assert!(store.record_checks_run_again(&now, sample_asked()).unwrap());

        // Another check waits already. That is not an answer to this request.
        let seen = store.task(id).unwrap();
        known.checks[0].outcome = AskedAgain;
        known.checks[1].outcome = Failed;
        store.record(id, observed(&known)).unwrap();
        assert!(
            !store
                .record_checks_run_again(&seen, sample_asked())
                .unwrap()
        );
    }

    #[test]
    fn only_an_answer_that_was_lost_or_a_fault_of_github_leaves_it_open() {
        let github = |detail: &str| Error::GitHub {
            detail: detail.to_owned(),
        };
        assert!(is_refusal(&github("Forbidden (HTTP 403)")));
        assert!(is_refusal(&Error::other("no login")));
        assert!(!is_refusal(&github("Bad Gateway (HTTP 502)")));
        assert!(!is_refusal(&github("no answer after 60 seconds")));
    }
}
