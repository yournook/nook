//! What is beside a task: what it left running, what was pulled, and what its setup made.

use nook_client::text::{MADE_ADVICE, NOT_FOUND, left_command, made_rule, one_line};
use nook_protocol::event::{MadeEntry, RefChange};
use nook_protocol::status::{LeftRunning, TaskDetails};

use super::gates::{listed, step_name};
use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::text::sentence;

/// What happened beside the work of the task and does not count for its state.
pub(super) fn beside_the_task(details: &TaskDetails) -> Vec<Section> {
    let left = details
        .left_running
        .iter()
        .rev()
        .map(|left| left_running(details, left));
    let pulled = details.pulled.iter().map(pulled);
    [
        section("Still ran afterwards", Tone::Busy, left.collect()),
        section("Pulled while it ran", Tone::Busy, pulled.collect()),
    ]
    .into_iter()
    .filter(|section| !section.items.is_empty())
    .collect()
}

/// The item of what a step left running.
fn left_running(details: &TaskDetails, left: &LeftRunning) -> Item {
    let name = step_name(&left.name, left.run);
    let log = details.logs.iter().find(|log| log.step == left.step);
    let (right, processes) = match left.processes.len() {
        0 => (String::new(), sentence(NOT_FOUND) + "\n"),
        count => {
            let lines = left.processes.iter().map(|process| {
                // A command can have several lines.
                format!("{}  {}\n", process.pid, left_command(process))
            });
            let plural = if count == 1 { "" } else { "es" };
            (format!("{count} process{plural}"), lines.collect())
        }
    };
    let is_known = left.processes.iter().all(|it| it.started.is_some());
    let why = if is_known {
        "nook did not stop this, because build tools leave some processes on purpose. It can have \
         ended since. If you do not need it, stop it yourself."
    } else {
        "nook cannot tell whether what may be another program is still of this step, so it does \
         not stop it. It can have ended since. Look what it is before you stop it yourself."
    };
    Item {
        right,
        title: format!("What {name} left running"),
        ..Item::new(
            ItemId::Left(left.step.clone()),
            log.map_or(name, listed),
            Show::Text(format!("{processes}\n{why}\n")),
        )
    }
}

/// The item of a branch that only moved forward to what the remote has.
fn pulled(change: &RefChange) -> Item {
    let moved = one_line(&change.to_string());
    let name = change.name.strip_prefix("refs/heads/");
    let name = one_line(name.unwrap_or(&change.name));
    let why = "The remote has this commit on the same branch, so it is no reason to look at the \
               task.";
    Item {
        title: format!("{name} was pulled"),
        ..Item::new(
            ItemId::Pulled(change.clone()),
            &name,
            Show::Text(format!("{moved}\n\n{why}\n")),
        )
    }
}

/// What the setup made and Git does not ignore, if there is something.
pub(super) fn made_by_setup(made: &[MadeEntry]) -> Option<Section> {
    if made.is_empty() {
        return None;
    }
    let lines = made.iter().map(|made| {
        let ignore = one_line(&made.ignore);
        format!("{ignore}\n  {}\n", sentence(made_rule(made)))
    });
    let lines: String = lines.collect();
    let item = Item {
        right: made.len().to_string(),
        title: "What the setup made and Git does not ignore".to_owned(),
        ..Item::new(
            ItemId::Made,
            "Left out of the change".to_owned(),
            Show::Text(format!("{lines}\n{MADE_ADVICE}\n")),
        )
    };
    Some(section("Made by the setup", Tone::Busy, vec![item]))
}
