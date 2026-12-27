//! Tests of telling a check that was cut off from one that failed, and of running both again.

use nook_test_support::FakeJob;

use super::*;
use crate::Error;
use crate::event::Event;
use crate::fix::Fault;
use crate::prompt::{Expected, NewPrompt, PromptEdit};
use crate::pull_request::{JobEnded, RerunAnswer};
use crate::scheduler::fixture::until_retry_fails;

const ASKED: &str = "checks_run_again";
const REFUSED: &str = "checks_not_run_again";
const OBSERVED: &str = "pull_request_observed";
const FAILURE: Option<&str> = Some("FAILURE");
const CUT_OFF: &str = "CI cut off, no result: test";
const NONE: [&str; 0] = [];

impl Fixture {
    /// Task 1, whose pull request has the check `test`. Its job 100 in the run 1 was cut off.
    async fn with_check_cut_off() -> Self {
        let mut fixture = Self::with_pull_request("echo mine > code").await;
        let jobs = [FakeJob::cut_off(100, 1, "test")];
        fixture.shows(&[(100, "test", FAILURE)], &jobs).await;
        assert_eq!(fixture.problems(), [CUT_OFF]);
        fixture
    }

    /// Lets GitHub show `checks`, and `jobs` in the run 1, which is over. Asks it once.
    async fn shows(&mut self, checks: &[(u64, &str, Option<&str>)], jobs: &[FakeJob]) {
        self.github.set_checks_of_jobs(1, checks);
        self.github.set_run(1, true, jobs);
        self.round().await;
    }

    async fn rerun(&self) -> Result<RerunAnswer, Error> {
        self.scheduler.rerun_ci(project(), id(1)).await
    }

    async fn refusal(&self) -> String {
        self.rerun().await.unwrap_err().to_string()
    }

    /// What GitHub was asked about jobs and runs, without the logs.
    fn job_requests(&self) -> Vec<String> {
        let requests = self.github.requests().into_iter();
        requests
            .filter_map(|request| Some(request.split_once("/actions/")?.1.to_owned()))
            .filter(|request| !request.contains("/logs"))
            .collect()
    }

    /// What the details say about each time that the checks ran again.
    async fn reruns(&self) -> Vec<String> {
        let details = self.details().await;
        let status = details.pull_request_status;
        let reruns = details.ci_reruns.iter();
        reruns
            .map(|rerun| rerun.describe(status.as_ref()))
            .collect()
    }

    /// Another daemon, which knows only what was recorded.
    fn restart(&mut self) {
        self.memory = Some(Memory::default());
        self.scheduler = Scheduler::new(
            NookDir::new(self.home.nook_dir()),
            Arc::new(Supervisor::new()),
            self.scheduler.0.environment.clone(),
        );
    }

    fn short_commit(&self) -> String {
        self.task().commit.unwrap()[..7].to_owned()
    }
}

#[tokio::test]
async fn failed_and_cut_off_checks_are_told_apart_and_run_again_together() {
    let mut fixture = Fixture::pushed_here("echo mine > code").await;
    let checks = [
        (100, "lint", FAILURE),
        (101, "test", FAILURE),
        (102, "mac", Some("CANCELLED")),
        (103, "build", Some("SUCCESS")),
        (0, "app", FAILURE),
        (0, "stale app", Some("STALE")),
    ];
    let jobs = [
        FakeJob::failed(100, 1, "lint"),
        FakeJob::cut_off(101, 1, "test"),
        FakeJob::without_machine(102, 1, "mac"),
    ];
    fixture.shows(&checks, &jobs).await;

    let expected = [
        "CI cut off, no result: test, mac, stale app",
        "CI failed: lint, app",
    ];
    assert_eq!(fixture.problems(), expected);
    assert!(fixture.task().runs_ci_again_first());
    let checks = fixture.status().checks.into_iter();
    let ends: Vec<_> = checks.map(|check| check.about_end()).collect();
    let cut_off = "cut off during the step step 2; it ran for 1m 30s";
    let no_machine = "cut off; it got no machine";
    let expected = [None, Some(cut_off), Some(no_machine), None, None, None];
    assert_eq!(ends, expected.map(|end| end.map(str::to_owned)));
    // Nook does not do it by itself.
    assert_eq!(fixture.github.reruns(), NONE);

    let answer = fixture.rerun().await.unwrap();

    assert_eq!(answer.checks, ["lint", "test", "mac"]);
    assert_eq!(answer.elsewhere, ["app", "stale app"]);
    assert_eq!(answer.refused, None);
    assert_eq!(fixture.github.reruns(), ["1"]);
    let left = ["CI cut off, no result: stale app", "CI failed: app"];
    assert_eq!(fixture.problems(), left);
}

