//! `nook task`: manage the tasks of a project.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, bail};

use nook_core::event::Verdict;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::Plan;
use nook_core::status::{StepLog, TaskReport};
use nook_core::task::{TaskId, TaskState};
use nook_core::task_log::SETTLED;
use nook_core::worktree::{DropOutcome, KeptBecause, Outcome};

use nook_client as client;
use nook_client::text::{lines, one_line};

use crate::terminal::{self, Copier};
use crate::{current_project, session, status};

/// How often [`log`] looks for new output while it follows a step.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(200);

/// Which log [`log`] prints, and how.
pub struct LogChoice {
    /// The name of the step, or its ID such as `check-1` or `run-2/check-1`.
    pub step: String,
    pub stderr: bool,
    /// Whether to go on until the step ends.
    pub follow: bool,
}

/// Lets the user talk to the agent of the task `id` of the project of the current
/// directory.
pub fn attach(id: TaskId) -> anyhow::Result<()> {
    session::ensure_terminal()?;
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    session::attach(&nook, client::connect(&nook)?, project, id)
}

/// Prints a log of the task `id` of the project of the current directory, or
/// without `choice` the steps that have one.
pub fn log(id: TaskId, choice: Option<LogChoice>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let logs = connection.task_details(project.clone(), id)?.logs;
    let Some(choice) = choice else {
        if logs.is_empty() {
            return terminal::print(&format!("task {id} has no logs\n"));
        }
        let lines: String = logs.iter().map(|log| label(log) + "\n").collect();
        return terminal::print(&lines);
    };
    let Some(log) = find(&logs, &choice.step) else {
        let step = choice.step;
        if logs.is_empty() {
            bail!("task {id} has no log of {step:?}: no step of it has a log");
        }
        let existing: Vec<_> = logs.iter().map(label).collect();
        bail!(
            "task {id} has no log of {step:?}; the steps with a log are: {}",
            existing.join(", ")
        );
    };
    let path = if choice.stderr {
        &log.stderr
    } else {
        &log.stdout
    };
    let mut file = open(path)?;
    let mut copier = Copier::new();
    if choice.follow {
        let mut settled = file.by_ref().take(SETTLED);
        // Asked before each copy, so that the last one gets everything.
        while connection
            .task_details(project.clone(), id)
            .with_context(|| format!("lost track of task {id}"))?
            .logs
            .iter()
            .any(|now| now.step == log.step && !now.ended)
        {
            if copier.copy(&mut settled)?.is_break() {
                return Ok(());
            }
            sleep(FOLLOW_INTERVAL);
        }
    }
    if copier.copy(&file)?.is_break() {
        return Ok(());
    }
    copier.finish()
}

/// Prints the last message of the agent of the task `id` of the project of the current
/// directory: of `run`, or else of the latest run that has one.
pub fn message(id: TaskId, run: Option<u32>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let details = client::connect(&nook)?.task_details(project, id)?;
    let runs = &details.agent_runs;
    if let Some(run) = run
        && !runs.iter().any(|report| report.run == run)
    {
        let existing: Vec<_> = runs.iter().map(|report| report.run.to_string()).collect();
        bail!(
            "the agent of task {id} has no run {run}; its runs are: {}",
            existing.join(", ")
        );
    }
    let said = runs
        .iter()
        .filter(|report| run.is_none_or(|run| report.run == run))
        .rev()
        .find_map(|report| Some((report.run, report.last_message.as_ref()?)));
    let Some((said_in, message)) = said else {
        let of_run = run.map_or_else(String::new, |run| format!(" in run {run}"));
        bail!(
            "task {id} has no last message{of_run}: an agent has one once it has ended, if it \
             printed something, you did not talk to it, and its log still exists"
        );
    };
    // Beside the message, so that the output is only what the agent said.
    if run.is_none()
        && let Some(last) = runs.last()
        && last.run != said_in
    {
        eprintln!(
            "This is from run {said_in}. Run {} has no last message.",
            last.run
        );
    }
    if message.is_cut {
        let log = details
            .logs
            .iter()
            .find(|log| log.run == said_in && log.name == "agent");
        let log = log.map_or_else(String::new, |log| log.stdout.display().to_string());
        eprintln!("The agent printed more before this: {}", one_line(&log));
    }
    terminal::print(&(lines(&message.text) + "\n"))
}

