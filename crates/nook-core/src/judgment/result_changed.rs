//! A check had another outcome in an earlier run of the same code.
//!
//! Running checks again until they pass would hide a flaky test, so a result
//! that changes on the same commit needs a person. An earlier result counts if
//! it ran on the same commit, with the same command and the same environment.
//! The name of the gate does not count, so that renaming a gate does not hide
//! a check that changes its result. The commit that `nook.toml` was read from
//! does not count either: a moving base branch does not make a flaky check
//! reliable. A task from before the commands were recorded is compared by the
//! name instead.
//!
//! A check that did not finish within its limit and one that ran with another limit
//! are not the same check: giving a slow check more time does not make it flaky. A
//! result that a run took over from the run before is compared like one that ran, so
//! that going on does not hide a change that the run before found.

use super::{EndedCheck, Facts};
use crate::event::{CheckOutcome, Signal, SignalKind, Subject};
use crate::status::CheckReport;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    facts
        .checks
        .iter()
        .filter_map(|check| signal(facts, check))
        .collect()
}

fn signal(facts: &Facts<'_>, check: &EndedCheck) -> Option<Signal> {
    let result = &check.result;
    let command = facts
        .config
        .config
        .gates
        .iter()
        .find(|gate| gate.name == result.name)
        .map(|gate| gate.command.as_str());
    let same_code = |earlier: &&CheckReport| {
        let same_check = match &earlier.command {
            Some(earlier) => Some(earlier.as_str()) == command,
            None => earlier.result.name == result.name,
        };
        // A check that ran out of time says nothing about one with another limit.
        let timed_out = [earlier.result.outcome, result.outcome].contains(&CheckOutcome::TimedOut);
        let other_limit = earlier
            .result
            .timeout
            .zip(result.timeout)
            .is_some_and(|(a, b)| a != b);
        same_check
            && earlier.result.commit == result.commit
            && earlier.result.env_hash == result.env_hash
            && !(timed_out && other_limit)
    };
    let changed = facts
        .earlier
        .iter()
        .filter(same_code)
        .rfind(|earlier| earlier.result.outcome != result.outcome)?;
    Some(Signal {
        kind: SignalKind::ResultChanged,
        subject: Some(Subject::Check {
            name: result.name.clone(),
        }),
        detail: format!(
            "the check {:?} {} in run {} and {} in this run, on the same commit",
            result.name,
            words(changed.result.outcome),
            changed.run,
            words(result.outcome),
        ),
    })
}

