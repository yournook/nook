//! The gates of a task, and the steps before and after them.

use nook_protocol::event::{CheckOutcome, WaitsFor};
use nook_protocol::limit;
use nook_protocol::status::{CheckReport, StepLog, TaskDetails, UnfinishedCheck, UnfinishedState};

use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::motion::Mark;
use crate::reader::{Results, Source};
use crate::text::sentence;

/// The gates of one run of the task, if any is known.
pub(super) fn gates(results: &Results, run: u32) -> Option<Section> {
    let details = &results.details;
    let running = results.running_gate.as_ref();
    let checks = || details.checks.iter().filter(|check| check.run == run);
    let unfinished = details.logs.iter().filter(|log| {
        log.run == run && log.is_gate() && checks().all(|check| check.step != log.step)
    });
    let not_started = { details.unfinished_checks.iter() }
        .filter(|check| check.run == run)
        .filter_map(|check| gate_not_started(details, check));
    let items: Vec<Item> = checks()
        .map(|check| gate(details, check))
        .chain(unfinished.map(|log| {
            Item {
                runs_since: running
                    .filter(|gate| gate.step == log.step)
                    .map(|gate| gate.since),
                ..step(log)
            }
        }))
        .chain(not_started)
        .collect();
    let title = if details.runs == 1 {
        "Gates".to_owned()
    } else {
        format!("Gates  run {run} of {}", details.runs)
    };
    (!items.is_empty()).then(|| section(&title, Tone::Busy, items))
}

pub(super) fn gate(details: &TaskDetails, check: &CheckReport) -> Item {
    let result = &check.result;
    let (mark, mut how) = match (result.outcome, result.exit_code) {
        (CheckOutcome::Passed, _) => (("✓", Tone::Good), String::new()),
        (CheckOutcome::Failed, Some(code)) => (("✗", Tone::Bad), format!("  exit code {code}")),
        (CheckOutcome::Failed, None) => (("✗", Tone::Bad), "  killed".to_owned()),
        (CheckOutcome::TimedOut, _) => {
            let why = result.did_not_finish().unwrap_or_default();
            (("✗", Tone::Bad), format!("  {why}"))
        }
    };
    match details.given_limit(result) {
        Some(_) if result.outcome == CheckOutcome::TimedOut => how.push_str(", your limit"),
        Some(given) => {
            how.push_str("  with your limit ");
            how.push_str(&limit::show(given));
        }
        None => {}
    }
    if let Some(run) = result.taken_from {
        how.push_str("  from run ");
        how.push_str(&run.to_string());
    }
    // A gate that did not finish took as long as its limit, which the row says already.
    let right = match result.did_not_finish() {
        Some(_) => String::new(),
        None => format!("{:.1}s", result.duration.as_secs_f64()),
    };
    let (mark, tone) = mark;
    Item {
        mark: Some((Mark::Still(mark), tone)),
        right,
        title: format!("Log of {}", result.name),
        ..Item::new(
            ItemId::Step(check.run, check.step.clone()),
            format!("{}{how}", result.name),
            log_of(details, &check.step),
        )
    }
}

/// The item of a gate that has not started, and so has no log.
fn gate_not_started(details: &TaskDetails, check: &UnfinishedCheck) -> Option<Item> {
    let (mark, name, right, text) = match check.state {
        // These are known from their logs.
        UnfinishedState::Running | UnfinishedState::Stopped => return None,
        UnfinishedState::Waiting => {
            let waiting = details.task.waiting_check.as_ref()?;
            let why = match waiting.waits_for {
                WaitsFor::Task(_) => {
                    "Only one gate with exclusive = true runs at a time, over all projects."
                }
                WaitsFor::Memory { .. } => {
                    "Memory is short. The gate starts when there is enough again,\n\
                     or when nothing else of nook works."
                }
            };
            let waiting = waiting.to_string();
            let text = format!("{waiting}\n\n{why}\nIts time limit counts from its start.\n");
            ("·", waiting, "", text)
        }
        UnfinishedState::ToCome => {
            let text = "It has not run yet.\n".to_owned();
            ("·", check.name.clone(), "", text)
        }
        UnfinishedState::DidNotRun => {
            let text = "It did not run.\n".to_owned();
            ("-", check.name.clone(), "Did not run", text)
        }
    };
    Some(Item {
        mark: Some((Mark::Still(mark), Tone::Quiet)),
        is_dim: check.state != UnfinishedState::Waiting,
        right: right.to_owned(),
        ..Item::new(
            ItemId::Step(check.run, check.step.clone()),
            name,
            Show::Text(text),
        )
    })
}

/// The step `name`, with its run if that is a later one.
pub(super) fn step_name(name: &str, run: u32) -> String {
    if run > 1 {
        format!("{name}  run {run}")
    } else {
        name.to_owned()
    }
}

/// The item of a step that has only a log.
/// The name of the step in the list, where the setup and the agent are words and a gate is a name.
pub(super) fn listed(log: &StepLog) -> String {
    let name = step_name(&log.name, log.run);
    if log.is_gate() { name } else { sentence(&name) }
}

pub(super) fn step(log: &StepLog) -> Item {
    let name = step_name(&log.name, log.run);
    Item {
        mark: (!log.ended).then_some((Mark::Runs, Tone::Busy)),
        title: format!("Log of {name}"),
        grows: !log.ended,
        ..Item::new(
            ItemId::Step(log.run, log.step.clone()),
            listed(log),
            Show::Read(Source::Log {
                step: log.step.clone(),
            }),
        )
    }
}

pub(super) fn log_of(details: &TaskDetails, step: &str) -> Show {
    match details.logs.iter().find(|log| log.step == step) {
        Some(log) => Show::Read(Source::Log {
            step: log.step.clone(),
        }),
        None => Show::Text("The log was deleted.".to_owned()),
    }
}

#[cfg(test)]
mod tests;
