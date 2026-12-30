//! `nook run --file`: hand all tasks of a file to the daemon.

mod replan;

use std::collections::HashMap;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use nook_client::text::one_line;
use nook_client::{self as client, Address};
use nook_core::records::task::TaskId;
use nook_core::run::worktree::worktree_around;
use nook_core::service::file_plan::{GivenFile, Step};
use nook_core::service::protocol::{Request, Response};
use nook_core::service::scheduler::{Mistake, PlannedTask, RequestedTask};
use nook_core::service::task_file::TaskFile;
use serde::Serialize;

use super::said;
use crate::status::{table, to_json};
use crate::terminal::print;
use crate::{Here, current_dir};

/// How often Nook looks again where a file is, and the pause before each time.
const TRIES: usize = 20;
const POLL: Duration = Duration::from_millis(50);

/// How the user wants the tasks of a file to be created.
#[derive(Debug, Clone, Copy)]
pub(super) struct Options {
    pub(super) yes: bool,
    pub(super) json: bool,
    pub(super) again: bool,
}

/// What `--json` prints for a task.
#[derive(Serialize)]
struct Created<'a> {
    name: Option<&'a str>,
    #[serde(flatten)]
    task: &'a RequestedTask,
}

/// A file with tasks for the project `here`.
struct Given<'a> {
    here: Here,
    /// Its path as the user wrote it.
    shown: &'a str,
    file: &'a TaskFile,
    /// Its path in the repository, if it is there.
    path: Option<String>,
    options: Options,
}

/// Creates the tasks of the file at `path`, all or none, and prints the ID of each. Shows
/// them first and asks, if there is a terminal and `options` do not say otherwise. If the file
/// was given before, does the same with what is different in it.
pub(super) fn run(daemon: &Address, path: &Path, options: Options) -> anyhow::Result<()> {
    let shown = &one_line(&path.to_string_lossy());
    let text = fs::read_to_string(path).with_context(|| format!("could not read {shown}"))?;
    let file = &TaskFile::parse(&text);
    if file.tasks.is_empty() {
        if file.is_valid() {
            bail!("{shown} has no [[task]]");
        }
        return Err(refusal("created no task", shown, file, Vec::new()));
    }
    let here = Here::open(daemon)?;
    let path = match look_again(|| in_repository(path), || sleep(POLL)) {
        Ok(path) => path,
        Err(why) if options.again => {
            eprintln!("warning: Nook will not know {shown} again: {why:#}");
            None
        }
        Err(why) => bail!(
            "created no task, because Nook cannot tell whether {shown} was given before; if a \
             task is just starting or being removed, try again in a moment, and if not, use \
             `--again` to create all of its tasks as new ones: {why:#}"
        ),
    };
    let mut given = Given {
        here,
        shown,
        file,
        path,
        options,
    };
    let asks =
        !options.yes && !options.json && io::stdin().is_terminal() && io::stdout().is_terminal();
    let mut response = given.request(asks, None)?;
    if asks && let Response::TasksRequested { tasks } = &response {
        warn_of_closed(&file.tasks, tasks);
        print(&list(&file.tasks, tasks))?;
        if !confirm(tasks.len())? {
            return print("created no task\n");
        }
        // Something can have changed since the check, so everything is checked again.
        response = given.request(false, None)?;
    }
    let created = match response {
        Response::TasksRequested { tasks } => tasks,
        Response::FileDiffers {
            difference,
            closed_issues,
        } => return replan::run(&mut given, difference, closed_issues),
        other => return Err(client::unexpected(other)),
    };
    if !asks {
        warn_of_closed(&file.tasks, &created);
    }
    let named = file.tasks.iter().map(|task| task.name.as_deref());
    let named = named.zip(&created);
    if options.json {
        let tasks: Vec<_> = named.map(|(name, task)| Created { name, task }).collect();
        return print(&to_json(
            &given.here.project,
            serde_json::json!({ "tasks": tasks }),
        )?);
    }
    let lines = named.map(|(name, created)| said(&created.task, name) + "\n");
    print(&lines.collect::<String>())
}

/// What `look` finds, or its last error if it still fails after [`TRIES`] more times, with a `pause`
/// before each. Git fails for a moment while a worktree of the repository is made or removed.
fn look_again<T>(
    look: impl Fn() -> anyhow::Result<T>,
    mut pause: impl FnMut(),
) -> anyhow::Result<T> {
    for _ in 0..TRIES {
        if let Ok(found) = look() {
            return Ok(found);
        }
        pause();
    }
    look()
}

