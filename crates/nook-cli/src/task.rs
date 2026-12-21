//! `nook task`: manage the tasks of a project.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, bail};

use nook_core::event::Verdict;
use nook_core::limit::{self, GateLimit};
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{
    CleanTask, ClosePullRequest, DecideTask, DeleteLogs, DropTask, LogsDeleted, MergePullRequest,
    OpenPullRequest, OpenedPullRequest, PlanMerge, PlanPullRequest, RecheckTask, Request, Response,
    RetryTask, StopTask, TaskCleaned, TaskDropped,
};
use nook_core::pull_request::{MergeMethod, MergePlan, Plan, reviews_said};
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
    /// The number of the run, or `None` for the latest one that has the step.
    pub run: Option<u32>,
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
    let details = connection.task_details(project.clone(), id)?;
    let logs = &details.logs;
    let Some(choice) = choice else {
        if logs.is_empty() {
            return terminal::print(&format!("task {id} has no logs\n"));
        }
        let lines: String = logs.iter().map(|log| label(log) + "\n").collect();
        return terminal::print(&lines);
    };
    let log = choose(id, details.runs, logs, &choice.step, choice.run)?;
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

/// The log of `step` in `run`, or else in the latest run that has it. `logs` are those
/// of the task `id`, which has had `runs` runs. The error says what there is instead.
fn choose<'a>(
    id: TaskId,
    runs: u32,
    logs: &'a [StepLog],
    step: &str,
    run: Option<u32>,
) -> anyhow::Result<&'a StepLog> {
    if let Some(run) = run
        && !(1..=runs).contains(&run)
    {
        let existing: Vec<_> = (1..=runs).map(|run| run.to_string()).collect();
        bail!(
            "task {id} has no run {run}; its runs are: {}",
            existing.join(", ")
        );
    }
    if let Some(log) = find(logs, step, run) {
        return Ok(log);
    }
    let of_run = run.map_or_else(String::new, |run| format!(" in run {run}"));
    let missing = format!("task {id} has no log of {step:?}{of_run}");
    if logs.is_empty() {
        bail!("{missing}: no step of it has a log");
    }
    let having: Vec<_> = (1..=runs)
        .filter(|&run| find(logs, step, Some(run)).is_some())
        .map(|run| run.to_string())
        .collect();
    if !having.is_empty() {
        bail!("{missing}; the runs with one are: {}", having.join(", "));
    }
    let existing: Vec<_> = logs.iter().map(label).collect();
    bail!(
        "{missing}; the steps with a log are: {}",
        existing.join(", ")
    );
}

/// The log of the step called `step`, only in `run` if that is given: the latest one
/// with that name, or else the one with that ID. A name comes before an ID, because a
/// check can be called `check-2` and not be the second one. With `run`, the ID can be
/// without its `run-2/`.
fn find<'a>(logs: &'a [StepLog], step: &str, run: Option<u32>) -> Option<&'a StepLog> {
    let in_run = || {
        logs.iter()
            .filter(move |log| run.is_none_or(|run| log.run == run))
    };
    let has_id = |log: &&StepLog| {
        log.step == step || (run.is_some() && log.step.rsplit('/').next() == Some(step))
    };
    in_run()
        .rfind(|log| log.name == step)
        .or_else(|| in_run().find(has_id))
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
    match connection.request(&Request::CleanTask(CleanTask { project, task: id }))? {
        Response::TaskCleaned(TaskCleaned {
            task,
            worktree,
            outcome,
        }) => print!("{}", summary(&task, &worktree, &outcome)),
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
    let request = Request::DropTask(DropTask {
        project,
        task: id,
        note,
    });
    match connection.request(&request)? {
        Response::TaskDropped(TaskDropped {
            task,
            worktree,
            outcome,
        }) => print!("{}", drop_summary(&task, &worktree, &outcome)),
        other => return Err(client::unexpected(other)),
    }
    Ok(())
}

