//! Tasks that need a person, with why they do and what helps as the core says it.

use std::sync::LazyLock;

use nook_core::cause::{Action, ActionKind, Cause, CauseKind, NeedsYou, Place};
use nook_core::event::{CheckOutcome, SignalKind};
use nook_core::protocol::{Response, TaskNotClosed};
use nook_core::pull_request::PullRequestState;
use nook_core::status::TaskDetails;
use nook_core::task::{NotClosed, Task, TaskState};
use nook_core::usage::LimitKind;

use super::*;
use crate::app::{App, Update};
use crate::theme::Scheme;
use crate::then::By;

/// A way in which a task comes to a person.
pub(crate) struct Way {
    pub(crate) task: Task,
    pub(crate) details: TaskDetails,
    /// That Nook cannot close it although it was merged, which has a message of its own.
    not_closed: Option<TaskNotClosed>,
}

impl Way {
    pub(crate) fn needs_you(&self) -> &NeedsYou {
        self.details.task.needs_you.as_deref().unwrap()
    }
}

/// Every way that the core knows, from a file that a test of the core writes.
pub(crate) fn ways() -> &'static [Way] {
    static WAYS: LazyLock<Vec<Way>> = LazyLock::new(|| {
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../nook-core/tests/golden/ways.jsonl"
        );
        let text = std::fs::read_to_string(file).unwrap();
        let ways = serde_json::Deserializer::from_str(&text).into_iter::<serde_json::Value>();
        let ways = ways.map(|way| {
            let mut way = way.unwrap();
            Way {
                task: serde_json::from_value(way["task"].take()).unwrap(),
                details: serde_json::from_value(way["details"].take()).unwrap(),
                not_closed: serde_json::from_value(way["not_closed"].take()).unwrap(),
            }
        });
        // One that needs nobody is among them too.
        ways.filter(|way| way.details.task.needs_you.is_some())
            .collect()
    });
    &WAYS
}

/// Gives `details` why `overview` needs a person and what helps, as the core says it for a task
/// with the same causes, unless they say it already.
pub(crate) fn with_needs(overview: &Task, details: &mut TaskDetails) {
    let mut causes = overview.causes();
    if causes.is_empty() || details.task.needs_you.is_some() {
        return;
    }
    let mut actions: Vec<Action> = Vec::new();
    for cause in &mut causes {
        cause.kind = known(cause.kind, details);
        cause.look_at = places(cause.kind, details);
        let is_it = |it: &&Cause| it.kind == cause.kind;
        // The best one has it as its first cause, runs CI again first if this one does, has no
        // gate that needs more time, and has the most that this one accepts.
        let alike = ways().iter().filter_map(|way| {
            let like_it = way.needs_you().causes.iter().find(is_it)?;
            let is_first = way.needs_you().causes[0].kind == cause.kind;
            let runs_ci = way.task.runs_ci_again_first() == overview.runs_ci_again_first();
            let actions = &way.needs_you().actions;
            let is_slow = actions.iter().any(|it| it.kind == ActionKind::MoreTime);
            let by = actions.iter().map(|it| By::of(it.kind));
            let accepted = by.filter(|by| *by != By::Hand && by.now(overview, None).is_some());
            let most = std::cmp::Reverse(accepted.count());
            // The same keeps both from being closed.
            let fails = matches!(overview.not_closed, Some(NotClosed::Fails(_)));
            let other_fails = way.not_closed.as_ref().is_some_and(|it| !it.by_merge);
            let is_same = fails == other_fails && way.task.state == overview.state;
            // What a fix does is said for all causes together.
            let others = way.needs_you().causes.len();
            let rank = (!is_first, !runs_ci, is_slow, !is_same, most, others);
            Some((rank, way, like_it.text.clone()))
        });
        let (_, way, text) = { alike.min_by_key(|(rank, ..)| *rank) }.expect("a way with it");
        cause.text = text;
        for action in &way.needs_you().actions {
            let is_there = actions.iter().any(|it| it.kind == action.kind);
            if !is_there && By::of(action.kind).now(overview, None).is_some() {
                let id = overview.id.to_string();
                let words = |command: &String| {
                    let words = command.split(' ');
                    let words = words.map(|word| if word == "1" { &id } else { word });
                    words.collect::<Vec<_>>().join(" ")
                };
                actions.push(Action {
                    command: action.command.as_ref().map(words),
                    ..action.clone()
                });
            }
        }
    }
    actions.sort_by_key(|action| action.kind == ActionKind::Drop);
    let mut goes_on = true;
    for (at, action) in actions.iter_mut().enumerate() {
        goes_on &= at == 0 || matches!(action.kind, ActionKind::Approve | ActionKind::Reject);
        action.goes_on = goes_on;
    }
    details.task.needs_you = Some(Box::new(NeedsYou { causes, actions }));
}

/// What only the details say about a cause.
fn known(kind: CauseKind, details: &TaskDetails) -> CauseKind {
    let has = |kind| details.signals.iter().any(|signal| signal.kind == kind);
    let ran_out = |check: &CheckReport| check.result.outcome == CheckOutcome::TimedOut;
    match kind {
        CauseKind::Review if has(SignalKind::ResultChanged) => CauseKind::ResultChanged,
        CauseKind::Review if has(SignalKind::NothingChanged) => CauseKind::NothingChanged,
        CauseKind::Review if has(SignalKind::NoteLeft) && details.signals.len() == 1 => {
            CauseKind::NoteLeft
        }
        CauseKind::GateFailed if details.checks.iter().any(ran_out) => CauseKind::GateTimedOut,
        kind => kind,
    }
}