/// The path of the file at `path` from the root of its worktree, by which Nook finds its tasks
/// again. `None` if that is no worktree of the repository of the current directory. It is the same
/// in every worktree, and however the user wrote it.
fn in_repository(path: &Path) -> anyhow::Result<Option<String>> {
    let dir = current_dir()?;
    let has_git = |dir: &Path| dir.join(".git").symlink_metadata().is_ok();
    // The project can be on another machine, to which a socket can lead too, so there need not be
    // a repository here. If there is one, all tasks would be created twice without its Git.
    if !dir.ancestors().any(has_git) {
        return Ok(None);
    }
    // `plan.toml` alone has an empty parent, which is the current directory.
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };
    let parent = dir.join(parent).canonicalize();
    let parent = parent.context("could not find the directory of the file")?;
    let file = parent.join(name);
    // A Mac finds `plan.toml` as `Plan.toml` too. A link is the file at its own place.
    let file = if file.is_symlink() {
        file
    } else {
        file.canonicalize().unwrap_or(file)
    };
    let root = worktree_around(&dir, &parent)?;
    let within = root.and_then(|root| Some(file.strip_prefix(root).ok()?.to_str()?.to_owned()));
    Ok(within)
}

impl Given<'_> {
    /// Hands the tasks to the daemon, or lets it only check them, which it also does if there is
    /// a mistake in the file already. `seen` is the difference that the user agreed to. Every
    /// mistake is an error.
    fn request(&mut self, only_check: bool, seen: Option<Vec<Step>>) -> anyhow::Result<Response> {
        let file = self.path.clone().map(|path| GivenFile {
            path,
            again: self.options.again,
            is_unclear: self.file.is_unclear(),
            seen,
        });
        let request = Request::RunAll {
            project: self.here.name(),
            tasks: self.file.tasks.clone(),
            only_check: only_check || !self.file.is_valid(),
            file,
        };
        let (nothing, found) = match self.here.connection.request(&request)? {
            Response::TasksRefused { mistakes } => ("created no task", mistakes),
            Response::FileRefused { mistakes } => ("changed nothing", mistakes),
            other if self.file.is_valid() => return Ok(other),
            Response::FileDiffers { .. } => ("changed nothing", Vec::new()),
            _ => ("created no task", Vec::new()),
        };
        Err(refusal(nothing, self.shown, self.file, found))
    }
}

/// Every mistake in the `file` at `path` with its line, and those that the daemon `found`, after
/// what did not happen because of them.
fn refusal(nothing: &str, path: &str, file: &TaskFile, found: Vec<Mistake>) -> anyhow::Error {
    let mut lines = vec![nothing.to_owned()];
    lines.extend(file.mistakes(found).into_iter().map(|mistake| {
        let message = one_line(&mistake.message);
        format!("{path}:{}: {message}", mistake.line)
    }));
    anyhow!(lines.join("\n"))
}

pub(crate) fn warn_of_closed(tasks: &[PlannedTask], requested: &[RequestedTask]) {
    for (task, requested) in tasks.iter().zip(requested) {
        if let Some(number) = task.issue.filter(|_| requested.is_issue_closed) {
            eprintln!("warning: issue #{number} is closed");
        }
    }
}

/// The `planned` tasks in the order in which they start, each with what it waits for.
pub(crate) fn list(tasks: &[PlannedTask], planned: &[RequestedTask]) -> String {
    // They have no numbers yet that the user could know.
    let names: HashMap<TaskId, &str> = { tasks.iter().zip(planned) }
        .filter_map(|(task, planned)| Some((planned.task.id, task.name.as_deref()?)))
        .collect();
    let mut order: Vec<_> = { tasks.iter().zip(planned) }
        .map(|(task, planned)| {
            let place = planned.task.turn.as_ref().and_then(|turn| turn.place);
            (place, task, planned)
        })
        .collect();
    // One without a place waits for a task that has ended and is not done.
    order.sort_by_key(|&(place, ..)| (place.is_none(), place));
    let or_none = |text: Option<String>| text.unwrap_or_else(|| "-".to_owned());
    let mut rows = vec![["order", "name", "priority", "waits for", "title"].map(str::to_owned)];
    rows.extend(order.into_iter().map(|(place, task, planned)| {
        let holders = planned.task.held_back_by.iter();
        let holders = holders.map(|holder| {
            let name = names.get(&holder.task);
            name.map_or_else(|| holder.to_string(), |name| one_line(name))
        });
        let holders: Vec<_> = holders.collect();
        [
            or_none(place.map(|place| place.to_string())),
            or_none(task.name.as_deref().map(one_line)),
            task.priority.to_string(),
            or_none((!holders.is_empty()).then(|| holders.join(", "))),
            one_line(&planned.title),
        ]
    }));
    table("", &rows)
}

pub(crate) fn confirm(count: usize) -> anyhow::Result<bool> {
    let what = if count == 1 { "task" } else { "tasks" };
    ask(&format!("Create {count} {what}?"), true)
}

/// Asks the `question` until there is an answer that Nook understands. An empty one is the `default`.
pub(crate) fn ask(question: &str, default: bool) -> anyhow::Result<bool> {
    let answers = if default { "[Y/n]" } else { "[y/N]" };
    loop {
        print!("{question} {answers} ");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 {
            bail!("created no task: the input ended without an answer");
        }
        match line.trim().to_lowercase().as_str() {
            "" => return Ok(default),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