/// The log of the step called `step`: the latest one with that name, or else the
/// one with that ID. A name comes before an ID, because a check can be called
/// `check-2` and not be the second one.
fn find<'a>(logs: &'a [StepLog], step: &str) -> Option<&'a StepLog> {
    logs.iter()
        .rfind(|log| log.name == step)
        .or_else(|| logs.iter().find(|log| log.step == step))
}

/// The name of the step, with its ID if that differs.
fn label(log: &StepLog) -> String {
    let name = one_line(&log.name);
    if log.name == log.step {
        name
    } else {
        format!("{name} ({})", log.step)
    }
}

/// Prints the diff of the task `id` of the project of the current directory, or
/// with `stat` its changed files.
pub fn diff(id: TaskId, stat: bool) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let details = client::connect(&nook)?.task_details(project.clone(), id)?;
    let Some(summary) = details.diff else {
        bail!(
            "task {id} is {} and has no diff; Nook records it after the agent has exited with code 0",
            details.task.state
        );
    };
    if stat {
        return terminal::print(&status::changes(&summary));
    }
    let file = open(&nook.task_diff(&project, id))?;
    let mut copier = Copier::new();
    if copier.copy(file)?.is_break() {
        return Ok(());
    }
    copier.finish()
}

fn open(path: &Path) -> anyhow::Result<File> {
    File::open(path).with_context(|| format!("could not open {}", path.display()))
}

/// Cleans the task `id` of the project of the current directory and prints
/// what that did.
pub fn clean(id: TaskId) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    match connection.request(&Request::CleanTask { project, task: id })? {
        Response::TaskCleaned {
            task,
            worktree,
            outcome,
        } => print!("{}", summary(&task, &worktree, &outcome)),
        other => return Err(client::unexpected(other)),
    }
    Ok(())
}

/// Drops the task `id` of the project of the current directory, with the `note` of
/// the user, and prints what that did.
pub fn drop_task(id: TaskId, note: Option<String>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let request = Request::DropTask {
        project,
        task: id,
        note,
    };
    match connection.request(&request)? {
        Response::TaskDropped {
            task,
            worktree,
            outcome,
        } => print!("{}", drop_summary(&task, &worktree, &outcome)),
        other => return Err(client::unexpected(other)),
    }
    Ok(())
}

/// Stops the active task `id` of the project of the current directory, waits
/// until it has ended, and prints the recorded reason.
pub fn stop(id: TaskId) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let task = client::connect(&nook)?.request_task(&Request::StopTask { project, task: id })?;
    if task.state != TaskState::Error {
        bail!(
            "task {id} ended before it could be stopped, and is {}: {}",
            task.state,
            task.reason
        );
    }
    println!("stopped task {id}: {}", one_line(&task.reason));
    Ok(())
}

/// Runs the checks of the task `id` of the project of the current directory
/// again and says so, without waiting for them.
pub fn recheck(id: TaskId) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    client::connect(&nook)?.request_task(&Request::RecheckTask { project, task: id })?;
    println!("rechecking task {id}");
    Ok(())
}

/// Runs the agent of the task `id` of the project of the current directory again
/// and says whether it started or waits, without waiting for it.
pub fn retry(id: TaskId, prompt: Option<String>, agent: Option<String>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let task = client::connect(&nook)?.request_task(&Request::RetryTask {
        project,
        task: id,
        prompt,
        agent,
    })?;
    match task.state {
        TaskState::Queued => println!("queued task {id} for a retry"),
        _ => println!("retrying task {id}"),
    }
    Ok(())
}

/// Pushes the task `id` of the project of the current directory and opens its pull
/// request, with `title` if there is one. Says what goes where before it is pushed,
/// and the address afterwards, or with `json` only the result.
pub fn open_pull_request(
    id: TaskId,
    title: Option<String>,
    draft: bool,
    json: bool,
) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?;
    let mut connection = client::connect(&nook)?;
    let request = Request::PlanPullRequest {
        project: project.name.clone(),
        task: id,
    };
    let mut plan = match connection.request(&request)? {
        Response::PullRequestPlan(plan) => *plan,
        other => return Err(client::unexpected(other)),
    };
    if let Some(title) = title
        && plan.target.pull_request.is_none()
    {
        plan.title = title;
    }
    if !json {
        terminal::print(&plan_summary(&plan, draft))?;
    }
    let request = Request::OpenPullRequest {
        project: project.name.clone(),
        task: id,
        target: plan.target,
        title: plan.title,
        draft,
    };
    let (task, pull_request) = match connection.request(&request)? {
        Response::PullRequest { task, pull_request } => (task, *pull_request),
        other => return Err(client::unexpected(other)),
    };
    if json {
        let pushed = status::Pushed { task, pull_request };
        return terminal::print(&status::to_json(&project, pushed)?);
    }
    terminal::print(&format!("\n{}\n", one_line(&pull_request.url)))
}