fn places(kind: CauseKind, details: &TaskDetails) -> Vec<Place> {
    let log = |log: &StepLog| Place::Log {
        name: log.name.clone(),
        run: Some(log.run),
        files: vec![log.stdout.clone(), log.stderr.clone()],
    };
    let page = { details.pull_request.iter() }.map(|open| Place::Page {
        url: open.url.clone(),
    });
    match kind {
        CauseKind::GateFailed | CauseKind::GateTimedOut => {
            let failed = { details.checks.iter() }
                .filter(|check| check.result.outcome != CheckOutcome::Passed);
            let logs = failed.filter_map(|it| details.logs.iter().find(|log| log.step == it.step));
            logs.map(log).collect()
        }
        CauseKind::Rejected => vec![Place::Diff],
        CauseKind::NotClosed => {
            let path = details.worktree.clone();
            [Place::Worktree { path }].into_iter().chain(page).collect()
        }
        _ if details.task.state == TaskState::Passed => page.collect(),
        _ if details.task.state == TaskState::Error => {
            details.logs.last().map(log).into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// The details of `overview` with these results, after they were read.
pub(crate) fn details_of(scheme: Scheme, overview: Task, results: Results) -> App {
    let mut app = app(scheme, vec![overview]);
    open(&mut app, results, &named);
    app
}

/// The details of a way.
pub(crate) fn details_of_way(way: &Way) -> App {
    let results = Results {
        details: Box::new(way.details.clone()),
        commits: Ok(Vec::new()),
        running_gate: None,
    };
    let mut app = app(Scheme::Dark, vec![way.task.clone()]);
    let tasks = way.not_closed.iter().cloned().collect();
    from_daemon(
        &mut app,
        Update::Message(Response::TasksNotClosed { tasks }),
    );
    open(&mut app, results, &named);
    app
}

/// The task of the design with its six reasons.
pub(crate) fn six_reasons(scheme: Scheme) -> App {
    let (tasks, results) = like_the_design();
    let id = results.details.task.id;
    let mut app = app(scheme, tasks);
    app.spaces.shown_mut().select(id);
    open(&mut app, results, &text_like_the_design);
    app
}

/// Goes through every reason with `enter`, and answers what is read for each.
pub(crate) fn look_at_all(app: &mut App, size: (u16, u16)) {
    press_keys(app, "l");
    for _ in 0..6 {
        render(app, size.0, size.1);
        press_keys(app, "\n");
        app.settle_details();
        answer(app, &text_like_the_design);
        app.settle_details();
    }
}

fn failed_gate(scheme: Scheme) -> App {
    let overview = task(17, TaskState::Failed, "test: exit code 101", 25 * 60);
    let files = [("src/export.rs", Some((48, 3)))];
    let results = changed(results(&overview), &["Export the customer list"], &files);
    let results = checked(results, "lint", 0, OnFail::Fail);
    details_of(
        scheme,
        overview,
        checked(results, "test", 101, OnFail::Fail),
    )
}

fn at_a_limit(scheme: Scheme) -> App {
    let overview = at_limit(15, LimitKind::FiveHours, Duration::from_hours(2));
    let results = results(&overview);
    details_of(scheme, overview, results)
}

pub(crate) fn not_closed(scheme: Scheme) -> App {
    let why = "the worktree has changes that nobody committed: notes.txt";
    let overview = with_status(12, in_state(github(), PullRequestState::Merged), 60);
    let (state_event, results) = (overview.state_event, results(&overview));
    let mut app = app(scheme, vec![overview]);
    tell_not_closed(&mut app, state_event, &[(12, Some(why))]);
    open(&mut app, results, &named);
    app
}

pub(crate) fn look_at_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let mut all_seen = six_reasons(scheme);
    look_at_all(&mut all_seen, size);
    vec![
        ("look-at-some-seen", six_reasons(scheme)),
        ("look-at-all-seen", all_seen),
        ("look-at-failed-gate", failed_gate(scheme)),
        ("look-at-limit", at_a_limit(scheme)),
        ("look-at-not-closed", not_closed(scheme)),
    ]
}

#[test]
fn what_to_look_at_and_what_then_is_in_the_details() {
    crate::golden::golden_screens(look_at_screens);
    // One row less has no row of buttons.
    let sizes = [(120, 25), (120, 26), (80, 25), (80, 26)];
    crate::golden::golden_of("look-at-some-seen", &sizes, |_| six_reasons(Scheme::Dark));
}

/// The board behind the open details of `app`, which has what was read for them.
pub(crate) fn behind_the_details(mut app: App) -> App {
    press_keys(&mut app, "q");
    app.settle_details();
    app
}

/// The board with the task `overview` alone, after an answer about it.
pub(crate) fn answered(scheme: Scheme, overview: Task, results: Results) -> App {
    let mut app = app(scheme, vec![overview]);
    app.settle_details();
    give_results(&mut app, results);
    app
}
