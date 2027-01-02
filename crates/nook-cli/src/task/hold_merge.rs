//! Keeping Nook from merging a task by itself, or letting it again.

use std::fmt::Write as _;

use anyhow::bail;
use clap::Args;
use nook_client::text::one_line;
use nook_core::records::task::{Seen, TaskId};
use nook_core::service::protocol::Request;
use nook_protocol::pull_request::{MergeHold, command_to_release, numbers_of};
use nook_protocol::status::TaskReport;

use crate::{Here, terminal};

/// Keep nook from merging the pull request of a task by itself.
///
/// nook merges by itself only if both nook.toml and ~/.nook/nook.toml have `auto_merge = true`
/// below `[pull_request]`. After this command, the task waits for you instead, and
/// `nook task merge` merges it. It can also be held before it has a pull request.
///
/// A merge that nook has asked GitHub for already can still come, such as from a merge queue.
/// The command says so then.
///
/// nook also holds a task back by itself, for example if somebody changed its files by hand.
/// `nook status <task-id>` says why, and `--release` ends that.
#[derive(Debug, Args)]
pub struct HoldMergeArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// Let nook merge the task again.
    ///
    /// Look at the changes first: nook asks nobody again. In a terminal, this prints
    /// everything that holds the task back, each with a number, and asks you before it ends
    /// that. Without a terminal, it only prints that, and the command with these numbers. With
    /// numbers, it ends exactly what has them and does not ask, and everything else stays.
    #[arg(long, value_name = "NUMBERS", num_args = 0..=1, value_delimiter = ',')]
    release: Option<Vec<u64>>,
}

pub fn hold_merge(here: &mut Here, args: &HoldMergeArgs) -> anyhow::Result<()> {
    if let Some(numbers) = &args.release {
        return release(here, args.task_id, numbers);
    }
    let now = here.connection.request_task(&Request::HoldMerge {
        project: here.name(),
        task: args.task_id,
        run: None,
        held: true,
        shown: Vec::new(),
    })?;
    println!("{}", held(&now));
    Ok(())
}

fn release(here: &mut Here, task: TaskId, numbers: &[u64]) -> anyhow::Result<()> {
    let before = here.recorded(task)?;
    let seen = Seen {
        task,
        run: Some(before.runs),
    };
    let holds = &before.task.merge.holds;
    let ended = if numbers.is_empty() {
        if holds.is_empty() {
            println!(
                "nothing holds task {task} back\n{}",
                who_merges(&before.task)
            );
            return Ok(());
        }
        println!("task {task} waits for you because{}", lines(holds));
        if !terminal::can_ask() {
            bail!("{}", without_terminal(task, holds));
        }
        let says = format!(
            "ends what holds task {task} back, and nook may merge it then without asking again"
        );
        if !terminal::confirm(&says)? {
            println!("changed nothing");
            return Ok(());
        }
        holds.clone()
    } else {
        with_numbers(task, holds, numbers)?
    };
    let request = Request::release_merge(here.name(), seen, &ended);
    let now = here.connection.request_task(&request)?;
    println!("{}", released(&now, holds));
    Ok(())
}

fn without_terminal(task: TaskId, holds: &[MergeHold]) -> String {
    format!(
        "changed nothing: without a terminal, nook cannot ask you; once you have looked at the \
         changes, `{}` ends exactly this",
        command_to_release(task, &numbers_of(holds))
    )
}

/// Each of the `numbers` has to be there, because one that is not can be a mistake, or its reason
/// came again and the person has not read that.
fn with_numbers(
    task: TaskId,
    holds: &[MergeHold],
    numbers: &[u64],
) -> anyhow::Result<Vec<MergeHold>> {
    let is_there = |number: &u64| holds.iter().any(|hold| hold.number == *number);
    if let Some(gone) = numbers.iter().find(|number| !is_there(number)) {
        let now = match holds {
            [] => "nothing holds it back now".to_owned(),
            _ => format!("it waits for you because{}", lines(holds)),
        };
        bail!("changed nothing: number {gone} does not hold task {task} back; {now}");
    }
    let named = { holds.iter() }.filter(|hold| numbers.contains(&hold.number));
    Ok(named.cloned().collect())
}

fn held(now: &TaskReport) -> String {
    let id = now.id;
    match &now.merge.merger {
        Some(merger) if merger.is_held_too_late() => {
            format!("held task {id} back: {}", one_line(&merger.to_string()))
        }
        Some(merger) if merger.can.is_some() => format!(
            "task {id} waits for you to merge it, and `{}` can let nook do it again",
            command_to_release(id, &[])
        ),
        // A release would not help.
        Some(merger) => format!("held task {id} back: {}", one_line(&merger.to_string())),
        None => format!(
            "held task {id} back, also if the settings ask nook to merge it later; they do not now"
        ),
    }
}

/// Each reason is on a line of its own, after its number.
fn lines(holds: &[MergeHold]) -> String {
    let mut lines = String::new();
    for hold in holds {
        let why = one_line(&hold.why().to_string());
        // A text never fails.
        let _ = write!(lines, "\n  {}: {why}", hold.number);
    }
    lines
}

/// `known` held the task back before.
fn released(now: &TaskReport, known: &[MergeHold]) -> String {
    let id = now.id;
    let holds = &now.merge.holds;
    if holds.is_empty() {
        return who_merges(now);
    }
    let whys = lines(holds);
    if holds.iter().all(|hold| known.contains(hold)) {
        return format!("task {id} still waits for you because{whys}");
    }
    format!("something new holds task {id} back by now, so it still waits for you{whys}")
}

fn who_merges(now: &TaskReport) -> String {
    let id = now.id;
    match &now.merge.merger {
        Some(merger) => format!("task {id}: {}", one_line(&merger.to_string())),
        None => format!("task {id}: the settings do not ask nook to merge it"),
    }
}

#[cfg(test)]
mod tests;
