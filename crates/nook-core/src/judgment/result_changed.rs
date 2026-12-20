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

use super::{EarlierCheck, EndedCheck, Facts};
use crate::event::{CheckOutcome, Signal, SignalKind, Subject};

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
    let same_code = |earlier: &&EarlierCheck| {
        let same_check = match &earlier.command {
            Some(earlier) => Some(earlier.as_str()) == command,
            None => earlier.result.name == result.name,
        };
        same_check
            && earlier.result.commit == result.commit
            && earlier.result.env_hash == result.env_hash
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
    use super::super::{EarlierCheck, EndedCheck, Facts};
    use super::detect;
    use crate::config::{ConfigFile, Gate, OnFail};
    use crate::event::{CheckOutcome, CheckResult, DiffSummary, SignalKind, Subject};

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
        }
    }

    fn earlier(
        run: u32,
        outcome: CheckOutcome,
        command: Option<&str>,
        commit: &str,
        env_hash: &str,
    ) -> EarlierCheck {
        EarlierCheck {
            run,
            result: result("test", outcome, commit, env_hash),
            command: command.map(str::to_owned),
        }
    }

    /// The details found for a check "test" that `now` ended, with a gate that
    /// runs `cargo test`, after the `earlier` ones.
    fn found(now: CheckOutcome, earlier: &[EarlierCheck]) -> Vec<String> {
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
                result: result("test", now, "c0ffee", "e1"),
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

    fn same(run: u32, outcome: CheckOutcome) -> EarlierCheck {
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
        let before = |name: &str| EarlierCheck {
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
