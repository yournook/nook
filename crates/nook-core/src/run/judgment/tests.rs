use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::time::Duration;

use nook_protocol::event::{
    DiffSummary, Event, Risk, Signal, SignalKind, SignalsFound, Subject, TaskCreated,
};
use nook_test_support::TempHome;

use super::{Detector, Facts, judge, run};
use crate::records::config::{
    Config, IssueLabels, IssueWriting, LoadedConfig, RetryRule, RiskLevel, Worktree,
};
use crate::records::store::EventStore;
use crate::records::task::earlier_checks::EarlierChecks;
use crate::records::transition::Trigger;
use crate::system::paths::NookDir;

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
            take_in_base: true,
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
        base_conflict: None,
        asked_to_solve: false,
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
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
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
