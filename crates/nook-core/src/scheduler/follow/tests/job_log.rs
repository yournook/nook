//! Tests of getting the log of a failed job, with an old and a new `gh`.

use super::super::{LOG_LIMIT, keep_log};
use super::*;
use crate::event::Event;
use nook_test_support::FakeJob;

impl Fixture {
    /// What `gh` was asked for the logs of jobs, without what is the same in each request.
    fn log_requests(&self) -> Vec<String> {
        let requests = self.github.requests().into_iter();
        requests
            .filter_map(|request| Some(request.split_once("/actions/jobs/")?.1.to_owned()))
            .filter(|request| request.contains("/logs"))
            .collect()
    }

    fn kept_log(&self) -> Option<String> {
        let log = self.status().checks[0].log.clone()?;
        Some(fs::read_to_string(log).unwrap())
    }
}

#[tokio::test]
async fn a_log_with_colors_is_kept_as_plain_text_with_an_old_and_a_new_gh() {
    let with_option = "100/logs --allow-escape-sequences";
    for (is_old, requests) in [
        (false, vec![with_option]),
        (true, vec![with_option, "100/logs"]),
    ] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.github.use_old_gh(is_old);
        let log =
            "\u{1b}[36;1mcargo test\u{1b}[0m\n\u{1b}]0;title\u{7}login ... \u{1b}[31mFAILED\n";
        fixture.github.set_job_log(100, log);
        fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);

        fixture.round().await;

        let kept = fixture.kept_log();
        assert_eq!(kept.as_deref(), Some("cargo test\nlogin ... FAILED\n"));
        fixture.round().await;
        assert_eq!(fixture.log_requests(), requests, "old: {is_old}");
    }
}

#[tokio::test]
async fn a_log_that_github_does_not_give_is_asked_for_three_times_and_again_for_a_fix() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    for asked in [1, 2, 3, 3, 3] {
        fixture.round().await;
        assert_eq!(fixture.log_requests().len(), asked);
    }
    assert_eq!(fixture.kept_log(), None);

    // Another job is asked for, whatever became of this one.
    let failed = [("test", Some("FAILURE")), ("build", Some("FAILURE"))];
    fixture.github.set_checks(1, &failed);
    fixture.round().await;
    let requests = fixture.log_requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[3].starts_with("101/logs"), "{requests:?}");

    fixture.github.set_job_log(100, "it broke\n");
    let plan = fixture
        .scheduler
        .plan_fix(project(), id(1), 0)
        .await
        .unwrap();
    assert!(plan.prompt.contains("    it broke\n"), "{}", plan.prompt);
    assert_eq!(fixture.kept_log().as_deref(), Some("it broke\n"));
}

/// Lets GitHub list this one job, of the name `test`, and asks it.
async fn listed(fixture: &mut Fixture, job: u64, conclusion: Option<&str>) {
    let checks = [(job, "test", conclusion)];
    fixture.github.set_checks_of_jobs(1, &checks);
    fixture.round().await;
}

#[tokio::test]
async fn a_failed_job_that_runs_again_has_its_log_and_end() {
    // Another job runs for it, or it runs once more itself.
    for running in [101, 100] {
        let mut fixture = Fixture::with_pull_request("echo mine > code").await;
        // GitHub has neither yet.
        listed(&mut fixture, 100, Some("FAILURE")).await;
        assert_eq!(fixture.kept_log(), None);
        fixture.github.set_job_log(100, "it broke\n");
        let jobs = [FakeJob::failed(100, 1, "test")];
        fixture.github.set_run(1, true, &jobs);

        listed(&mut fixture, running, None).await;

        assert_eq!(fixture.kept_log().as_deref(), Some("it broke\n"));
        let check = &fixture.status().checks[0];
        assert_eq!(check.outcome, PullRequestCheckOutcome::RunningAgain);
        assert!(check.job_end.is_some(), "{running}: {check:?}");

        listed(&mut fixture, running, None).await;
        assert_eq!(fixture.kept_log().as_deref(), Some("it broke\n"));
        let check = &fixture.status().checks[0];
        assert_eq!(check.outcome, PullRequestCheckOutcome::RunningAgain);
        assert!(check.job_end.is_some(), "{running}: {check:?}");
        assert_eq!(fixture.log_requests().len(), 2, "{running}");
    }
}

