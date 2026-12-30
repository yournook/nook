//! `nook run`: hand a task to the daemon and, with `--wait`, stay until it ends.

pub(crate) mod file;

use std::future::pending;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, bail};
use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use nook_core::records::hold;
use nook_core::records::issue::{Issue, NamedIssue};
use nook_core::records::queue::{Priority, Turn};
use nook_core::records::status::TaskReport;
use nook_core::records::task::{TaskId, TaskState, TaskTitle};
use nook_core::service::protocol::{Request, Response};
use nook_core::service::scheduler::{NewTask, Work};
use nook_protocol::dependency;
use nook_protocol::pattern::PathPattern;
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::{JoinHandle, spawn_blocking};

use nook_client::text::one_line;
use nook_client::{self as client, Address};

use crate::task::change::priority_parser;
use crate::{Here, host, session};

// The exit codes of `nook run --wait`, which `EXAMPLE_AND_EXIT_CODES` documents. They
// differ from 1 (any other error), 2 (wrong usage), and 3.
const EXIT_TASK_FAILED: u8 = 4;
const EXIT_TASK_ERROR: u8 = 5;
const EXIT_TASK_NEEDS_REVIEW: u8 = 6;

const EXAMPLE_AND_EXIT_CODES: &str = "\
A file for --file:
  [[task]]
  name = \"table\"
  prompt = \"Add the table for reminders\"

  [[task]]
  name = \"api\"
  prompt = \"Use the table in the API\"
  after = [\"table\"]
  priority = \"urgent\"

Exit codes:
  0  The task passed. Without --wait: the task was created. With --interactive:
     you left the session or it ended, whatever the result of the task. With
     --file: all tasks were created or changed as the file says, nothing in it
     is different, or you answered no.
  1  Nook could not create the task or wait for it. With --file, no task was
     created or changed then.
  2  The command line is not valid.
  4  With --wait: the task failed, because a check failed or timed out.
  5  With --wait: the task ended in an error, or it was interrupted.
  6  With --wait: no check failed, but the task needs review.";

/// Run a coding agent on a task in the current project.
///
/// Prints the ID of the task and returns at once, unless --interactive or
/// --wait is given. The daemon runs the agent and then the checks, on a branch
/// and in a worktree of their own.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is an option of its own"
)]
#[derive(Debug, Args)]
#[command(after_help = EXAMPLE_AND_EXIT_CODES)]
pub struct RunArgs {
    /// What the agent is asked to do. Optional with --interactive and with
    /// --issue, where it comes after the text of the issue.
    #[arg(
        value_parser = NonEmptyStringValueParser::new(),
        required_unless_present_any = ["interactive", "issue", "file"]
    )]
    prompt: Option<String>,
    /// Start the task from the issue with this number on GitHub.
    ///
    /// Its title and its text become the prompt, as in the terminal UI. Its
    /// comments are not read. Nook records the issue with the task and shows it, and
    /// the pull request closes it. A closed issue gives a warning. If the issue cannot
    /// be read, no task is created.
    ///
    /// Anyone can write an issue in a public repository, and the agent does what
    /// it says. So read it on GitHub first. This needs the GitHub CLI, `gh`, with
    /// a login.
    #[arg(long, value_name = "NUMBER")]
    issue: Option<u64>,
    /// Talk to the agent in this terminal.
    ///
    /// Needs `interactive_args` in the [[agent]]. Every key goes to the agent,
    /// except ctrl+g: ctrl+g and then q leaves the agent running, and
    /// `nook task attach` comes back to it. ctrl+g twice sends ctrl+g.
    ///
    /// When the agent exits with code 0, its changes are committed and checked
    /// as for any other task. Any other exit code ends the task in an error.
    #[arg(long, conflicts_with = "wait")]
    interactive: bool,
    /// The name of the branch to create for the task [default: nook/<task-id>,
    /// or nook-<task-id> if a branch nook is in the way, or with --issue a free
    /// name after the title of the issue].
    #[arg(long, value_name = "NAME")]
    branch: Option<String>,
    /// The name of an agent in nook.toml or ~/.nook/nook.toml [default: the
    /// first one in nook.toml, or else the first one in ~/.nook/nook.toml].
    #[arg(long, value_name = "NAME")]
    agent: Option<String>,
    /// A pattern for the files that you expect the task to change, such as
    /// "src/**". Repeat it for more.
    ///
    /// A task that changes a file that no pattern matches has a high risk and
    /// needs review. This does not stop the agent from changing the file, and
    /// the agent is not told about it before it did so. The task also waits while
    /// another one runs whose patterns can match the same file, because the two
    /// would conflict. Patterns are written as in [[protect]] of nook.toml. Put
    /// them in quotes, so that the shell does not expand them.
    #[arg(long, value_name = "PATTERN")]
    scope: Vec<PathPattern>,
    /// The title of the pull request and of the commits that Nook makes, for the
    /// people who read them [default: the first line of the prompt].
    ///
    /// The agent is not told about it. A later run of the task adds its number to
    /// the commit, as in "Add a flag (run 2)". Each commit that Nook makes ends with
    /// the number of the task, as in "Nook-Task: 12".
    #[arg(long, value_name = "TEXT")]
    title: Option<TaskTitle>,
    /// Start the task after the one with this ID is done. Repeat it for more.
    ///
    /// Done means that it passed, or that its pull request was merged. One that needs
    /// review is done once you approve it. If it fails, this task keeps waiting, and
    /// starts by itself once the other one ran again and passed. `nook status` shows
    /// what it waits for. The other task has to be one of the same project.
    ///
    /// The branch of this task starts with the changes of the other one, also if they
    /// are not merged yet. The changes of several tasks are merged for it. If they
    /// conflict, this task waits until you have corrected one of them.
    #[arg(long, value_name = "TASK_ID")]
    after: Vec<TaskId>,
    /// How much you want the task to start before others.
    ///
    /// Each time that a slot is free, the task with the highest priority starts, and of
    /// these the one that was added first. A task takes over the highest priority of the
    /// tasks that wait for it. A task that runs is never stopped for an urgent one, and
    /// a low one can wait for a long time. `nook status` shows the order, and
    /// `nook task change` changes the priority of a task that has not started.
    #[arg(long, value_parser = priority_parser(), default_value = "normal")]
    priority: Priority,
    /// Wait until the task ends and print the result.
    ///
    /// With --after, this also waits for the other tasks. Ctrl-C interrupts the
    /// task, or cancels it if it has not started. A second Ctrl-C stops waiting for
    /// it to end.
    #[arg(long)]
    wait: bool,
    /// Create all tasks that this TOML file describes, or none of them.
    ///
    /// Each [[task]] has a `prompt`, an `issue`, or both, and can have `after`,
    /// `priority`, `agent`, `scope`, `branch`, and `title`, which mean the same as the
    /// options. With a `name`, the others in the file can name it in `after`, in any
    /// order. A task that exists is named by its number there, without quotes.
    ///
    /// Nook checks the whole file first and prints every mistake with its line. In a
    /// terminal, it then shows the tasks in the order in which they will start, and
    /// asks.
    ///
    /// If the file is in the repository and was given before, Nook finds its tasks
    /// again by their `name`. It shows what is different in the file since, asks
    /// once, and applies all of it to the tasks that have not started: it changes
    /// them, creates those that are new, and drops those that are gone. A task that
    /// has started stays as it is. Without a terminal, this needs --yes.
    /// docs/task-files.md says more.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = [
            "prompt", "issue", "interactive", "branch", "agent", "scope", "title", "after",
            "priority", "wait",
        ]
    )]
    file: Option<PathBuf>,
    // clap does not apply `requires` if the user gave something that --file conflicts with, so
    // what a task without a file needs is named here too.
    /// With --file: create or change the tasks without asking.
    #[arg(
        long,
        requires = "file",
        conflicts_with_all = ["prompt", "issue", "interactive"]
    )]
    yes: bool,
    /// With --file: print the tasks as JSON, and do not ask. A file that was given before
    /// changes the tasks only with --yes too.
    #[arg(
        long,
        requires = "file",
        conflicts_with_all = ["prompt", "issue", "interactive"]
    )]
    json: bool,
    /// With --file: create all tasks once more, also if the file was given before. The earlier
    /// ones stay as they are, and the file does not change them anymore.
    #[arg(
        long,
        requires = "file",
        conflicts_with_all = ["prompt", "issue", "interactive"]
    )]
    again: bool,
}

