//! Deciding whether a task that no check failed can be trusted.
//!
//! Checks that pass do not show that a change is right. What speaks against it
//! is a [`Signal`]. A task without one is Passed, and a task with at least one is
//! Needs review, so that a person looks at it. A signal never makes a task
//! Failed.
//!
//! Apart from whether a change is right, it has a [`Risk`]: how much harm it does if
//! it is wrong. It is recorded for every task that no check failed, and only a
//! high one is a signal.
//!
//! Each kind of signal has a module with a detector, and [`DETECTORS`] lists
//! them. A detector uses only the [`Facts`] and does no I/O, so the same facts
//! always give the same signals. A new kind is a new module, a line in that
//! list, and a new [`SignalKind`](crate::event::SignalKind).

mod agent_unheard;
mod base_conflict;
mod earlier_changed;
pub(crate) mod event;
mod gate_not_passed;
mod high_risk;
mod no_gate;
mod note_left;
mod nothing_changed;
mod other_repository_changed;
mod protected_file_changed;
mod ref_changed;
mod result_changed;
pub(crate) mod risk;
mod test_focused;
mod test_weakened;
mod tests_not_compared;
#[cfg(test)]
mod weakening;

pub use no_gate::NOTHING_CHECKED;
use nook_test_reader::TestFile;
pub use risk::risk;

use crate::Error;
use crate::check::EarlierChecks;
use crate::config::{LoadedConfig, OnFail};
use crate::earlier::Earlier;
use crate::event::{
    AgentNote, AgentUnheard, CheckResult, DiffSummary, RefsChanged, Risk, Signal, SignalKind,
    SignalsFound, UpdateConflict,
};
use crate::reach::RepoChanged;
use crate::rust_tests::RustFile;
use crate::store::EventStore;
use crate::task::TaskId;
use crate::transition::Trigger;

/// What the signals of a task are found in.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// What the task changed compared to its base commit.
    pub changes: &'a DiffSummary,
    /// Every check, in the order they ran.
    pub checks: &'a [EndedCheck],
    /// The configuration that the task ran with.
    pub config: &'a LoadedConfig,
    /// The number of the run, counted from 1.
    pub run: u32,
    /// The risk of the changes, from [`risk`].
    pub risk: &'a Risk,
    /// The checks of the task that ended before the first one of `checks`.
    pub earlier: EarlierChecks<'a>,
    /// The tests of every changed Rust file.
    pub rust_files: &'a [RustFile],
    /// The tests of every changed file in another language that Nook compares.
    pub other_files: &'a [TestFile],
    /// Every ref and shared Git setting that changed while this run or an earlier
    /// one was active, oldest first.
    pub ref_changes: &'a [RefsChanged],
    /// The notes of this run and of earlier ones that no person has decided about yet,
    /// each with its run, oldest first.
    pub notes: &'a [(u32, AgentNote)],
    /// The runs whose agent never told Nook anything although its kind does, and that no
    /// person has decided about yet, oldest first.
    pub unheard: &'a [(u32, AgentUnheard)],
    /// The clones of other projects that changed while an agent could read them, or of which that
    /// is not known, and that no person has decided about yet, each with its run, oldest first.
    pub others_changed: &'a [(u32, RepoChanged)],
    /// The earlier tasks whose changes the task has, as they are now.
    pub started_from: &'a [Earlier],
    /// The conflict that kept the last changes of the base branch out of the commit, if there was
    /// one.
    pub base_conflict: Option<&'a UpdateConflict>,
    /// Whether the agent was asked before these checks to solve a conflict with the base branch.
    pub asked_to_solve: bool,
}

/// A check that has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedCheck {
    /// The recorded result.
    pub result: CheckResult,
    /// How the check failed, such as `exited with code 1`, or `None` if it
    /// passed.
    pub failure: Option<String>,
}

impl EndedCheck {
    /// The name of the check and how it failed, or `None` if it passed or if
    /// that does not lead to `on_fail`.
    pub(crate) fn failure_with(&self, on_fail: OnFail) -> Option<String> {
        let failure = self.failure.as_ref()?;
        (self.result.on_fail == on_fail).then(|| format!("{:?} {failure}", self.result.name))
    }
}

/// Finds the signals of one kind.
type Detector = fn(&Facts<'_>) -> Vec<Signal>;

const DETECTORS: &[Detector] = &[
    nothing_changed::detect,
    no_gate::detect,
    gate_not_passed::detect,
    protected_file_changed::detect,
    high_risk::detect,
    result_changed::detect,
    test_weakened::detect,
    test_focused::detect,
    tests_not_compared::detect,
    ref_changed::detect,
    note_left::detect,
    agent_unheard::detect,
    earlier_changed::detect,
    base_conflict::detect,
    other_repository_changed::detect,
];

/// Every signal in `facts`, in the order of [`Signal`].
#[must_use]
pub fn signals(facts: &Facts<'_>) -> Vec<Signal> {
    run(DETECTORS, facts)
}

/// Whether something in `facts` is a signal whatever the gates say: a changed file or ref, a high risk,
/// a note, or a changed clone. The checks and the tests in `facts` do not count.
pub(crate) fn needs_look_anyway(facts: &Facts<'_>) -> bool {
    let detectors: [Detector; 5] = [
        protected_file_changed::detect,
        high_risk::detect,
        ref_changed::detect,
        note_left::detect,
        other_repository_changed::detect,
    ];
    !run(&detectors, facts).is_empty()
}

fn run(detectors: &[Detector], facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals: Vec<Signal> = detectors.iter().flat_map(|detect| detect(facts)).collect();
    signals.sort();
    // A client finds a signal by its content. Two agents of one run can leave the same clone in the
    // same way.
    signals.dedup();
    signals
}

/// Records `risk`, and `signals` as one event if there are any, and returns how
/// the task `id`, which no check failed, ends and why.
///
/// # Errors
///
/// Returns the errors of [`EventStore::record_risk`].
pub(crate) fn judge(
    store: &mut EventStore,
    id: TaskId,
    risk: Risk,
    signals: Vec<Signal>,
) -> Result<(Trigger, String), Error> {
    store.record_risk(id, risk)?;
    if signals.is_empty() {
        return Ok((Trigger::ChecksPassed, "every check passed".to_owned()));
    }
    let details: Vec<&str> = signals.iter().map(|signal| &*signal.detail).collect();
    let details = details.join(", ");
    let every_check_passed = signals.iter().all(|signal| match signal.kind {
        SignalKind::NothingChanged
        | SignalKind::ProtectedFileChanged
        | SignalKind::HighRisk
        | SignalKind::ResultChanged
        | SignalKind::TestWeakened
        | SignalKind::TestFocused
        | SignalKind::TestsNotCompared
        | SignalKind::RefChanged
        | SignalKind::NoteLeft
        | SignalKind::AgentUnheard
        | SignalKind::EarlierTaskChanged
        | SignalKind::BaseConflict
        | SignalKind::OtherRepositoryChanged => true,
        SignalKind::NoGate | SignalKind::GateNotPassed => false,
    });
    let reason = if every_check_passed {
        format!("every check passed, but {details}")
    } else {
        details
    };
    store.record_signals(id, SignalsFound { signals })?;
    Ok((Trigger::SignalsFound, reason))
}

#[cfg(test)]
mod tests;