#[tokio::test]
async fn running_again_starts_no_agent_and_pushes_nothing_and_waits_for_the_result() {
    let mut fixture = Fixture::with_check_cut_off().await;
    let before = fixture.details().await;
    let (pushes, branch) = (fixture.github.pushes(), fixture.github.branch("nook/1"));

    fixture.rerun().await.unwrap();

    let after = fixture.details().await;
    assert_eq!(after.runs, before.runs);
    assert_eq!(after.task.state, TaskState::Passed);
    assert_eq!(after.commit, before.commit);
    assert_eq!(fixture.github.pushes(), pushes);
    assert_eq!(fixture.github.branch("nook/1"), branch);

    // GitHub still shows the old result, and then nothing for a moment.
    fixture.round().await;
    assert_eq!(fixture.problems(), NONE);
    assert_eq!(fixture.readiness(), "▸ checks run");
    fixture.github.set_checks_of_jobs(1, &[]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ checks run");
    let already = "the checks of pull request #1 were asked to run again already";
    assert_eq!(fixture.refusal().await, already);

    fixture.shows(&[(200, "test", None)], &[]).await;
    assert_eq!(fixture.problems(), NONE);
    assert_eq!(
        fixture.status().checks[0].outcome,
        PullRequestCheckOutcome::Running
    );
    // However long it runs.
    fixture.make_earlier(ASKED, Duration::from_secs(3600));
    fixture.round().await;
    assert_eq!(fixture.problems(), NONE);

    fixture.shows(&[(200, "test", Some("SUCCESS"))], &[]).await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
    // It is not hidden that it passed only the second time.
    let told = format!("by you on {}: test was cut off", fixture.short_commit());
    assert_eq!(fixture.reruns().await, [told]);
    let nothing = "no check of pull request #1 has failed or was cut off";
    assert_eq!(fixture.refusal().await, nothing);
    assert_eq!(fixture.github.reruns(), ["1"]);
}

#[tokio::test]
async fn an_end_that_is_read_late_does_not_make_a_kept_check_cut_off() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    // GitHub does not say yet how the job ended.
    fixture.shows(&[(100, "test", FAILURE)], &[]).await;
    assert_eq!(fixture.problems(), ["CI failed: test"]);

    let jobs = [FakeJob::cut_off(100, 1, "test")];
    fixture.shows(&[(101, "test", None)], &jobs).await;

    let kept = fixture.status().checks.pop().unwrap();
    assert_eq!(kept.job, Some(100));
    assert!(kept.job_end.is_some(), "{kept:?}");
    assert_eq!(kept.outcome, PullRequestCheckOutcome::RunningAgain);
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    let nothing = "no check of pull request #1 has failed or was cut off";
    assert_eq!(fixture.refusal().await, nothing);
}

#[tokio::test]
async fn a_rerun_that_starts_after_two_minutes_leaves_nothing_of_the_old_job() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let jobs = [FakeJob::failed(100, 1, "test")];
    fixture.shows(&[(100, "test", FAILURE)], &jobs).await;
    fixture.rerun().await.unwrap();
    fixture.make_earlier(ASKED, Duration::from_secs(121));
    fixture.round().await;
    assert_eq!(fixture.problems(), ["CI failed: test"]);

    fixture.shows(&[(200, "test", None)], &[]).await;

    let checks = fixture.status().checks;
    let found: Vec<_> = { checks.iter() }
        .map(|check| (check.name.as_str(), check.job, check.outcome))
        .collect();
    let runs = PullRequestCheckOutcome::Running;
    assert_eq!(found, [("test", Some(200), runs)]);
    assert_eq!(fixture.problems(), NONE);
    assert_eq!(fixture.readiness(), "▸ checks run");
}