#[tokio::test]
async fn what_was_asked_in_vain_while_a_job_ran_again_is_asked_for_once_it_has_failed() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    listed(&mut fixture, 100, None).await;
    // An older version stored it so, although it has not ended.
    let mut status = fixture.status();
    status.checks[0].outcome = PullRequestCheckOutcome::RunningAgain;
    let observed = Event::PullRequestObserved(Box::new(status));
    fixture.store().record(id(1), observed).unwrap();
    for _ in 0..4 {
        listed(&mut fixture, 100, None).await;
    }
    assert_eq!(fixture.log_requests().len(), 3);

    fixture.github.set_job_log(100, "it broke\n");
    let jobs = [FakeJob::failed(100, 1, "test")];
    fixture.github.set_run(1, true, &jobs);
    listed(&mut fixture, 100, Some("FAILURE")).await;

    assert_eq!(fixture.kept_log().as_deref(), Some("it broke\n"));
    let check = &fixture.status().checks[0];
    assert!(check.job_end.is_some(), "{check:?}");
}

#[tokio::test]
async fn a_log_that_an_older_nook_kept_with_colors_is_made_plain_once() {
    let mut fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.github.set_job_log(100, "it broke\n");
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    fixture.round().await;
    let log = fixture.status().checks[0].log.clone().unwrap();
    let colored = "\u{1b}[31mit broke\u{1b}[0m\n";
    fs::write(&log, colored).unwrap();

    // Another daemon finds it, and tries again if it cannot be read for a moment.
    fixture.memory = Some(Memory::default());
    let away = log.with_extension("away");
    fs::rename(&log, &away).unwrap();
    fixture.round().await;
    fs::rename(&away, &log).unwrap();
    fixture.round().await;
    assert_eq!(fixture.kept_log().as_deref(), Some("it broke\n"));

    // It is not read again every minute, nor asked for.
    fs::write(&log, colored).unwrap();
    fixture.round().await;
    assert_eq!(fixture.kept_log().as_deref(), Some(colored));

    // Nor for good if it cannot be read.
    fixture.memory = Some(Memory::default());
    fs::rename(&log, &away).unwrap();
    for _ in 0..3 {
        fixture.round().await;
    }
    fs::rename(&away, &log).unwrap();
    fixture.round().await;
    assert_eq!(fixture.kept_log().as_deref(), Some(colored));
    assert_eq!(fixture.log_requests().len(), 1);
}

#[test]
fn of_a_long_log_the_last_whole_characters_of_its_text_are_kept() {
    let home = TempHome::new();
    let path = home.path().join("logs/1.log");
    let kept = |log: &str| {
        keep_log(&path, log.as_bytes()).unwrap();
        fs::read_to_string(&path).unwrap()
    };

    // The limit is in the middle of the first `ä`.
    let long = format!("first{}x", "ä".repeat(LOG_LIMIT / 2));
    let end = kept(&long);
    assert_eq!(end.len(), LOG_LIMIT - 1);
    assert!(end.ends_with("äx") && long.ends_with(&end));

    // What is left out does not count.
    let colors = "\u{1b}[31m".repeat(LOG_LIMIT / 5 + 1);
    assert_eq!(kept(&format!("first{colors}last")), "firstlast");
}

#[test]
fn a_log_that_is_no_utf_8_is_kept_too() {
    let home = TempHome::new();
    let path = home.path().join("logs/1.log");
    keep_log(&path, b"caf\xe9 \x1b[31mbroke\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "caf\u{fffd} broke\n");
}
