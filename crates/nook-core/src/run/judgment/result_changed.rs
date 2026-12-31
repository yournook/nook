//! Running checks again until they pass would hide a flaky test. An earlier result counts if it ran
//! on the same commit, with the same command and the same environment. The name of the gate and the
//! commit of `nook.toml` do not count, so that neither hides a flaky check.
//!
//! The results from before a stop of the daemon count here too. Only the last one that ended before
//! does not if a signal killed it: whatever took the daemon down can have sent that.
//!
//! That a check ran out of time is another outcome only if the same check also finished on the same
//! code within the same limit, from scratch: it did not go on from the files of a stopped one.
//! Otherwise it may just need longer. Whichever run finished so shows it.
//!
//! A result that a run took over is compared like one that ran, so that going on does not hide a
//! change that the run before found.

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
    // A check that ran out of time says something about the code only if the limit was enough for
    // all of the work in another run.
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