#[tokio::test]
async fn a_check_that_is_cut_off_again_is_for_the_agent_until_there_is_a_new_commit() {
    let mut fixture = Fixture::with_check_cut_off().await;
    assert!(fixture.task().runs_ci_again_first());
    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    let once = Fault::CheckCutOff {
        name: "test".to_owned(),
        times: 1,
    };
    assert_eq!(plan.faults(), [once]);
    assert!(plan.prompt.contains("Nobody knows why"), "{}", plan.prompt);

    fixture.rerun().await.unwrap();
    let twice = [
        FakeJob::cut_off(100, 1, "test"),
        FakeJob::cut_off(200, 2, "test"),
    ];
    fixture.github.set_job_log(200, "shutdown signal\n");
    fixture.shows(&[(200, "test", FAILURE)], &twice).await;

    let words = "CI cut off 2 times, maybe by the code: test";
    assert_eq!(fixture.problems(), [words]);
    assert!(!fixture.task().runs_ci_again_first());
    // Both are still there.
    assert!(fixture.task().checks_to_run_again().is_ok());
    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    assert_eq!(plan.faults[0].fault.to_string(), words);
    for part in [
        "Find out why a check on GitHub was cut off: test",
        "This check was cut off 2 times on the same commit.",
        "it ran for 1m 30s, and before that it ran for 1m 30s.",
        "    shutdown signal\n",
    ] {
        assert!(plan.prompt.contains(part), "{part}: {}", plan.prompt);
    }
    let told = fixture.talk().await;
    let line = "were cut off 2 times, maybe by the code:\n\n- test was cut off during the step step \
                2; it ran for 1m 30s, and before that it ran for 1m 30s. The end of its log is in ";
    assert!(told.contains(line), "{told}");

    let task = fixture.say("echo more > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.push(id(1)).await;
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ waits for GitHub");
    fixture
        .github
        .set_checks_of_jobs(1, &[(300, "test", FAILURE)]);
    let jobs = [FakeJob::cut_off(300, 1, "test")];
    fixture.github.set_run(2, true, &jobs);
    fixture.round().await;
    assert_eq!(fixture.problems(), [CUT_OFF]);
    assert!(fixture.task().runs_ci_again_first());
}

#[tokio::test]
async fn each_run_of_the_commit_with_a_failed_check_runs_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    // Two workflows have a job with the same name.
    fixture.github.set_run(
        2,
        true,
        &[
            FakeJob::cut_off(90, 1, "test"),
            FakeJob::failed(101, 2, "test"),
        ],
    );
    let checks = [
        (100, "test", FAILURE),
        (101, "test", FAILURE),
        (102, "fine", Some("SUCCESS")),
    ];
    fixture
        .shows(&checks, &[FakeJob::cut_off(100, 1, "test")])
        .await;
    // Their jobs tell them apart.
    let both = [
        "CI cut off, no result: test (job 100)",
        "CI failed: test (job 101)",
    ];
    assert_eq!(fixture.problems(), both);

    fixture.rerun().await.unwrap();

    assert_eq!(fixture.github.reruns(), ["1", "2"]);
    assert_eq!(fixture.problems(), NONE);
}