/// What is pushed where, and what Nook writes into a new pull request.
fn plan_summary(plan: &Plan, draft: bool) -> String {
    let target = &plan.target;
    let commits = match plan.from_base {
        0 => plan.commits.to_string(),
        count => format!(
            "{}, with {count} from your {} that GitHub does not have",
            plan.commits, target.base
        ),
    };
    let into = match target.pull_request {
        Some(number) => format!("pull request #{number}, whose title and text stay"),
        None if draft => format!("{}, as a draft", target.base),
        None => target.base.clone(),
    };
    let facts = [
        ["repository", &target.repository],
        ["branch", &plan.branch],
        ["commits", &commits],
        ["into", &into],
        ["title", &plan.title],
    ]
    .map(|fact| fact.map(one_line));
    let facts = status::table("", &facts);
    if target.pull_request.is_some() {
        return facts;
    }
    format!("{facts}\ntext\n{}", status::indented(&plan.body))
}

/// Records the decision `verdict` about the task `id` of the project of the
/// current directory and says which it was.
pub fn decide(id: TaskId, verdict: Verdict) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let word = match verdict {
        Verdict::Approved { .. } => "approved",
        Verdict::Rejected { .. } => "rejected",
    };
    client::connect(&nook)?.request_task(&Request::DecideTask {
        project,
        task: id,
        verdict,
    })?;
    println!("{word} task {id}");
    Ok(())
}

/// Deletes the logs of the closed task `id` of the project of the current
/// directory, or of every closed task if `id` is `None`, and prints which.
pub fn delete_logs(id: Option<TaskId>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let deleted = match connection.request(&Request::DeleteLogs { project, task: id })? {
        Response::LogsDeleted { tasks } => tasks,
        other => return Err(client::unexpected(other)),
    };
    match id {
        Some(id) if deleted.is_empty() => println!("task {id} has no logs"),
        None if deleted.is_empty() => println!("no closed task has logs"),
        _ => {
            for id in deleted {
                println!("deleted the logs of task {id}");
            }
        }
    }
    Ok(())
}

fn drop_summary(task: &TaskReport, worktree: &Path, outcome: &DropOutcome) -> String {
    let TaskReport { id, branch, .. } = task;
    let removed = format!(
        "dropped task {id}\nremoved the worktree {}\n",
        worktree.display()
    );
    match outcome {
        DropOutcome::Cancelled => format!("dropped task {id}, which was queued\n"),
        DropOutcome::WorktreeRemoved { saved: None } => {
            format!("{removed}kept the branch {branch}\n")
        }
        DropOutcome::WorktreeRemoved {
            saved: Some(commit),
        } => format!(
            "{removed}kept the branch {branch}, with the uncommitted changes in commit {commit}\n"
        ),
        DropOutcome::NoWorktree => format!("dropped task {id}\nfound no worktree to remove\n"),
    }
}

fn summary(task: &TaskReport, worktree: &Path, outcome: &Outcome) -> String {
    let TaskReport { id, branch, .. } = task;
    let worktree = worktree.display();
    match outcome {
        Outcome::Cancelled => format!("cancelled task {id}, which was queued\n"),
        Outcome::BranchDeleted => format!(
            "cleaned task {id}\n\
             removed the worktree {worktree}\n\
             deleted the branch {branch}, which was merged\n"
        ),
        Outcome::BranchKept(KeptBecause::Unmerged { base }) => format!(
            "cleaned task {id}\n\
             removed the worktree {worktree}\n\
             kept the branch {branch}, which has commits not merged into {base}\n"
        ),
        Outcome::BranchKept(KeptBecause::WorktreeNotFound) => format!(
            "cleaned task {id}\n\
             found no worktree of the task at {worktree}\n\
             kept the branch {branch}, which may not be the task's own\n"
        ),
        Outcome::NothingFound => {
            format!("cleaned task {id}\nfound no worktree or branch to remove\n")
        }
    }
}
