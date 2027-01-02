use nook_protocol::event::{CheckOutcome, WaitsFor};
use nook_protocol::limit;
use nook_protocol::status::{CheckReport, StepLog, TaskDetails, UnfinishedCheck, UnfinishedState};
use nook_words::say;

use super::heading;
use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::motion::Mark;
use crate::reader::{Results, Source};
use crate::text::sentence;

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
    let title = heading(
        say!("Gates"),
        (details.runs > 1).then(|| say!("run {run} of {total}", run, total = details.runs)),
    );
    (!items.is_empty()).then(|| section(&title, Tone::Busy, items))
}

pub(super) fn gate(details: &TaskDetails, check: &CheckReport) -> Item {
    let result = &check.result;
    let (mark, mut how) = match (result.outcome, result.exit_code) {
        (CheckOutcome::Passed, _) => (("✓", Tone::Good), String::new()),
        (CheckOutcome::Failed, Some(code)) => (("✗", Tone::Bad), say!("exit code {code}", code)),
        (CheckOutcome::Failed, None) => (("✗", Tone::Bad), say!("killed").to_owned()),
        (CheckOutcome::TimedOut, _) => {
            let why = result.did_not_finish().unwrap_or_default();
            (("✗", Tone::Bad), why)
        }
    };
    let mut parts = Vec::new();
    match details.given_limit(result) {
        Some(_) if result.outcome == CheckOutcome::TimedOut => {
            how = say!("{why}, your limit", why = how);
        }
        Some(given) => parts.push(say!("with your limit {limit}", limit = limit::show(given))),
        None => {}
    }
    if let Some(run) = result.taken_from {
        parts.push(say!("from run {run}", run));
    }
    let parts = [how].into_iter().chain(parts).filter(|it| !it.is_empty());
    let how = parts.fold(String::new(), |all, part| all + "  " + &part);
    // A gate that did not finish took as long as its limit, which the row says already.
    let right = match result.did_not_finish() {
        Some(_) => String::new(),
        None => format!("{:.1}s", result.duration.as_secs_f64()),
    };
    let (mark, tone) = mark;
    Item {
        mark: Some((Mark::Still(mark), tone)),
        right,
        title: say!("Log of {name}", name = result.name),
        ..Item::new(
            ItemId::Step(check.run, check.step.clone()),
            format!("{}{how}", result.name),
            log_of(details, &check.step),
        )
    }
}

/// Such a gate has no log.
fn gate_not_started(details: &TaskDetails, check: &UnfinishedCheck) -> Option<Item> {
    let (mark, name, right, text) = match check.state {
        // These are known from their logs.
        UnfinishedState::Running | UnfinishedState::Stopped => return None,
        UnfinishedState::Waiting => {
            let waiting = details.task.waiting_check.as_ref()?;
            let of_memory = format!(
                "{}\n{}",
                say!("Memory is short. The gate starts when there is enough again,"),
                say!("or when nothing else of nook works.")
            );
            let why = match waiting.waits_for {
                WaitsFor::Task(_) => {
                    say!("Only one gate with exclusive = true runs at a time, over all projects.")
                }
                WaitsFor::Memory { .. } => &of_memory,
            };
            let waiting = waiting.to_string();
            let text = format!(
                "{waiting}\n\n{why}\n{}\n",
                say!("Its time limit counts from its start.")
            );
            ("·", waiting, "", text)
        }
        UnfinishedState::ToCome => {
            let text = format!("{}\n", say!("It has not run yet."));
            ("·", check.name.clone(), "", text)
        }
        UnfinishedState::DidNotRun => {
            let text = format!("{}\n", say!("It did not run."));
            ("-", check.name.clone(), say!("Did not run"), text)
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

pub(super) fn step_name(name: &str, run: u32) -> String {
    if run > 1 {
        format!("{name}  {}", say!("run {run}", run))
    } else {
        name.to_owned()
    }
}

/// The setup and the agent are words there, and a gate is a name.
pub(super) fn listed(log: &StepLog) -> String {
    let name = step_name(&log.name, log.run);
    if log.is_gate() { name } else { sentence(&name) }
}

pub(super) fn step(log: &StepLog) -> Item {
    let name = step_name(&log.name, log.run);
    Item {
        mark: (!log.ended).then_some((Mark::Runs, Tone::Busy)),
        title: say!("Log of {name}", name),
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
        None => Show::Text(say!("The log was deleted.").to_owned()),
    }
}

#[cfg(test)]
mod tests;