#[tokio::test]
async fn a_planned_retry_and_the_text_for_it_stay_when_the_checks_run_again() {
    let mut fixture = Fixture::new();
    let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    let retries = "[retry]\nmax = 2\nwait = \"1h\"\non = [\"agent\"]\n";
    fixture.repo.write_nook_toml(&(settings + retries));
    fixture.repo.commit("Nook retries");
    let task = fixture.run("echo mine > code").await;
    fixture.push(task.id).await;
    let jobs = [FakeJob::cut_off(100, 1, "test")];
    fixture.shows(&[(100, "test", FAILURE)], &jobs).await;
    let scheduler = fixture.scheduler.clone();
    let faults = scheduler.plan_fix(project(), id(1), 0).await;
    let faults = faults.unwrap().faults();
    // The agent of the fix fails, so the pull request still has the commit of the task.
    let fix = scheduler.fix(project(), id(1), faults, "exit 3".to_owned(), 0, None);
    fix.await.unwrap();
    let failed = scheduler.wait(&project(), id(1)).await.unwrap();
    let planned = failed.next_start().unwrap();
    let new = NewPrompt {
        text: "Keep the name.".to_owned(),
        expects: Some(Expected::AutoRetry),
    };
    scheduler.edit_prompt(project(), id(1), new).await.unwrap();
    let before = fixture.task();
    assert_eq!(before.prompt_edit(), Some(PromptEdit::Add));
    assert!(before.checks_to_run_again().is_ok());
    let left = || {
        let history = fixture.store().history(id(1)).unwrap();
        (history.undelivered.prompts().to_vec(), history.asked)
    };
    let asked = left();
    assert_eq!(asked.0, ["Keep the name."]);

    assert_eq!(fixture.rerun().await.unwrap().checks, ["test"]);

    assert_eq!(left(), asked);
    let after = fixture.task();
    assert_eq!(after.next_start(), Some(planned));
    assert_eq!(after.prompt_edit(), Some(PromptEdit::Add));
    assert_eq!((after.state, &after.reason), (before.state, &before.reason));

    let starts = scheduler.clone();
    let start = move || {
        starts.wait_until_over(&project(), id(1)).unwrap();
        starts.start_planned(&project(), id(1), planned, SystemTime::now());
    };
    let started = async { spawn_blocking(start).await.unwrap() };
    until_retry_fails(&scheduler, started).await;
    scheduler.wait(&project(), id(1)).await.unwrap();
    let events = fixture.store().events(id(1)).unwrap().into_iter().rev();
    let mut texts = events.filter_map(|recorded| match recorded.event {
        Event::AgentPrompted(prompted) => Some(prompted.prompt),
        _ => None,
    });
    let got = texts.next().unwrap();
    assert!(got.contains("\n\nKeep the name.\n"), "{got}");
    assert_eq!(left().0, NONE);
}

#[tokio::test]
async fn an_agent_is_told_which_checks_were_cut_off_and_which_failed() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    // The check of another workflow has the same name and failed.
    let jobs = [
        FakeJob::failed(100, 1, "test"),
        FakeJob::cut_off(101, 1, "test"),
    ];
    let checks = [(100, "test", FAILURE), (101, "test", FAILURE)];
    fixture.shows(&checks, &jobs).await;

    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    let was_cut_off = "It was cut off during the step step 2; it ran for 1m 30s.";
    assert_eq!(plan.prompt.matches(was_cut_off).count(), 1);
    let told = fixture.talk().await;
    let part = |from: &str, to: &str| {
        let part = told.split(from).nth(1).and_then(|it| it.split(to).next());
        part.unwrap_or_else(|| panic!("{from}: {told}")).to_owned()
    };
    let cut_off = part("were cut off, no result:\n", "\n\nThat does not say why.");
    assert_eq!(cut_off.matches("\n- test").count(), 1, "{cut_off}");
    assert!(
        cut_off.contains("\n- test (job 101) was cut off during"),
        "{cut_off}"
    );
    let failed = part("These checks on GitHub failed:\n", "\n\n");
    assert!(failed.contains("- test (job 100)"), "{failed}");
    assert!(!failed.contains("was cut off"), "{failed}");
}

#[tokio::test]
async fn an_agent_gets_one_entry_for_a_failed_check_and_the_one_that_runs_for_it() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_job_log(100, "it broke\n");
    let jobs = [FakeJob::failed(100, 1, "test")];
    fixture.shows(&[(100, "test", FAILURE)], &jobs).await;
    fixture.shows(&[(101, "test", None)], &jobs).await;
    assert_eq!(fixture.status().checks.len(), 2);

    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    let told = fixture.talk().await;

    assert!(plan.prompt.contains("    it broke\n"), "{}", plan.prompt);
    assert!(!plan.prompt.contains("(job "), "{}", plan.prompt);
    let failed = "These checks on GitHub failed:\n\n- test";
    assert!(told.contains(failed), "{told}");
    assert!(!told.contains("(job "), "{told}");
}

