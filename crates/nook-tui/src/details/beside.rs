use nook_client::text::{left_command, made_advice, made_rule, not_found, one_line};
use nook_protocol::event::{MadeEntry, RefChange};
use nook_protocol::status::{LeftRunning, TaskDetails};
use nook_words::say;

use super::gates::{listed, step_name};
use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::text::sentence;

/// It does not count for the state of the task.
pub(super) fn beside_the_task(details: &TaskDetails) -> Vec<Section> {
    let left = details
        .left_running
        .iter()
        .rev()
        .map(|left| left_running(details, left));
    let pulled = details.pulled.iter().map(pulled);
    [
        section(say!("Still ran afterwards"), Tone::Busy, left.collect()),
        section(say!("Pulled while it ran"), Tone::Busy, pulled.collect()),
    ]
    .into_iter()
    .filter(|section| !section.items.is_empty())
    .collect()
}

fn left_running(details: &TaskDetails, left: &LeftRunning) -> Item {
    let name = step_name(&left.name, left.run);
    let log = details.logs.iter().find(|log| log.step == left.step);
    let (right, processes) = match left.processes.len() {
        0 => (String::new(), sentence(not_found()) + "\n"),
        count => {
            let lines = left.processes.iter().map(|process| {
                // A command can have several lines.
                format!("{}  {}\n", process.pid, left_command(process))
            });

            (
                say!(one "{count} process", many "{count} processes", count = count),
                lines.collect(),
            )
        }
    };
    let is_known = left.processes.iter().all(|it| it.started.is_some());
    let why = if is_known {
        say!(
            "nook did not stop this, because build tools leave some processes on purpose. It can have ended since. If you do not need it, stop it yourself."
        )
    } else {
        say!(
            "nook cannot tell whether what may be another program is still of this step, so it does not stop it. It can have ended since. Look what it is before you stop it yourself."
        )
    };
    Item {
        right,
        title: say!("What {name} left running", name),
        ..Item::new(
            ItemId::Left(left.step.clone()),
            log.map_or(name, listed),
            Show::Text(format!("{processes}\n{why}\n")),
        )
    }
}

fn pulled(change: &RefChange) -> Item {
    let moved = one_line(&change.to_string());
    let name = change.name.strip_prefix("refs/heads/");
    let name = one_line(name.unwrap_or(&change.name));
    let why = say!(
        "The remote has this commit on the same branch, so it is no reason to look at the task."
    );
    Item {
        title: say!("{name} was pulled", name),
        ..Item::new(
            ItemId::Pulled(change.clone()),
            &name,
            Show::Text(format!("{moved}\n\n{why}\n")),
        )
    }
}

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
        title: say!("What the setup made and Git does not ignore").to_owned(),
        ..Item::new(
            ItemId::Made,
            say!("Left out of the change").to_owned(),
            Show::Text(format!("{lines}\n{}\n", made_advice())),
        )
    };
    Some(section(say!("Made by the setup"), Tone::Busy, vec![item]))
}