/// Creates a task in the project of the current directory and prints its ID. With
/// `interactive`, then lets the user talk to its agent. With `wait`, also waits for its
/// end and returns the exit code for it.
pub fn run(daemon: &Address, args: RunArgs) -> anyhow::Result<ExitCode> {
    let RunArgs {
        prompt,
        issue,
        interactive,
        branch,
        agent,
        scope,
        title,
        after,
        priority,
        wait,
        file,
        yes,
        json,
        again,
    } = args;
    if let Some(path) = file {
        file::run(daemon, &path, file::Options { yes, json, again })?;
        return Ok(ExitCode::SUCCESS);
    }
    if interactive {
        session::ensure_terminal()?;
    }
    let mut here = Here::open(daemon)?;
    let (prompt, issue) = with_issue(&mut here, prompt, issue)?;
    let work = if interactive {
        Work::Conversation(prompt)
    } else {
        Work::Prompt(prompt.context("the parser requires a prompt or an issue")?)
    };
    let request = Request::Run(NewTask {
        project: here.name(),
        branch,
        agent,
        scope,
        work,
        issue,
        title,
        after,
        priority,
    });
    if !wait {
        let task = create(&mut here, &request)?;
        if interactive {
            session::attach(here, task.id)?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let result = runtime.block_on(create_and_wait(here, &request));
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

/// The prompt of the task and the issue that it is from. If the user gave the `number` of
/// one, its text comes first, and then what they wrote.
fn with_issue(
    here: &mut Here,
    written: Option<String>,
    number: Option<u64>,
) -> anyhow::Result<(Option<String>, Option<Issue>)> {
    let Some(number) = number else {
        return Ok((written, None));
    };
    let request = Request::ReadIssue {
        project: here.name(),
        number,
    };
    let NamedIssue { issue, is_closed } = match here.connection.request(&request)? {
        Response::Issue(found) => found,
        other => return Err(client::unexpected(other)),
    };
    if is_closed {
        eprintln!("warning: issue #{number} is closed");
    }
    let issue = issue.cleaned();
    Ok((Some(issue.text_with(written.as_deref())), Some(issue)))
}

fn create(here: &mut Here, request: &Request) -> anyhow::Result<TaskReport> {
    let task = here.connection.request_task(request)?;
    println!("{}", said(&task, None));
    if let Some(warning) = hold::warning(&task.reason) {
        eprintln!("warning: {}", one_line(warning));
    }
    Ok(task)
}

/// Says that `task` was created, and what it does now. `name` is what its file calls it.
pub(crate) fn said(task: &TaskReport, name: Option<&str>) -> String {
    let verb = match task.state {
        TaskState::Waiting => "created",
        TaskState::Queued => "queued",
        _ => "started",
    };
    let waits = if task.state == TaskState::Waiting {
        let waits = dependency::describe(&task.held_back_by, &task.blocked_by);
        format!(", which {waits}")
    } else {
        let hold = task.turn.as_deref().and_then(Turn::same_files_hold);
        let same_files = hold.map(|hold| format!(", because {hold}"));
        let lacks = hold::lacks(&task.reason).map(|lacks| format!(", which waits for {lacks}"));
        same_files.or(lacks).unwrap_or_default()
    };
    let name = name.map_or_else(String::new, |name| format!(" \"{}\"", one_line(name)));
    format!(
        "{verb} task {}{name} on the branch {}{waits}",
        task.id,
        one_line(&task.branch)
    )
}

/// Creates the task and returns it once it has ended. The first Ctrl-C
/// interrupts the task, and the second one gives up waiting.
///
/// A task that has ended can go on by itself later. If it ended just before the daemon heard of the
/// first Ctrl-C, this returns only once the daemon has answered that too.
async fn create_and_wait(mut here: Here, request: &Request) -> anyhow::Result<TaskReport> {
    // Installed before the task exists, so that no Ctrl-C leaves it running.
    let mut interrupts =
        signal(SignalKind::interrupt()).context("could not install a signal handler")?;
    let id = create(&mut here, request)?.id;
    let project = here.name();
    let wait = Request::Wait {
        project: project.clone(),
        task: id,
    };
    let (daemon, connection) = (here.daemon.clone(), here.connection);
    let mut ended = spawn_blocking(move || host::wait(&daemon, connection, &wait));
    let mut end = None;
    let mut interrupted = false;
    let mut has_failed = false;
    // Until the daemon knows of the interrupt.
    let mut interrupting: Option<JoinHandle<anyhow::Result<()>>> = None;
    loop {
        let is_answered = interrupting.is_none();
        let is_over = |task: &mut TaskReport| is_answered || task.starts.next_start.is_none();
        if let Some(task) = end.take_if(is_over) {
            return Ok(task);
        }
        tokio::select! {
            // A Ctrl-C that is there already comes before the end.
            biased;
            told = async {
                match &mut interrupting {
                    Some(interrupting) => interrupting.await,
                    None => pending().await,
                }
            } => {
                interrupting = None;
                // The task may have ended before. What is waited for says that.
                if let Err(error) = told? {
                    let why = one_line(&format!("{error:#}"));
                    eprintln!("could not interrupt task {id}: {why}");
                    has_failed = true;
                }
            }
            _ = interrupts.recv() => {
                if interrupting.is_some() {
                    bail!(
                        "stopped waiting for task {id}, which may go on, because the daemon has \
                         not answered the interrupt"
                    );
                }
                if has_failed {
                    let stop = host::command_for(&here.daemon, &format!("task stop {id}"));
                    bail!(
                        "stopped waiting for task {id}, which may go on, because it could not be \
                         interrupted; `{stop}` stops it"
                    );
                }
                if interrupted {
                    bail!("stopped waiting for task {id}, which may still be stopping");
                }
                interrupted = true;
                eprintln!("interrupting task {id}; press Ctrl-C again to stop waiting");
                // The daemon answers nothing else on the waiting connection.
                let interrupt = Request::Interrupt {
                    project: project.clone(),
                    task: id,
                };
                let daemon = here.daemon.clone();
                let ask = move || host::interrupt(&daemon, &interrupt);
                interrupting = Some(spawn_blocking(ask));
            }
            result = &mut ended, if end.is_none() => {
                end = Some(result?.with_context(|| format!("lost track of task {id}"))?);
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