#[tokio::test]
async fn nothing_changes_while_a_run_has_not_ended() {
    let mut fixture = Fixture::with_check_cut_off().await;
    let jobs = [FakeJob::cut_off(100, 1, "test")];
    fixture.github.set_run(1, false, &jobs);
    fixture.round().await;
    let events = fixture.events();

    let refusal = fixture.refusal().await;

    let expected = "a run of pull request #1 has not ended, and GitHub runs its checks again \
                    only then; try again once it has";
    assert_eq!(refusal, expected);
    assert_eq!(fixture.events(), events);
    assert_eq!(fixture.github.reruns(), NONE);
    assert_eq!(fixture.problems(), [CUT_OFF]);
}

#[tokio::test]
async fn a_pull_request_with_another_commit_is_left_alone() {
    let mut fixture = Fixture::with_check_cut_off().await;
    fixture.commit_to_the_pull_request();

    let refusal = fixture.refusal().await;

    let expected = "pull request #1 has another commit than task 1, so its checks do not run again";
    assert_eq!(refusal, expected);
    fixture.round().await;
    assert_eq!(fixture.github.reruns(), NONE);
    assert_eq!(fixture.reruns().await, NONE);
}

#[tokio::test]
async fn a_push_after_the_request_begins_anew() {
    let mut fixture = Fixture::with_check_cut_off().await;
    fixture.rerun().await.unwrap();
    let commit = fixture.short_commit();
    fixture.talk().await;
    fixture.say("echo more > code").await;
    fixture.push(id(1)).await;

    fixture.round().await;

    assert_eq!(fixture.readiness(), "▸ waits for GitHub");
    assert_eq!(fixture.status().checks, []);
    let told = format!("by you on {commit}: test was cut off");
    assert_eq!(fixture.reruns().await, [told]);
}

#[tokio::test]
async fn what_github_refuses_leaves_the_old_result_and_its_reason() {
    let mut fixture = Fixture::with_check_cut_off().await;
    let why = "Must have admin rights to Repository.";
    fixture.github.refuse_rerun(1, Some(why));

    let refusal = fixture.refusal().await;

    assert!(refusal.starts_with("GitHub did not run the checks again: "));
    assert!(refusal.contains(why), "{refusal}");
    assert_eq!(fixture.problems(), [CUT_OFF]);
    let told = fixture.reruns().await;
    assert!(told[0].contains("GitHub refused: "), "{told:?}");
    assert!(told[0].contains(why), "{told:?}");
    fixture.round().await;
    assert_eq!(fixture.problems(), [CUT_OFF]);

    fixture.github.refuse_rerun(1, None);
    fixture.rerun().await.unwrap();
    assert_eq!(fixture.problems(), NONE);
    assert_eq!(fixture.reruns().await.len(), 2);
}

#[tokio::test]
async fn one_refused_run_does_not_stop_the_other() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture
        .github
        .set_run(2, true, &[FakeJob::failed(101, 1, "lint")]);
    let checks = [(100, "test", FAILURE), (101, "lint", FAILURE)];
    fixture
        .shows(&checks, &[FakeJob::cut_off(100, 1, "test")])
        .await;
    fixture.github.refuse_rerun(1, Some("too old"));

    let answer = fixture.rerun().await.unwrap();

    assert_eq!(answer.checks, ["lint"]);
    assert!(answer.refused.unwrap().contains("too old"));
    assert_eq!(fixture.github.reruns(), ["2"]);
    assert_eq!(fixture.problems(), [CUT_OFF]);
    let checks = fixture.status().checks;
    assert_eq!(checks[1].outcome, PullRequestCheckOutcome::AskedAgain);
}

