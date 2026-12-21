//! `nook run`: hand a task to the daemon and, with `--wait`, stay until it ends.

use std::process::ExitCode;

use anyhow::{Context, bail};
use nook_core::issue::{Issue, NamedIssue};
use nook_core::paths::NookDir;
use nook_core::pattern::PathPattern;
use nook_core::project::{ProjectName, Registry};
use nook_core::protocol::{ReadIssue, Request, Response, Run, RunInteractive, Wait};
use nook_core::status::TaskReport;
use nook_core::task::{TaskState, TaskTitle};
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::spawn_blocking;

use nook_client::text::one_line;
use nook_client::{self as client, Connection};

use crate::session;
use crate::{EXIT_TASK_ERROR, EXIT_TASK_FAILED, EXIT_TASK_NEEDS_REVIEW, current_project};

/// Creates a task in the project of the current directory and prints its ID.
/// With `wait`, also waits for its end and returns the exit code for it.
pub fn run(
    prompt: Option<String>,
    issue: Option<u64>,
    branch: Option<String>,
    agent: Option<String>,
    scope: Vec<PathPattern>,
    title: Option<TaskTitle>,
    wait: bool,
) -> anyhow::Result<ExitCode> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let (prompt, issue) = with_issue(&mut connection, &project, prompt, issue)?;
    let request = Request::Run(Run {
        project: project.clone(),
        branch,
        agent,
        scope,
        prompt: prompt.context("the parser requires a prompt or an issue")?,
        issue,
        title,
    });
    if !wait {
        create(connection, &request)?;
        return Ok(ExitCode::SUCCESS);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let result = runtime.block_on(create_and_wait(&nook, project, connection, &request));
    // Dropping the runtime would wait for the answer of the daemon, which does
    // not come soon after a second Ctrl-C.
    runtime.shutdown_background();
    let task = result?;
    println!(
        "task {} {}: {}",
        task.id,
        outcome(task.state),
        one_line(&task.reason)
    );
    Ok(exit_code(task.state))
}

/// Creates an interactive task in the project of the current directory and lets the
/// user talk to its agent.
pub fn run_interactive(
    prompt: Option<String>,
    issue: Option<u64>,
    branch: Option<String>,
    agent: Option<String>,
    scope: Vec<PathPattern>,
    title: Option<TaskTitle>,
) -> anyhow::Result<()> {
    session::ensure_terminal()?;
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let (prompt, issue) = with_issue(&mut connection, &project, prompt, issue)?;
    let request = Request::RunInteractive(RunInteractive {
        project: project.clone(),
        branch,
        agent,
        scope,
        prompt,
        issue,
        title,
    });
    let (connection, task) = create(connection, &request)?;
    session::attach(&nook, connection, project, task.id)
}

/// The prompt of the task and the issue that it is from. If the user gave the `number` of
/// one, its text comes first, and then what they wrote.
fn with_issue(
    connection: &mut Connection,
    project: &ProjectName,
    written: Option<String>,
    number: Option<u64>,
) -> anyhow::Result<(Option<String>, Option<Issue>)> {
    let Some(number) = number else {
        return Ok((written, None));
    };
    let request = Request::ReadIssue(ReadIssue {
        project: project.clone(),
        number,
    });
    let NamedIssue { issue, is_closed } = match connection.request(&request)? {
        Response::Issue(found) => found,
        other => return Err(client::unexpected(other)),
    };
    if is_closed {
        eprintln!("warning: issue #{number} is closed");
    }
    let issue = issue.cleaned();
    Ok((Some(issue.text_with(written.as_deref())), Some(issue)))
}

fn create(
    mut connection: Connection,
    request: &Request,
) -> anyhow::Result<(Connection, TaskReport)> {
    let task = connection.request_task(request)?;
    let verb = match task.state {
        TaskState::Queued => "queued",
        _ => "started",
    };
    println!("{verb} task {} on the branch {}", task.id, task.branch);
    Ok((connection, task))
}

/// Creates the task and returns it once it has ended. The first Ctrl-C
/// interrupts the task, and the second one gives up waiting.
async fn create_and_wait(
    nook: &NookDir,
    project: ProjectName,
    connection: Connection,
    request: &Request,
) -> anyhow::Result<TaskReport> {
    // Installed before the task exists, so that no Ctrl-C leaves it running.
    let mut interrupts =
        signal(SignalKind::interrupt()).context("could not install a signal handler")?;
    let (mut connection, created) = create(connection, request)?;
    let id = created.id;
    let wait = Request::Wait(Wait {
        project: project.clone(),
        task: id,
    });
    let mut ended = spawn_blocking(move || connection.request_task(&wait));
    let mut interrupted = false;
    loop {
        tokio::select! {
            biased;
            result = &mut ended => {
                return result?.with_context(|| format!("lost track of task {id}"));
            }
            _ = interrupts.recv() => {
                if interrupted {
                    bail!("stopped waiting for task {id}, which may still be stopping");
                }
                interrupted = true;
                eprintln!("interrupting task {id}; press Ctrl-C again to stop waiting");
                // The daemon answers nothing else on the waiting connection.
                client::connect(nook)?.interrupt(project.clone(), id)?;
            }
        }
    }
}

fn outcome(state: TaskState) -> &'static str {
    match state {
        TaskState::NeedsReview => "needs review",
        TaskState::Error => "ended in an error",
        TaskState::Cleaned => "was removed",
        TaskState::Dropped => "was dropped",
        TaskState::Merged => "was merged",
        other => other.as_str(),
    }
}

fn exit_code(state: TaskState) -> ExitCode {
    match state {
        TaskState::Passed => ExitCode::SUCCESS,
        TaskState::Failed => ExitCode::from(EXIT_TASK_FAILED),
        TaskState::NeedsReview => ExitCode::from(EXIT_TASK_NEEDS_REVIEW),
        _ => ExitCode::from(EXIT_TASK_ERROR),
    }
}
