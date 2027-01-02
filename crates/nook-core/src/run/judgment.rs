//! Checks that pass do not show that a change is right. What speaks against it is a [`Signal`],
//! which never makes a task Failed, but lets a person look at it. The [`Risk`] is how much harm a
//! change does if it is wrong.
//!
//! A detector in [`DETECTORS`] uses only the [`Facts`] and does no I/O, so the same facts always
//! give the same signals.

use nook_protocol::event::{
    AgentNote, AgentUnheard, CheckResult, DiffSummary, RefsChanged, Risk, Signal, SignalsFound,
    UpdateConflict,
};
use nook_protocol::judgment::reason_of;
use nook_test_reader::TestFile;

use crate::Error;
use crate::records::config::{LoadedConfig, OnFail};
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::records::task::earlier_checks::EarlierChecks;
use crate::records::transition::Trigger;
use crate::run::earlier::Earlier;
use crate::run::rust_tests::RustFile;

pub use risk::risk;

mod agent_unheard;
mod base_conflict;
mod earlier_changed;
pub(crate) mod event;
mod gate_not_passed;
mod high_risk;
mod no_gate;
mod no_test_ran;
mod note_left;
mod nothing_changed;
mod protected_file_changed;
mod ref_changed;
mod result_changed;
pub(crate) mod risk;
mod test_focused;
mod test_weakened;
mod tests_not_compared;
#[cfg(test)]
mod weakening;
pub(crate) mod work_unfinished;

#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    pub changes: &'a DiffSummary,
    pub checks: &'a [EndedCheck],
    pub config: &'a LoadedConfig,
    /// Counted from 1.
    pub run: u32,
    pub risk: &'a Risk,
    pub earlier: EarlierChecks<'a>,
    pub rust_files: &'a [RustFile],
    /// The tests of every changed file in another language that nook compares.
    pub other_files: &'a [TestFile],
    /// Of this run and of earlier ones, oldest first.
    pub ref_changes: &'a [RefsChanged],
    /// The notes that no person has decided about yet, each with its run, oldest first.
    pub notes: &'a [(u32, AgentNote)],
    /// The runs whose agent told nook nothing and that no person has decided about yet, oldest
    /// first.
    pub unheard: &'a [(u32, AgentUnheard)],
    /// See [`History::unfinished`](crate::records::task::history::History::unfinished).
    pub unfinished: Option<u32>,
    pub started_from: &'a [Earlier],
    /// The conflict that kept the last changes of the base branch out of the commit.
    pub base_conflict: Option<&'a UpdateConflict>,
    /// Whether the agent was asked before these checks to solve a conflict with the base branch.
    pub asked_to_solve: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedCheck {
    pub result: CheckResult,
    /// `None` if the check passed.
    pub failure: Option<String>,
}

impl EndedCheck {
    /// `None` if the check passed, or if its failure does not lead to `on_fail`.
    pub(crate) fn failure_with(&self, on_fail: OnFail) -> Option<String> {
        let failure = self.failure.as_ref()?;
        (self.result.on_fail == on_fail).then(|| format!("{:?} {failure}", self.result.name))
    }
}

type Detector = fn(&Facts<'_>) -> Vec<Signal>;

const DETECTORS: &[Detector] = &[
    nothing_changed::detect,
    no_gate::detect,
    gate_not_passed::detect,
    no_test_ran::detect,
    protected_file_changed::detect,
    high_risk::detect,
    result_changed::detect,
    test_weakened::detect,
    test_focused::detect,
    tests_not_compared::detect,
    ref_changed::detect,
    note_left::detect,
    agent_unheard::detect,
    work_unfinished::detect,
    earlier_changed::detect,
    base_conflict::detect,
];

/// In the order of [`Signal`].
#[must_use]
pub fn signals(facts: &Facts<'_>) -> Vec<Signal> {
    run(DETECTORS, facts)
}

fn run(detectors: &[Detector], facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals: Vec<Signal> = detectors.iter().flat_map(|detect| detect(facts)).collect();
    signals.sort();
    // A client finds a signal by its content, so two must not be the same.
    signals.dedup();
    signals
}

/// Returns how the task, which no check failed, ends and why. `is_approved` is whether a person has
/// accepted the same signals before only the base branch was brought in.
pub(crate) fn judge(
    store: &mut EventStore,
    id: TaskId,
    risk: Risk,
    signals: Vec<Signal>,
    is_approved: bool,
) -> Result<(Trigger, String), Error> {
    store.record_risk(id, risk)?;
    if signals.is_empty() {
        return Ok((Trigger::ChecksPassed, "every check passed".to_owned()));
    }
    let reason = reason_of(&signals);
    store.record_signals(id, SignalsFound { signals })?;
    if is_approved {
        let reason = "every check passed, and a person approved the same changes before";
        return Ok((Trigger::ChecksPassed, reason.to_owned()));
    }
    Ok((Trigger::SignalsFound, reason))
}

#[cfg(test)]
mod tests;