#[tokio::test]
async fn an_answer_that_is_lost_is_no_refusal() {
    let mut fixture = Fixture::with_check_cut_off().await;
    fixture.github.lose_answers(true);

    let refusal = fixture.refusal().await;

    let expected = "GitHub did not say whether it runs the checks again: ";
    assert!(refusal.starts_with(expected), "{refusal}");
    assert_eq!(fixture.github.reruns(), ["1"]);
    fixture.round().await;
    assert_eq!(fixture.problems(), NONE);
    assert_eq!(fixture.reruns().await.len(), 1);
}

#[tokio::test]
async fn checks_that_never_start_come_back_after_two_minutes_also_after_a_restart() {
    let mut fixture = Fixture::with_check_cut_off().await;
    fixture.rerun().await.unwrap();
    fixture.restart();
    fixture.make_earlier(ASKED, Duration::from_secs(100));
    fixture.round().await;
    assert_eq!(fixture.problems(), NONE);
    let asked = format!("by you on {}: test was cut off", fixture.short_commit());
    assert_eq!(fixture.reruns().await, [asked.as_str()]);

    fixture.make_earlier(ASKED, Duration::from_secs(20));
    fixture.round().await;

    assert_eq!(fixture.problems(), [CUT_OFF]);
    let told = format!("{asked}; GitHub did not start them");
    assert_eq!(fixture.reruns().await, [told]);
    fixture.rerun().await.unwrap();
    assert_eq!(fixture.github.reruns(), ["1", "1"]);
}

#[tokio::test]
async fn nothing_is_asked_for_that_cannot_be_recorded() {
    let fixture = Fixture::with_check_cut_off().await;
    fixture.cut_off(1, ASKED);

    fixture.refusal().await;

    assert_eq!(fixture.github.reruns(), NONE);
    assert_eq!(fixture.problems(), [CUT_OFF]);
}

#[tokio::test]
async fn a_refusal_that_cannot_be_recorded_is_told_and_does_not_wait_forever() {
    let mut fixture = Fixture::with_check_cut_off().await;
    fixture.github.refuse_rerun(1, Some("too old"));
    fixture.cut_off(1, REFUSED);

    let refusal = fixture.refusal().await;

    assert!(refusal.contains("too old"), "{refusal}");
    fixture.make_earlier(ASKED, Duration::from_secs(120));
    fixture.round().await;
    assert_eq!(fixture.problems(), [CUT_OFF]);
}

#[tokio::test]
async fn of_two_clients_that_ask_at_once_one_is_refused() {
    let fixture = Fixture::with_check_cut_off().await;

    let (one, other) = tokio::join!(fixture.rerun(), fixture.rerun());

    assert_eq!(u8::from(one.is_ok()) + u8::from(other.is_ok()), 1);
    assert_eq!(fixture.github.reruns(), ["1"]);
    assert_eq!(fixture.reruns().await.len(), 1);
}

#[tokio::test]
async fn jobs_that_cannot_be_read_count_as_failed_and_are_asked_for_three_times() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, &[("test", FAILURE)]);
    for asked in [1, 2, 3, 3] {
        fixture.round().await;
        assert_eq!(fixture.job_requests().len(), asked);
    }
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    assert!(!fixture.task().runs_ci_again_first());
    let unknown = "Nook knows nothing more about how it ended";
    let check = &fixture.status().checks[0];
    assert_eq!(check.about_end().as_deref(), Some(unknown));

    let refusal = "GitHub does not say which run these checks belong to, so none runs again: test";
    assert_eq!(fixture.refusal().await, refusal);
    // GitHub knows the job, but not how it ended.
    let runs = FakeJob {
        conclusion: "success",
        ..FakeJob::failed(100, 1, "test")
    };
    fixture.github.set_run(1, true, &[runs]);
    assert_eq!(fixture.refusal().await, refusal);
    fixture.github.garble_job(100);
    let why = fixture.refusal().await;
    let detail = why.strip_prefix(refusal).unwrap();
    assert!(
        detail.starts_with(": ") && detail.contains("cannot be read"),
        "{why}"
    );
    assert_eq!(fixture.github.reruns(), NONE);
}