fn words(outcome: CheckOutcome) -> &'static str {
    match outcome {
        CheckOutcome::Passed => "passed",
        CheckOutcome::Failed => "failed",
        CheckOutcome::TimedOut => "timed out",
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::tests::facts;
    use super::super::{EndedCheck, Facts};
    use super::detect;
    use crate::config::{ConfigFile, Gate, OnFail};
    use crate::event::{CheckOutcome, CheckResult, DiffSummary, SignalKind, Subject};
    use crate::status::CheckReport;

    fn result(name: &str, outcome: CheckOutcome, commit: &str, env_hash: &str) -> CheckResult {
        CheckResult {
            name: name.to_owned(),
            on_fail: OnFail::Fail,
            outcome,
            exit_code: None,
            duration: Duration::ZERO,
            commit: commit.to_owned(),
            config_commit: "c0f1".to_owned(),
            env_hash: env_hash.to_owned(),
            timeout: None,
            taken_from: None,
        }
    }

    fn earlier(
        run: u32,
        outcome: CheckOutcome,
        command: Option<&str>,
        commit: &str,
        env_hash: &str,
    ) -> CheckReport {
        CheckReport {
            run,
            step: "check-1".to_owned(),
            result: result("test", outcome, commit, env_hash),
            command: command.map(str::to_owned),
        }
    }

    /// The details found for a check "test" that `now` ended, with a gate that
    /// runs `cargo test`, after the `earlier` ones.
    fn found(now: CheckOutcome, earlier: &[CheckReport]) -> Vec<String> {
        found_with(result("test", now, "c0ffee", "e1"), earlier)
    }

    /// The same for the result `now`.
    fn found_with(now: CheckResult, earlier: &[CheckReport]) -> Vec<String> {
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        let signals = facts(&changes, |facts| {
            let mut config = facts.config.clone();
            config.config.gates = vec![Gate {
                name: "test".to_owned(),
                command: "cargo test".to_owned(),
                timeout: Duration::from_secs(1),
                on_fail: OnFail::Fail,
                exclusive: false,
                file: ConfigFile::Project,
            }];
            let checks = [EndedCheck {
                result: now,
                failure: None,
            }];
            detect(&Facts {
                config: &config,
                checks: &checks,
                earlier,
                ..*facts
            })
        });
        for signal in &signals {
            assert_eq!(signal.kind, SignalKind::ResultChanged);
            assert_eq!(
                signal.subject,
                Some(Subject::Check {
                    name: "test".to_owned()
                })
            );
        }
        signals.into_iter().map(|signal| signal.detail).collect()
    }

    fn same(run: u32, outcome: CheckOutcome) -> CheckReport {
        earlier(run, outcome, Some("cargo test"), "c0ffee", "e1")
    }

    #[test]
    fn a_changed_outcome_on_the_same_code_names_the_check_and_both_outcomes() {
        for (before, now, words) in [
            (
                CheckOutcome::Failed,
                CheckOutcome::Passed,
                "failed in run 1 and passed",
            ),
            (
                CheckOutcome::Passed,
                CheckOutcome::Failed,
                "passed in run 1 and failed",
            ),
            (
                CheckOutcome::TimedOut,
                CheckOutcome::Passed,
                "timed out in run 1 and passed",
            ),
            (
                CheckOutcome::Passed,
                CheckOutcome::TimedOut,
                "passed in run 1 and timed out",
            ),
        ] {
            assert_eq!(
                found(now, &[same(1, before)]),
                [format!(
                    "the check \"test\" {words} in this run, on the same commit"
                )]
            );
        }
    }

    #[test]
    fn the_same_outcome_is_no_signal() {
        assert_eq!(found(CheckOutcome::Passed, &[]), Vec::<String>::new());
        let earlier = [same(1, CheckOutcome::Passed)];
        assert_eq!(found(CheckOutcome::Passed, &earlier), Vec::<String>::new());
        // Failing and timing out are both not passing, but they differ.
        let earlier = [same(1, CheckOutcome::Failed)];
        assert_eq!(found(CheckOutcome::TimedOut, &earlier).len(), 1);
    }

    #[test]
    fn a_check_that_ran_out_of_time_differs_only_from_one_with_the_same_limit() {
        let limited = |outcome, secs| CheckResult {
            timeout: Some(Duration::from_secs(secs)),
            ..result("test", outcome, "c0ffee", "e1")
        };
        let before = |outcome, secs| CheckReport {
            result: limited(outcome, secs),
            ..same(1, outcome)
        };
        let (timed_out, passed) = (CheckOutcome::TimedOut, CheckOutcome::Passed);

        // More time is no second result of the same check, in either order.
        let more_time = found_with(limited(passed, 5400), &[before(timed_out, 2700)]);
        assert_eq!(more_time, Vec::<String>::new());
        let less_time = found_with(limited(timed_out, 2700), &[before(passed, 5400)]);
        assert_eq!(less_time, Vec::<String>::new());
        // With the same limit, or with one that was not recorded, it is.
        assert_eq!(
            found_with(limited(passed, 2700), &[before(timed_out, 2700)]).len(),
            1
        );
        let unknown = CheckReport {
            result: CheckResult {
                timeout: None,
                ..limited(timed_out, 2700)
            },
            ..same(1, timed_out)
        };
        assert_eq!(found_with(limited(passed, 5400), &[unknown]).len(), 1);
        // A limit does not matter if neither ran out of time.
        let failed = before(CheckOutcome::Failed, 2700);
        assert_eq!(found_with(limited(passed, 5400), &[failed]).len(), 1);
    }

    #[test]
    fn one_signal_names_the_latest_run_that_differs() {
        let earlier = [
            same(1, CheckOutcome::Failed),
            same(2, CheckOutcome::Passed),
            same(3, CheckOutcome::Failed),
            same(4, CheckOutcome::Passed),
        ];
        assert_eq!(
            found(CheckOutcome::Passed, &earlier),
            ["the check \"test\" failed in run 3 and passed in this run, on the same commit"]
        );
    }

    #[test]
    fn a_result_that_ran_on_other_code_does_not_count() {
        let failed = CheckOutcome::Failed;
        for other in [
            earlier(1, failed, Some("cargo test"), "c0ffe0", "e1"),
            earlier(1, failed, Some("cargo test"), "c0ffee", "e2"),
            earlier(1, failed, Some("cargo test --all"), "c0ffee", "e1"),
        ] {
            assert_eq!(found(CheckOutcome::Passed, &[other]), Vec::<String>::new());
        }
    }

    #[test]
    fn a_task_without_recorded_commands_is_compared_by_the_name() {
        let before = |name: &str| CheckReport {
            result: result(name, CheckOutcome::Failed, "c0ffee", "e1"),
            ..earlier(1, CheckOutcome::Failed, None, "c0ffee", "e1")
        };
        assert_eq!(found(CheckOutcome::Passed, &[before("test")]).len(), 1);
        assert_eq!(
            found(CheckOutcome::Passed, &[before("other")]),
            Vec::<String>::new()
        );
    }
}
