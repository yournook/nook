//! `nook task behind`: what the user does with the tasks that wait for a dropped or cleaned
//! one. `nook task drop` and `nook task clean` offer the same.

use std::io::{self, IsTerminal, Write};

use anyhow::bail;
use clap::{ArgGroup, Args};
use nook_client as client;
use nook_client::text::one_line;
use nook_core::behind::{Behind, Way, listed};
use nook_core::protocol::{Request, Response};
use nook_core::status::TaskReport;
use nook_core::task::{TaskId, TaskState};

use super::change;
use crate::status::table;
use crate::terminal::print;
use crate::{Here, host};

/// Plan the tasks again that wait for a dropped or cleaned one.
///
/// They never start by themselves. There are three ways for all of them at once: they do not
/// wait for the task anymore, they wait for another task instead, or they are dropped too.
/// Without a way, shows the tasks, also those that wait only through another one, and says
/// what each way changes. In a terminal, it then asks for one.
///
/// Each way asks before it changes anything. Without a terminal, it needs `--yes`. No way
/// touches a task that has started.
///
/// It is refused, and nothing changes, if tasks would wait for each other in a circle, if the
/// other task is closed or stuck itself behind a dropped or cleaned one, if GitHub says that one
/// has to wait, or if one that is to be dropped still has the worktree of an earlier run. Drop
/// that one by itself first, so that its work is saved.
#[derive(Debug, Args)]
#[command(group = ArgGroup::new("way").args(["do_not_wait", "wait_for", "drop_all"]))]
pub struct BehindArgs {
    /// The ID of the task that was dropped or cleaned.
    task_id: TaskId,
    /// Take the task away from those that wait for it.
    #[arg(long)]
    do_not_wait: bool,
    /// Make them wait for the task with this ID instead. It has to be open, and not stuck
    /// itself.
    #[arg(long, value_name = "TASK_ID")]
    wait_for: Option<TaskId>,
    /// Drop all of them, also those that wait only through another one.
    #[arg(long)]
    drop_all: bool,
    /// Do not ask first.
    #[arg(long, requires = "way")]
    yes: bool,
}

/// What a request about the tasks came to.
enum Answer {
    Shown(Behind, Vec<String>),
    Changed(Vec<TaskReport>),
}

/// Shows the tasks behind the one in `args`, and takes the way that the user wants.
pub fn behind(here: &mut Here, args: &BehindArgs) -> anyhow::Result<()> {
    let way = if args.do_not_wait {
        Some(Way::DoNotWait)
    } else if args.drop_all {
        Some(Way::DropAll)
    } else {
        args.wait_for.map(Way::WaitFor)
    };
    plan(here, args.task_id, way, args.yes)
}

/// Offers the ways for the tasks behind the task `id`, which was just closed, if there are any.
/// That is done, so the command does not fail if this cannot be asked.
pub fn offer(here: &mut Here, id: TaskId) {
    if let Err(error) = offer_the_ways(here, id) {
        // Whether they were changed is not known if the connection ended before the answer.
        eprintln!("warning: about the tasks that wait for task {id}: {error:#}");
    }
}

fn offer_the_ways(here: &mut Here, id: TaskId) -> anyhow::Result<()> {
    let (behind, _) = look(here, id, None)?;
    if behind.is_empty() {
        return Ok(());
    }
    if has_terminal() {
        return plan(here, id, None, false);
    }
    let tasks = listed(&behind.changed_by(Way::DropAll));
    let command = host::command_for(&here.daemon, &format!("task behind {id}"));
    print(&format!(
        "still waiting for it: {tasks}; plan them again with `{command}`\n"
    ))
}

fn has_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Shows the tasks behind the task `id` until a way is taken or the user leaves them. The way
/// is the `given` one, or the user is asked for it.
fn plan(here: &mut Here, id: TaskId, given: Option<Way>, yes: bool) -> anyhow::Result<()> {
    loop {
        // A mistake is told before the user is asked.
        let (behind, titles) = look(here, id, given)?;
        if behind.is_empty() {
            return print(&format!("no task waits for task {id}\n"));
        }
        if !yes {
            print(&list(id, &behind, &titles))?;
        }
        let way = match given {
            Some(way) => way,
            None if has_terminal() => {
                let Some(way) = choose(id, &behind)? else {
                    return print("changed nothing\n");
                };
                if let Err(error) = look(here, id, Some(way)) {
                    print(&format!("changed nothing: {error:#}\n"))?;
                    continue;
                }
                way
            }
            None => return print(&ways(id, &behind, &OPTIONS)),
        };
        // Who has just chosen a way is not asked again, except before tasks are dropped.
        let asks = !yes && (given.is_some() || way == Way::DropAll);
        if asks && !confirm(&behind.says(id, way), way != Way::DropAll)? {
            return print("changed nothing\n");
        }
        match request(here, id, Some(way), Some(behind))? {
            Answer::Changed(tasks) => {
                return print(&tasks.iter().map(said).collect::<String>());
            }
            Answer::Shown(..) => print("changed nothing: other tasks wait now\n")?,
        }
    }
}