/// A step of a workflow can make a check of its own. It has the app of GitHub Actions, and
/// its number is not that of a job.
#[tokio::test]
async fn a_failed_check_that_is_no_job_does_not_keep_the_others_from_running_again() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let checks = [(900, "Test Results", FAILURE), (100, "test", FAILURE)];
    let jobs = [FakeJob::cut_off(100, 1, "test")];
    fixture.shows(&checks, &jobs).await;
    assert_eq!(fixture.problems(), [CUT_OFF, "CI failed: Test Results"]);

    let answer = fixture.rerun().await.unwrap();

    assert_eq!(answer.checks, ["test"]);
    assert_eq!(answer.unknown, ["Test Results"]);
    assert_eq!(fixture.github.reruns(), ["1"]);
}

#[tokio::test]
async fn after_an_answer_that_fails_the_other_jobs_wait_for_the_next_round() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture
        .github
        .set_run(2, true, &[FakeJob::failed(101, 1, "lint")]);
    fixture.github.garble_job(101);
    let checks = [(101, "lint", FAILURE), (100, "test", FAILURE)];
    let jobs = [FakeJob::cut_off(100, 1, "test")];

    fixture.shows(&checks, &jobs).await;

    assert_eq!(fixture.job_requests(), ["jobs/101"]);
    // Then the other one comes first.
    fixture.round().await;
    let requests = fixture.job_requests();
    assert_eq!(requests[1], "jobs/100");
    assert_eq!((requests.len(), requests[3].as_str()), (4, "jobs/101"));
    assert_eq!(fixture.problems(), [CUT_OFF, "CI failed: lint"]);
}

/// Asked an hour ago for `test`, which was cut off, and for `judge`, which needs it and failed.
async fn with_a_judge() -> Fixture {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let checks = [(100, "test", FAILURE), (101, "judge", FAILURE)];
    fixture.shows(&checks, &JUDGED).await;
    fixture.rerun().await.unwrap();
    fixture.make_earlier(ASKED, Duration::from_secs(3600));
    fixture
}

const JUDGED: [FakeJob; 2] = [
    FakeJob::cut_off(100, 1, "test"),
    FakeJob::failed(101, 1, "judge"),
];

#[tokio::test]
async fn a_check_that_needs_another_one_has_two_minutes_after_that_has_ended() {
    let mut fixture = with_a_judge().await;
    let checks = [(200, "test", None), (101, "judge", FAILURE)];
    fixture.shows(&checks, &JUDGED).await;
    assert_eq!(fixture.problems(), NONE);

    // GitHub has not created the other job yet.
    let checks = [(200, "test", Some("SUCCESS")), (101, "judge", FAILURE)];
    fixture.shows(&checks, &JUDGED).await;
    assert_eq!(fixture.problems(), NONE);
    fixture.restart();
    fixture.make_earlier(OBSERVED, Duration::from_secs(100));
    fixture.round().await;
    assert_eq!(fixture.problems(), NONE);
    assert_eq!(fixture.readiness(), "▸ checks run");
    let told = fixture.reruns().await;
    assert!(told[0].ends_with("judge failed"), "{told:?}");

    // Other news does not make it wait longer.
    fixture.github.set_draft(1, true);
    fixture.round().await;
    fixture.make_earlier(OBSERVED, Duration::from_secs(20));
    fixture.round().await;
    assert_eq!(fixture.problems(), ["CI failed: judge"]);
    let told = fixture.reruns().await;
    let late = "; GitHub did not start judge";
    assert!(told[0].ends_with(late), "{told:?}");
}

