//! What agents did, and what Nook refused.

use nook_protocol::event::OperationRefused;
use nook_protocol::operation::log::{Line, LoggedOperation};
use nook_protocol::operation::{Answer, Operation, Refusal};
use nook_protocol::status::{AgentReport, Operations, OperationsLog, OperationsSource};

use super::*;
use crate::details::operations::rows;
use crate::theme::Scheme;

pub(crate) fn command(command: &str) -> Operation {
    Operation::Command {
        command: command.to_owned(),
    }
}

/// What the rule against `git push` says to `line`.
pub(crate) fn refusal(line: &str) -> Refusal {
    Refusal {
        reason: format!(
            "Nothing of this ran, because the rule \"git push\" of Nook forbids `{line}`. It \
             leaves the machine before the checks."
        ),
        instead: "Commit your work. Nook pushes the branch after the checks passed.".to_owned(),
    }
}

/// The line of a file with operations for the one with this `number`.
pub(crate) fn logged(number: usize, operation: Operation, answer: Answer) -> String {
    let line = Line::Operation(LoggedOperation {
        run: 1,
        number,
        at: now(),
        call: None,
        operation,
        answer,
        end: None,
    });
    serde_json::to_string(&line).unwrap() + "\n"
}

/// A run whose agent told Nook about `total` operations, of which Nook refused these
/// commands.
pub(crate) fn heard_run(run: u32, total: usize, refused: &[&str]) -> AgentReport {
    let last_refused = refused.iter().map(|line| OperationRefused {
        operation: command(line),
        refusal: refusal(line),
    });
    AgentReport {
        operations: Operations {
            source: OperationsSource::Hook,
            refused: u32::try_from(refused.len()).unwrap(),
            last_refused: last_refused.collect(),
            log: Some(OperationsLog {
                file: format!("/logs/run-{run}/agent.operations").into(),
                total,
                is_cut: false,
            }),
        },
        ..agent_run(run, "claude", "Fix it", "Fix it")
    }
}

/// A run whose operations Nook does not know because of `source`.
pub(crate) fn unknown_run(run: u32, source: OperationsSource) -> AgentReport {
    AgentReport {
        operations: Operations {
            source,
            ..Operations::default()
        },
        ..agent_run(run, "claude", "Fix it", "Fix it")
    }
}

/// `count` operations of each kind in turn. Every seventh is a push that Nook refused.
pub(crate) fn many_operations(count: usize) -> String {
    let line = |number: usize| {
        let path = format!("src/part_{number}.rs");
        let operation = match number % 7 {
            0 => {
                let push = "git push origin HEAD";
                return logged(number, command(push), Answer::Refuse(refusal(push)));
            }
            1 => Operation::Read { path },
            2 => Operation::Edit { paths: vec![path] },
            3 => command("cargo test --workspace 2>&1 | tail -40"),
            4 => Operation::Web {
                target: "https://docs.rs/tracing".to_owned(),
            },
            5 => Operation::Subagent {
                description: "Find every use of the old logger".to_owned(),
            },
            _ => Operation::Skill {
                name: "write-tests".to_owned(),
            },
        };
        logged(number, operation, Answer::Allow)
    };
    (1..=count).map(line).collect()
}

/// Opens the details of `overview`, whose agent had these `runs`.
pub(crate) fn open_runs(
    scheme: Scheme,
    size: (u16, u16),
    overview: &Task,
    runs: Vec<AgentReport>,
) -> App {
    let mut app = app(scheme, vec![overview.clone()]);
    render(&mut app, size.0, size.1);
    open(&mut app, asked_in(results(overview), runs), &named);
    app
}

/// Opens what is seldom needed, whose first item is chosen then.
pub(crate) fn open_more(app: &mut App) {
    press_keys(app, "G");
    assert_eq!(chosen_title(app), "more");
    press_keys(app, "\n");
}

fn chosen_title(app: &App) -> String {
    let details = app.details.as_ref().expect("the details are open");
    details.current().unwrap().title.clone()
}

/// Chooses the item with this `title` by going down to it, also into what is seldom needed.
pub(crate) fn go_down_to(app: &mut App, title: &str) {
    while chosen_title(app) != title {
        let at = |app: &App| app.details.as_ref().unwrap().at();
        let before = at(app);
        if chosen_title(app) == "more" {
            press_keys(app, "\n");
        } else {
            press_keys(app, "j");
            assert!(at(app) > before, "there is no {title:?}");
        }
    }
}

/// Does what the reader does for the chosen list, whose file has these `lines`.
pub(crate) fn answer_with(app: &mut App, lines: &str) {
    answer(app, &|_| {
        let rows = rows(lines.as_bytes());
        [String::from_utf8(rows).unwrap(), String::new()]
    });
}

/// The details of a task that ran twice, by the name of the picture: what Nook refused, the
/// list of a run, the list of an agent that works, and an agent without a kind.
pub(crate) fn operations_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let details = |state, runs, title: &str| {
        let reason = if state == TaskState::Running {
            "setup finished"
        } else {
            "agent: exit code 1"
        };
        let overview = task(11, state, reason, 300);
        let mut app = open_runs(scheme, size, &overview, runs);
        go_down_to(&mut app, title);
        answer_with(&mut app, &many_operations(60));
        app
    };
    let two = || {
        vec![
            heard_run(1, 12, &["git push"]),
            heard_run(2, 60, &["git push origin HEAD", "git push --force"]),
        ]
    };
    let ended = TaskState::Error;
    vec![
        (
            "details-operations-refused",
            details(ended, two(), "refused by Nook  run 2"),
        ),
        (
            "details-operations",
            details(ended, two(), "every operation  run 2"),
        ),
        (
            "details-operations-grow",
            details(
                TaskState::Running,
                vec![heard_run(1, 60, &[])],
                "every operation",
            ),
        ),
        (
            "details-operations-unknown",
            details(
                ended,
                vec![unknown_run(1, OperationsSource::NoKind)],
                "not known, it has no kind",
            ),
        ),
    ]
}

#[test]
fn the_operations_of_an_agent_are_in_the_details() {
    crate::golden::golden_screens(operations_screens);
}