/// The tasks behind the task `id` with their titles, or why they cannot go this `way`. It
/// changes none of them.
fn look(here: &mut Here, id: TaskId, way: Option<Way>) -> anyhow::Result<(Behind, Vec<String>)> {
    match request(here, id, way, None)? {
        Answer::Shown(behind, titles) => Ok((behind, titles)),
        Answer::Changed(_) => bail!("the daemon changed tasks that were not shown"),
    }
}

fn request(
    here: &mut Here,
    task: TaskId,
    way: Option<Way>,
    seen: Option<Behind>,
) -> anyhow::Result<Answer> {
    let request = Request::PlanBehind {
        project: here.name(),
        task,
        way,
        seen,
    };
    match here.connection.request(&request)? {
        Response::Behind { behind, titles } => Ok(Answer::Shown(behind, titles)),
        Response::BehindChanged { tasks } => Ok(Answer::Changed(tasks)),
        other => Err(client::unexpected(other)),
    }
}

/// The tasks behind the task `id`, each with how it waits and its title.
fn list(id: TaskId, behind: &Behind, titles: &[String]) -> String {
    let mut rows = vec![["task", "waits", "title"].map(str::to_owned)];
    rows.extend(behind.all().zip(titles).map(|(task, title)| {
        let is_direct = behind.direct.contains(&task);
        let waits = if is_direct {
            "for it"
        } else {
            "through another"
        };
        [task.to_string(), waits.to_owned(), one_line(title)]
    }));
    format!(
        "These wait for task {id} and never start by themselves:\n{}",
        table("", &rows)
    )
}

/// How the user writes each way: as an option, or as an answer.
const OPTIONS: [&str; 3] = ["--do-not-wait", "--wait-for <TASK_ID>", "--drop-all"];
const ANSWERS: [&str; 3] = ["x", "w <task>", "d"];

/// What each way does to the tasks behind the task `id`, after how it is `written`.
fn ways(id: TaskId, behind: &Behind, written: &[&str; 3]) -> String {
    let says = [
        (Way::DoNotWait.name(), behind.says(id, Way::DoNotWait)),
        // Which other one is not known yet, so any will do for the name.
        (
            Way::WaitFor(id).name(),
            behind.says_wait_for("another task"),
        ),
        (Way::DropAll.name(), behind.says(id, Way::DropAll)),
    ];
    let rows: Vec<_> = { written.iter().zip(says) }
        .map(|(written, (name, says))| [(*written).to_owned(), name.to_owned(), says])
        .collect();
    table("", &rows)
}

/// Asks for a way until there is an answer that Nook understands. `None` if the user leaves
/// the tasks as they are.
fn choose(id: TaskId, behind: &Behind) -> anyhow::Result<Option<Way>> {
    print(&ways(id, behind, &ANSWERS))?;
    loop {
        let Some(line) = ask("Which way? Only enter changes nothing. ")? else {
            print("\n")?;
            return Ok(None);
        };
        match line.split_whitespace().collect::<Vec<_>>()[..] {
            [] => return Ok(None),
            ["x"] => return Ok(Some(Way::DoNotWait)),
            ["d"] => return Ok(Some(Way::DropAll)),
            ["w", other] => {
                if let Ok(other) = other.parse() {
                    return Ok(Some(Way::WaitFor(other)));
                }
            }
            _ => {}
        }
    }
}

/// Asks whether to do what `says`, until there is an answer that Nook understands. Only `enter`
/// means yes if `is_default`.
pub fn confirm(says: &str, is_default: bool) -> anyhow::Result<bool> {
    if !has_terminal() {
        bail!("changed nothing: this {says}, so without a terminal it needs `--yes`");
    }
    let answers = if is_default { "[Y/n]" } else { "[y/N]" };
    loop {
        let Some(line) = ask(&format!("This {says}. Go on? {answers} "))? else {
            bail!("changed nothing: the input ended without an answer");
        };
        match line.as_str() {
            "" => return Ok(is_default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {}
        }
    }
}

/// The answer to `question` in small letters, or `None` if the input has ended.
fn ask(question: &str) -> anyhow::Result<Option<String>> {
    print!("{question}");
    io::stdout().flush()?;
    let mut line = String::new();
    let read = io::stdin().read_line(&mut line)?;
    Ok((read > 0).then(|| line.trim().to_lowercase()))
}

/// Says in a line what became of `task`.
pub fn said(task: &TaskReport) -> String {
    let id = task.id;
    if task.state == TaskState::Dropped {
        // It can have run before, if it was retried since.
        return format!("dropped task {id}, which was waiting\n");
    }
    format!("changed task {id}, which {}\n", change::now(task))
}