#[tokio::test]
async fn a_check_that_starts_after_its_old_result_counted_again_runs_as_asked() {
    let mut fixture = with_a_judge().await;
    fixture.round().await;
    assert_eq!(fixture.problems().len(), 2);

    let checks = [(200, "test", Some("SUCCESS")), (201, "judge", None)];
    fixture.shows(&checks, &JUDGED).await;
    assert_eq!(fixture.problems(), NONE);
    fixture.round().await;
    assert_eq!(fixture.problems(), NONE);

    let checks = [(200, "test", Some("SUCCESS")), (201, "judge", FAILURE)];
    let jobs = [FakeJob::failed(201, 2, "judge")];
    fixture.shows(&checks, &jobs).await;
    assert_eq!(fixture.problems(), ["CI failed: judge"]);
    // Somebody runs it again on GitHub.
    let checks = [(200, "test", Some("SUCCESS")), (301, "judge", None)];
    fixture.shows(&checks, &jobs).await;
    assert_eq!(fixture.problems(), ["CI failed: judge"]);
}

#[tokio::test]
async fn a_check_that_github_does_not_list_meanwhile_keeps_the_pull_request_from_a_merge() {
    let mut fixture = with_a_judge().await;

    // The first one started and ended between two rounds.
    let passed = (200, "test", Some("SUCCESS"));
    for _ in 0..2 {
        fixture.shows(&[passed], &JUDGED).await;
        assert_eq!(fixture.readiness(), "▸ checks run");
    }

    let checks = [passed, (201, "judge", Some("SUCCESS"))];
    fixture.shows(&checks, &JUDGED).await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
}

#[tokio::test]
async fn a_job_that_was_cancelled_during_a_step_counts_as_failed() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let job = FakeJob {
        conclusion: "cancelled",
        ..FakeJob::cut_off(100, 1, "test")
    };
    fixture
        .shows(&[(100, "test", Some("CANCELLED"))], &[job])
        .await;

    assert_eq!(fixture.problems(), ["CI failed: test"]);
    let check = &fixture.status().checks[0];
    assert_eq!(check.job_end.as_ref().unwrap().how, JobEnded::Cancelled);
    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    let told = "It was cancelled on GitHub during the step step 2, by somebody or at its time \
                limit; it ran for 1m 30s.";
    assert!(plan.prompt.contains(told), "{}", plan.prompt);
}

#[tokio::test]
async fn jobs_are_asked_for_once_for_each_result_and_on_every_page() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.shows(&[(1, "fine", Some("SUCCESS"))], &[]).await;
    assert_eq!(fixture.job_requests(), NONE);

    let fine = |id| FakeJob {
        conclusion: "success",
        steps: &[],
        ..FakeJob::cut_off(id, 1, "fine")
    };
    let mut jobs: Vec<FakeJob> = (1..=120).map(fine).collect();
    jobs[10] = FakeJob::failed(11, 1, "lint");
    jobs[110] = FakeJob::cut_off(111, 1, "test");
    let checks = [(11, "lint", FAILURE), (111, "test", FAILURE)];
    fixture.shows(&checks, &jobs).await;
    fixture.round().await;

    assert_eq!(fixture.problems(), [CUT_OFF, "CI failed: lint"]);
    let requests = fixture.job_requests();
    assert_eq!(requests.len(), 3, "{requests:?}");
}

/// The fake GitHub answers the question about the jobs only when the test lets it.
#[tokio::test]
async fn a_slow_answer_about_jobs_holds_up_nothing_else() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    let github = &fixture.github;
    github.set_checks(1, &[("test", FAILURE)]);
    github.set_run(1, true, &[FakeJob::cut_off(100, 1, "test")]);
    github.hang_jobs(true);
    fixture.round_beside_the_jobs().await;
    let waits = || fixture.github.a_job_hangs().then_some(()).ok_or(());
    wait_until(LONG, waits);

    fixture.github.set_draft(1, true);
    for _ in 0..4 {
        fixture.round_beside_the_jobs().await;
    }

    assert!(fixture.status().is_draft);
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    assert_eq!(fixture.job_requests().len(), 1);

    fixture.github.hang_jobs(false);
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.problems(), [CUT_OFF]);
    // The late answer did not bring the old status back, and it was not lost. So GitHub was
    // asked once about the job and once about the others of its run.
    assert!(fixture.status().is_draft);
    assert_eq!(fixture.job_requests().len(), 2);
}
