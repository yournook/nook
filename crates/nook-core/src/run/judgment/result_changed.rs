//! A check had another outcome in an earlier run of the same code.
//!
//! Running checks again until they pass would hide a flaky test, so a result
//! that changes on the same commit needs a person. An earlier result counts if
//! it ran on the same commit, with the same command and the same environment.
//! The name of the gate does not count, so that renaming a gate does not hide
//! a check that changes its result. The commit that `nook.toml` was read from
//! does not count either: a moving base branch does not make a flaky check
//! reliable.
//!
//! If the daemon stops during the checks and the next one runs them again, the results from
//! before count here too, although they say nothing else about the task. Only the last one that
//! ended before does not if a signal killed it: whatever took the daemon down can have sent that.
//!
//! That a check ran out of time is another outcome only if the same check also finished on the same
//! code within the same limit, from scratch: it did not go on from the files of a stopped one.
//! Otherwise it may just need longer, so giving a slow check more time does not make it flaky, and
//! neither does letting it do the rest of its work. Whichever run finished so shows it. If the
//! first one did, the second ran out of time, and the third went on from there and passed, a person
//! has to look at the second.
//!
//! A result that a run took over from the run before is compared like one that ran, so that going
//! on does not hide a change that the run before found.

use nook_protocol::event::{CheckOutcome, CheckResult, Signal, SignalKind, Subject};

use super::{EndedCheck, Facts};
use crate::records::status::CheckReport;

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
    let same_code = |earlier: &CheckReport| {
        earlier.command.as_deref() == command
            && earlier.result.commit == result.commit
            && earlier.result.env_hash == result.env_hash
    };
    // Whether `it` says something about the code. One that ran out of time does only if the limit
    // was enough for all of the work in another run.
    let counts = |it: &CheckResult| {
        let is_enough = |other: &CheckResult| {
            other.outcome != CheckOutcome::TimedOut && !other.went_on && other.timeout == it.timeout
        };
        let was_enough = |earlier: &CheckReport| same_code(earlier) && is_enough(&earlier.result);
        it.outcome != CheckOutcome::TimedOut
            || is_enough(result)
            || facts.earlier.last_result(was_enough).is_some()
    };
    let changed = facts.earlier.last_result(|earlier| {
        same_code(earlier)
            && earlier.result.outcome != result.outcome
            && counts(&earlier.result)
            && counts(result)
    })?;
    let (before, now) = (words(changed.result.outcome), words(result.outcome));
    let both = if changed.run == facts.run {
        format!("{before} before the daemon stopped and {now} after it")
    } else {
        format!("{before} in run {} and {now} in this run", changed.run)
    };
    Some(Signal {
        kind: SignalKind::ResultChanged,
        subject: Some(Subject::Check {
            name: result.name.clone(),
        }),
        detail: format!("the check {:?} {both}, on the same commit", result.name),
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
mod tests;