/// Stops the active task `id` of the project of the current directory, waits
/// until it has ended, and prints the recorded reason.
pub fn stop(id: TaskId) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let request = Request::StopTask(StopTask {
        project: project.clone(),
        task: id,
    });
    let task = connection.request_task(&request)?;
    if task.state != TaskState::Error {
        if connection.task_details(project, id)?.back_in_run.is_some() {
            println!(
                "stopped the conversation about task {id}, in which nothing happened. It is {} as before: {}",
                task.state,
                one_line(&task.reason)
            );
            return Ok(());
        }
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
///
/// With `more_time`, only the gates that did not finish run again, each with the
/// limit in `limits` or else with twice its last one.
pub fn recheck(id: TaskId, more_time: bool, limits: Vec<GateLimit>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let more_time = if more_time || !limits.is_empty() {
        let details = connection.task_details(project.clone(), id)?;
        let given = with_more_time(id, details.did_not_finish(), limits)?;
        Some(given)
    } else {
        None
    };
    connection.request_task(&Request::RecheckTask(RecheckTask {
        project,
        task: id,
        more_time: more_time.clone().unwrap_or_default(),
    }))?;
    match more_time {
        Some(given) => {
            let given: Vec<String> = given
                .iter()
                .map(|gate| format!("{} {}", gate.name, limit::show(gate.timeout)))
                .collect();
            println!("rechecking task {id} with more time: {}", given.join(", "));
        }
        None => println!("rechecking task {id}"),
    }
    Ok(())
}

/// The limits that the gates of task `id` get that did not finish: `suggested`, with
/// the ones that the user gave instead.
fn with_more_time(
    id: TaskId,
    suggested: Vec<GateLimit>,
    given: Vec<GateLimit>,
) -> anyhow::Result<Vec<GateLimit>> {
    if suggested.is_empty() {
        bail!("every gate of task {id} finished in the last run, so none gets more time");
    }
    let mut limits = suggested;
    for gate in given {
        let Some(known) = limits.iter_mut().find(|known| known.name == gate.name) else {
            let names: Vec<&str> = limits.iter().map(|known| known.name.as_str()).collect();
            bail!(
                "the gate {:?} of task {id} did not run out of time; these did: {}",
                gate.name,
                names.join(", ")
            );
        };
        known.timeout = gate.timeout;
    }
    Ok(limits)
}

/// Runs the agent of the task `id` of the project of the current directory again
/// and says whether it started or waits, without waiting for it.
pub fn retry(id: TaskId, prompt: Option<String>, agent: Option<String>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let task = client::connect(&nook)?.request_task(&Request::RetryTask(RetryTask {
        project,
        task: id,
        prompt,
        agent,
    }))?;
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
    let request = Request::PlanPullRequest(PlanPullRequest {
        project: project.name.clone(),
        task: id,
    });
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
    let request = Request::OpenPullRequest(OpenPullRequest {
        project: project.name.clone(),
        task: id,
        target: plan.target,
        title: plan.title,
        draft,
    });
    let (task, pull_request) = match connection.request(&request)? {
        Response::PullRequest(OpenedPullRequest { task, pull_request }) => (task, *pull_request),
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

/// Merges the pull request of the task `id` of the project of the current directory if
/// its number is `number`, with `method` or else the default of the repository. Says what
/// is merged how before it is done, and what became of the task afterwards.
pub fn merge(id: TaskId, number: Option<u64>, method: Option<MergeMethod>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let request = Request::PlanMerge(PlanMerge {
        project: project.clone(),
        task: id,
    });
    let plan = match connection.request(&request)? {
        Response::MergePlan(plan) => *plan,
        other => return Err(client::unexpected(other)),
    };
    let open = plan.target.number;
    match number {
        Some(number) if number == open => {}
        Some(number) => {
            bail!("nothing was merged: the pull request of task {id} is #{open} and not #{number}")
        }
        None => bail!(
            "nothing was merged: name the pull request with `--pr {open}` to merge #{open} \"{}\" into {}",
            one_line(&plan.title),
            one_line(&plan.target.base)
        ),
    }
    let Some(method) = method.or(plan.methods.first().copied()) else {
        bail!("nothing was merged: the repository allows no way of merging");
    };
    if !plan.methods.contains(&method) {
        let allowed: Vec<&str> = plan.methods.iter().map(|known| known.as_str()).collect();
        bail!(
            "nothing was merged: the repository does not allow {method}, but {}",
            allowed.join(", ")
        );
    }
    terminal::print(&merge_summary(&plan, method))?;
    let task = connection.request_task(&Request::MergePullRequest(MergePullRequest {
        project,
        task: id,
        target: plan.target,
        method,
    }))?;
    terminal::print(&if task.state == TaskState::Merged {
        format!("\nmerged pull request #{open} and closed task {id}\n")
    } else {
        format!("\nmerged pull request #{open}, and task {id} is still open\n")
    })
}

/// What is merged where and how, and what GitHub says about it.
fn merge_summary(plan: &MergePlan, method: MergeMethod) -> String {
    let target = &plan.target;
    let facts = [
        ["repository", &target.repository],
        [
            "pull request",
            &format!("#{} {}", target.number, plan.title),
        ],
        ["into", &target.base],
        ["commit", &target.commit],
        ["checks", &plan.checks_said()],
        ["review", &reviews_said(&plan.reviews)],
        ["method", method.as_str()],
    ];
    status::table("", &facts.map(|fact| fact.map(one_line)))
}

/// Closes the pull request of the task `id` of the project of the current directory
/// without a merge, with `reason` as a comment there, and says so.
pub fn close_pull_request(id: TaskId, reason: Option<String>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let details = connection.task_details(project.clone(), id)?;
    let Some(open) = details.pull_request else {
        bail!("task {id} has no open pull request");
    };
    connection.request_task(&Request::ClosePullRequest(ClosePullRequest {
        project,
        task: id,
        number: open.number,
        reason,
    }))?;
    println!("closed pull request #{} of task {id}", open.number);
    Ok(())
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
    client::connect(&nook)?.request_task(&Request::DecideTask(DecideTask {
        project,
        task: id,
        verdict,
    }))?;
    println!("{word} task {id}");
    Ok(())
}

/// Deletes the logs of the closed task `id` of the project of the current
/// directory, or of every closed task if `id` is `None`, and prints which.
pub fn delete_logs(id: Option<TaskId>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let deleted =
        match connection.request(&Request::DeleteLogs(DeleteLogs { project, task: id }))? {
            Response::LogsDeleted(LogsDeleted { tasks }) => tasks,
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

#[cfg(test)]
mod tests {
    use nook_core::status::StepLog;
    use nook_core::task::TaskId;

    use super::choose;

    fn log(run: u32, step: &str, name: &str) -> StepLog {
        StepLog {
            step: step.to_owned(),
            run,
            name: name.to_owned(),
            ended: true,
            stdout: format!("{step}.stdout").into(),
            stderr: format!("{step}.stderr").into(),
        }
    }

    /// The logs of a task whose second run was a recheck, and whose third has none yet.
    fn logs() -> Vec<StepLog> {
        vec![
            log(1, "setup", "setup"),
            log(1, "agent", "agent"),
            log(1, "check-1", "fmt"),
            log(1, "check-2", "test"),
            // Not the second check.
            log(1, "check-3", "check-2"),
            log(2, "run-2/check-1", "fmt"),
            log(2, "run-2/check-2", "lint"),
        ]
    }

    /// The ID of the step whose log is chosen, or the error.
    fn chosen(logs: &[StepLog], step: &str, run: Option<u32>) -> Result<String, String> {
        let id = TaskId::new(7).expect("the ID is valid");
        choose(id, 3, logs, step, run)
            .map(|log| log.step.clone())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn the_log_is_of_the_given_run_or_else_of_the_latest_that_has_the_step() {
        for (step, run, expected) in [
            ("setup", None, "setup"),
            ("setup", Some(1), "setup"),
            ("agent", None, "agent"),
            ("fmt", None, "run-2/check-1"),
            ("fmt", Some(1), "check-1"),
            ("fmt", Some(2), "run-2/check-1"),
            // Without a run, this is the ID of a step of the first one.
            ("check-1", None, "check-1"),
            ("check-1", Some(1), "check-1"),
            ("check-1", Some(2), "run-2/check-1"),
            ("run-2/check-1", None, "run-2/check-1"),
            ("run-2/check-1", Some(2), "run-2/check-1"),
            // A name comes before an ID, but only in the given run.
            ("check-2", None, "check-3"),
            ("check-2", Some(1), "check-3"),
            ("check-2", Some(2), "run-2/check-2"),
        ] {
            let found = chosen(&logs(), step, run);
            assert_eq!(found.as_deref(), Ok(expected), "{step} {run:?}");
        }
    }

    #[test]
    fn the_error_says_which_runs_or_steps_there_are() {
        let steps = "the steps with a log are: setup, agent, fmt (check-1), test (check-2), \
                     check-2 (check-3), fmt (run-2/check-1), lint (run-2/check-2)";
        for (step, run, expected) in [
            ("fmt", Some(0), "no run 0; its runs are: 1, 2, 3"),
            ("fmt", Some(4), "no run 4; its runs are: 1, 2, 3"),
            (
                "agent",
                Some(2),
                "no log of \"agent\" in run 2; the runs with one are: 1",
            ),
            (
                "fmt",
                Some(3),
                "no log of \"fmt\" in run 3; the runs with one are: 1, 2",
            ),
            (
                "run-2/check-1",
                Some(1),
                "no log of \"run-2/check-1\" in run 1; the runs with one are: 2",
            ),
            (
                "nope",
                Some(1),
                &format!("no log of \"nope\" in run 1; {steps}"),
            ),
            ("nope", None, &format!("no log of \"nope\"; {steps}")),
        ] {
            let error = chosen(&logs(), step, run);
            assert_eq!(error, Err(format!("task 7 has {expected}")));
        }
    }

    #[test]
    fn the_error_names_the_last_run_if_only_that_has_the_step() {
        let logs = [log(3, "run-3/check-1", "fmt")];

        for run in [None, Some(1)] {
            let error = chosen(&logs, "check-1", run).expect_err("run 1 has no log");
            assert!(error.ends_with("; the runs with one are: 3"), "{error}");
        }
    }

    #[test]
    fn a_task_without_logs_says_so() {
        for (run, of_run) in [(None, ""), (Some(3), " in run 3")] {
            let error = format!("task 7 has no log of \"fmt\"{of_run}: no step of it has a log");
            assert_eq!(chosen(&[], "fmt", run), Err(error));
        }
    }
}
