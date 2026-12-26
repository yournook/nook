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
mod earlier_changed;
pub(crate) mod event;
mod gate_not_passed;
mod high_risk;
mod no_gate;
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

pub use no_gate::NOTHING_CHECKED;
use nook_test_reader::TestFile;
pub use risk::risk;

use crate::Error;
use crate::check::EarlierChecks;
use crate::config::{LoadedConfig, OnFail};
use crate::earlier::Earlier;
use crate::event::{
    AgentNote, AgentUnheard, CheckResult, DiffSummary, RefsChanged, Risk, Signal, SignalKind,
    SignalsFound,
};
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
    /// The earlier tasks whose changes the task has, as they are now.
    pub started_from: &'a [Earlier],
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
];

/// Every signal in `facts`, in the order of [`Signal`].
#[must_use]
pub fn signals(facts: &Facts<'_>) -> Vec<Signal> {
    run(DETECTORS, facts)
}

fn run(detectors: &[Detector], facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals: Vec<Signal> = detectors.iter().flat_map(|detect| detect(facts)).collect();
    signals.sort();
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
        | SignalKind::EarlierTaskChanged => true,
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
mod tests {
    use std::collections::BTreeMap;
    use std::num::NonZeroUsize;
    use std::path::PathBuf;
    use std::time::Duration;

    use nook_test_support::TempHome;

    use super::{Detector, Facts, judge, run};
    use crate::check::EarlierChecks;
    use crate::config::{
        Config, IssueLabels, IssueWriting, LoadedConfig, RetryRule, RiskLevel, Worktree,
    };
    use crate::event::{
        DiffSummary, Event, Risk, Signal, SignalKind, SignalsFound, Subject, TaskCreated,
    };
    use crate::paths::NookDir;
    use crate::store::EventStore;
    use crate::transition::Trigger;

    /// What `find` returns for a task that made `changes` and has nothing else.
    pub(super) fn facts<T>(changes: &DiffSummary, find: impl FnOnce(&Facts<'_>) -> T) -> T {
        let config = LoadedConfig {
            config: Config {
                max_parallel: NonZeroUsize::MIN,
                max_parallel_total: None,
                max_in_review: None,
                min_free_disk: 0,
                wait_for_memory: true,
                agents: Vec::new(),
                gates: Vec::new(),
                protect: Vec::new(),
                forbid: nook_shell::Rules::default(),
                risk: Vec::new(),
                auto_pull_request: true,
                issue_labels: IssueLabels::default(),
                issue_agent: None,
                reads_issues: false,
                retry: RetryRule::default(),
                issue_writing: IssueWriting::Off,
                worktree: Worktree {
                    base: None,
                    setup: None,
                    setup_timeout: Duration::ZERO,
                    copy: Vec::new(),
                    shared: Vec::new(),
                },
                teardown: None,
                reclaim: Vec::new(),
                env: BTreeMap::new(),
            },
            branch: "main".to_owned(),
            config_commit: "c0f1".to_owned(),
        };
        find(&Facts {
            changes,
            checks: &[],
            config: &config,
            run: 1,
            risk: &low(),
            earlier: EarlierChecks::default(),
            rust_files: &[],
            other_files: &[],
            ref_changes: &[],
            notes: &[],
            unheard: &[],
            started_from: &[],
        })
    }

    fn low() -> Risk {
        Risk {
            level: RiskLevel::Low,
            rules: Vec::new(),
        }
    }

    /// What [`judge`] returns for a low risk and `signals`, and the events it
    /// records.
    fn judged(signals: Vec<Signal>) -> ((Trigger, String), Vec<Event>) {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let created = TaskCreated::new(
            Trigger::Run,
            "nook/1".to_owned(),
            PathBuf::from("/w"),
            "run".to_owned(),
        );
        let id = store.create_task(|_| created.unwrap()).unwrap().id;
        let end = judge(&mut store, id, low(), signals).unwrap();
        let events = store.events(id).unwrap().into_iter().skip(1);
        (end, events.map(|recorded| recorded.event).collect())
    }

    fn in_line(line: u32) -> Signal {
        Signal {
            kind: SignalKind::NothingChanged,
            subject: Some(Subject::File {
                path: "a.rs".to_owned(),
                line: Some(line),
            }),
            detail: format!("line {line}"),
        }
    }

    #[test]
    fn two_signals_are_recorded_as_one_event_in_a_fixed_order() {
        let ninth: Detector = |_| vec![in_line(9)];
        let tenth: Detector = |_| vec![in_line(10)];
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        for detectors in [[ninth, tenth], [tenth, ninth]] {
            let (end, events) = judged(facts(&changes, |facts| run(&detectors, facts)));

            let reason = "every check passed, but line 9, line 10".to_owned();
            assert_eq!(end, (Trigger::SignalsFound, reason));
            let signals = vec![in_line(9), in_line(10)];
            let found = Event::SignalsFound(SignalsFound { signals });
            assert_eq!(events, [Event::RiskJudged(low()), found]);
        }
    }

    #[test]
    fn the_reason_does_not_say_that_checks_passed_if_one_did_not() {
        let ((trigger, reason), _) = judged(vec![Signal {
            kind: SignalKind::GateNotPassed,
            subject: None,
            detail: "the gate \"mutants\" exited with code 2".to_owned(),
        }]);

        assert_eq!(trigger, Trigger::SignalsFound);
        assert_eq!(reason, "the gate \"mutants\" exited with code 2");
    }

    #[test]
    fn the_reason_does_not_say_that_checks_passed_if_there_was_no_gate() {
        let signal = |kind, detail: &str| Signal {
            kind,
            subject: None,
            detail: detail.to_owned(),
        };
        let ((trigger, reason), _) = judged(vec![
            signal(SignalKind::NothingChanged, "nothing changed"),
            signal(SignalKind::NoGate, "nothing was checked"),
        ]);

        assert_eq!(trigger, Trigger::SignalsFound);
        assert_eq!(reason, "nothing changed, nothing was checked");
    }

    #[test]
    fn without_a_signal_the_task_passes_and_only_the_risk_is_recorded() {
        let (end, events) = judged(Vec::new());

        assert_eq!(
            end,
            (Trigger::ChecksPassed, "every check passed".to_owned())
        );
        assert_eq!(events, [Event::RiskJudged(low())]);
    }
}
