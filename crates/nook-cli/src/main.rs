//! Command-line interface for nook.

mod board;
mod relocate;
mod remove;
mod rename;
mod run;
mod session;
mod status;
mod task;
mod terminal;

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use anyhow::Context;
use clap::builder::{NonEmptyStringValueParser, TypedValueParser};
use clap::{ArgGroup, CommandFactory, Parser, Subcommand, ValueEnum, value_parser};
use nook_client::text::{lines, one_line};
use nook_client::{self as client, EXIT_ALREADY_RUNNING};
use nook_core::Error;
use nook_core::daemon::{Daemon, DaemonError};
use nook_core::event::Verdict;
use nook_core::init::{self, Initialized, NookToml};
use nook_core::limit::{self, GateLimit};
use nook_core::logging::{self, LogSink};
use nook_core::paths::NookDir;
use nook_core::pattern::PathPattern;
use nook_core::project::{DisplayName, Project, Registration, Registry};
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::MergeMethod;
use nook_core::task::{TaskId, TaskTitle};
use rustix::process::{Pid, Signal, getpid, kill_process, setsid, test_kill_process};

use crate::task::LogChoice;

// The exit codes of `nook run --wait`, which `RUN_EXIT_CODES` documents. They
// differ from 1 (any other error), 2 (wrong usage), and 3.
const EXIT_TASK_FAILED: u8 = 4;
const EXIT_TASK_ERROR: u8 = 5;
const EXIT_TASK_NEEDS_REVIEW: u8 = 6;

/// Names a process that the daemon does not outlive. Only tests set it, so that a
/// test that is killed leaves no daemon behind.
const STOP_WITH_PID: &str = "NOOK_STOP_WITH_PID";

/// The environment variable with how often the daemon asks GitHub about the pull
/// requests, in milliseconds. Only for tests.
const FOLLOW_EVERY: &str = "NOOK_FOLLOW_EVERY_MS";

/// How often the daemon checks whether the process of [`STOP_WITH_PID`] is there.
const STOP_WITH_INTERVAL: Duration = Duration::from_millis(500);

const RUN_EXIT_CODES: &str = "\
Exit codes:
  0  The task passed. Without --wait: the task was created. With --interactive:
     you left the session or it ended, whatever the result of the task.
  1  Nook could not create the task or wait for it.
  2  The command line is not valid.
  4  With --wait: the task failed, because a check failed or timed out.
  5  With --wait: the task ended in an error, or it was interrupted.
  6  With --wait: no check failed, but the task needs review.";

const WITHOUT_COMMAND: &str = "\
Without a command, nook opens the board, in any directory. It begins with the
project of the current directory, or else with the one whose board was open last.
That needs a terminal for both input and output. Without one, it prints this help.";

#[derive(Debug, Parser)]
#[command(name = "nook", version = nook_core::VERSION, about, after_help = WITHOUT_COMMAND)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Register the current repository as a project.
    ///
    /// Creates a template nook.toml at the root of the working tree if there
    /// is none. An existing one is never changed. No template is created if
    /// ~/.nook/nook.toml, which applies to every project, already has an agent
    /// and a gate.
    ///
    /// The project is shown under the name of the folder unless you give a
    /// name. The name can be changed later with `nook project rename`.
    Init {
        /// The name to show for the project [default: the name of the folder].
        ///
        /// It may be any text without control characters, and other projects
        /// may have the same name.
        name: Option<DisplayName>,
    },
    /// Run a coding agent on a task in the current project.
    ///
    /// Prints the ID of the task and returns at once, unless --interactive or
    /// --wait is given. The daemon runs the agent and then the checks, on a branch
    /// and in a worktree of their own.
    #[command(after_help = RUN_EXIT_CODES)]
    Run {
        /// What the agent is asked to do. Optional with --interactive and with
        /// --issue, where it comes after the text of the issue.
        #[arg(
            value_parser = NonEmptyStringValueParser::new(),
            required_unless_present_any = ["interactive", "issue"]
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
        /// or with --issue a free name after the title of the issue].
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
        /// the agent is not told about it. Patterns are written as in [[protect]]
        /// of nook.toml. Put them in quotes, so that the shell does not expand
        /// them.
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
        /// Wait until the task ends and print the result.
        ///
        /// Ctrl-C interrupts the task, or cancels it if it is still queued. A
        /// second Ctrl-C stops waiting for it to end.
        #[arg(long)]
        wait: bool,
    },
    /// Show the tasks of the current project.
    ///
    /// Lists every open task with its state, its branch, and the reason for the
    /// state, and says how many are closed: merged, cleaned, or dropped. With a task ID,
    /// open or closed, shows the agent, the scope, what you wrote, the
    /// whole text that the agent got if it differs, the notes that it left for you,
    /// the check results, why the task needs review, the changed files, and the log
    /// files of that task. `nook task message` prints the last message of the agent.
    ///
    /// The exit code does not depend on the state of a task.
    Status {
        /// The ID of the task to show.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: Option<TaskId>,
        /// List the closed tasks instead. The reason of a dropped one is your note.
        #[arg(long, conflicts_with = "task_id")]
        closed: bool,
        /// Print JSON, in the shape that docs/status-json.md describes. The list
        /// has every task, unless you give --closed.
        #[arg(long)]
        json: bool,
    },
    /// Manage the registered projects.
    Project {
        #[command(subcommand)]
        action: ProjectCommand,
    },
    /// Manage the tasks of the current project.
    Task {
        #[command(subcommand)]
        action: TaskCommand,
    },
    /// Manage the nook daemon.
    Daemon {
        #[command(subcommand)]
        action: DaemonCommand,
    },
}

#[derive(Debug, Subcommand)]
enum ProjectCommand {
    /// Change the name that is shown for the project.
    ///
    /// Nothing else changes: a task that runs goes on, and its logs, worktree,
    /// and database stay where they are.
    Rename {
        /// The new name. It may be any text without control characters, and
        /// other projects may have the same name.
        name: DisplayName,
    },
    /// Remove a project from nook, which only forgets it.
    ///
    /// The repository, its branches, the worktrees, and everything under ~/.nook
    /// stay. Run `nook init` in the repository to get the project back with its
    /// tasks.
    ///
    /// It is refused while a task of the project is queued or active.
    Remove {
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
    },
    /// Use the current repository for a project whose repository was moved.
    ///
    /// Run it in the new place of the repository. The project keeps its names,
    /// its tasks, and their logs, and the worktrees of its tasks work again.
    Relocate {
        /// The name that is shown for the project, or its internal name if
        /// several have the same.
        project: String,
    },
}

#[derive(Debug, Subcommand)]
enum TaskCommand {
    /// Talk to the agent of a task that runs interactively.
    ///
    /// `nook run --interactive` starts one, and so does a conversation in the
    /// terminal UI.
    ///
    /// Shows the terminal of the agent as it is now. Several terminals can be
    /// attached to one task. All show the same, each can type, and the agent gets
    /// the window size of the one that was attached or resized last.
    ///
    /// Every key goes to the agent, except ctrl+g: ctrl+g and then q leaves the
    /// agent running, and ctrl+g twice sends ctrl+g. If the
    /// agent has not started yet, waits until it does.
    Attach {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
    },
    /// Print what a step of a task printed, or list the steps that have a log.
    ///
    /// A step is setup, the agent, or a check. Only its standard output is
    /// printed, unless you give --stderr.
    ///
    /// If the output is a terminal, control characters are shown escaped,
    /// because the log comes from the agent. Otherwise every byte is printed as
    /// it is, for example into a pager: `nook task log 1 agent | less`.
    Log {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// `setup`, `agent`, the name of a check, or the ID of a step such as
        /// `check-1`, or `run-2/check-1` for the second run [default: list the
        /// steps].
        step: Option<String>,
        /// The number of the run [default: the latest run that has the step].
        #[arg(long, value_name = "N", requires = "step")]
        run: Option<u32>,
        /// Print the standard error of the step instead.
        #[arg(long, requires = "step")]
        stderr: bool,
        /// Go on printing what is added until the step ends.
        #[arg(long, requires = "step")]
        follow: bool,
    },
    /// Print the last message of the agent of a task.
    ///
    /// Nobody can answer an agent that runs without a conversation, so this is where it
    /// says what it found. If it left a note for you there, the task needs review, and
    /// `nook status` shows the note. `nook task approve` says that you have read it.
    ///
    /// The last message is the end of what the agent printed, at most 16 KiB. Escape
    /// sequences are left out. `nook task log 1 agent` prints everything.
    Message {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// The number of the run [default: the latest run that has a last message].
        #[arg(long, value_name = "N")]
        run: Option<u32>,
    },
    /// Print what a task changed, as a patch against its base commit.
    ///
    /// This is the diff that the checks get as `NOOK_DIFF`. It exists once the
    /// agent has exited with code 0 and its changes are committed.
    ///
    /// If the output is a terminal, control characters are shown escaped.
    /// Otherwise `git apply` accepts it on the base commit.
    Diff {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// Print the changed files with their line counts instead.
        #[arg(long)]
        stat: bool,
    },
    /// Approve a task that needs review, so that it passes.
    ///
    /// One decision covers the whole task, with every signal it has. Nook
    /// records that you approved it, with your reason if you give one, and the
    /// commit that the checks ran against. If the agent left a note for you, this says
    /// that you have read it.
    ///
    /// Approving merges nothing. It is refused if the task branch no longer
    /// points to the commit that was checked.
    Approve {
        /// The ID of the task to approve.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// Why you approve the task.
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        reason: Option<String>,
    },
    /// Reject a task that needs review, so that it fails.
    ///
    /// One decision covers the whole task, with every signal it has. Nook
    /// records that you rejected it, with your reason, and the commit that the
    /// checks ran against.
    ///
    /// A rejected task is Failed and keeps its worktree and branch, until you
    /// retry, drop, or clean it.
    Reject {
        /// The ID of the task to reject.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// Why you reject the task.
        #[arg(long, required = true, value_parser = NonEmptyStringValueParser::new())]
        reason: String,
    },
    /// Stop an active task, so that it ends in an error.
    ///
    /// Stops setup, the agent, or the check that runs, with every process in
    /// its process group, and waits until the task has ended. Processes that
    /// ignore SIGTERM are killed after 5 seconds. The next queued task then
    /// starts.
    ///
    /// The task keeps its worktree and branch, until you drop or clean it. A
    /// queued task is cancelled with `nook task drop` instead.
    Stop {
        /// The ID of the task to stop.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
    },
    /// Run the checks of a task again on the commit that was checked.
    ///
    /// The agent does not run again. Nook reads `nook.toml` and
    /// `~/.nook/nook.toml` again, except for `[worktree]`, which the worktree
    /// was prepared with, so a fixed check command is used and a new `[[gate]]`
    /// runs. Every check runs, and the state of the task is decided as for a new
    /// task.
    ///
    /// A task whose check has another result than in an earlier run on the same
    /// commit, command, and environment needs review and cannot pass without
    /// you: running checks until they pass would hide a flaky test. `nook status`
    /// shows the signal, and the logs of every run stay.
    ///
    /// Only a task that needs review, failed, or ended in an error is rechecked,
    /// and not one that you rejected. It is refused, and nothing changes, if it
    /// has no recorded commit, if its branch is gone or points to another commit,
    /// if its worktree is gone or has changes, or if no slot is free. A recheck
    /// never waits in the queue.
    ///
    /// A gate that reached its limit in the last run can get more time with
    /// `--more-time`. Then only the gates that did not finish run again, each with
    /// twice its last limit or the one given with `--limit`, and the others keep
    /// their results. The limits are for this task only, and `nook.toml` stays as it
    /// is. A gate that goes on gets the files of its stopped run in
    /// `NOOK_STOPPED_CHECK_DIR`, if the commit, the command and the environment are
    /// the same.
    ///
    /// Returns at once. Follow the task with `nook status`.
    Recheck {
        /// The ID of the task to check again.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// Run again only the gates that did not finish, with twice their last limit.
        #[arg(long)]
        more_time: bool,
        /// The limit of a gate that did not finish, such as `mutants=90m`, instead of
        /// twice its last one. Implies `--more-time`. Can be given more than once.
        #[arg(long = "limit", value_name = "GATE=LIMIT", value_parser = gate_limit)]
        limits: Vec<GateLimit>,
    },
    /// Run the agent of a task again, on top of what it already did.
    ///
    /// The agent runs in the same worktree and on the same branch. Earlier
    /// commits stay, and so do changes that the agent or you left there: what is
    /// not committed is committed after the agent. Then every check runs as for a
    /// new task, and the whole change since the task began is judged.
    ///
    /// Nook reads `nook.toml` and `~/.nook/nook.toml` again, except for
    /// `[worktree]`, which the worktree was prepared with. If setup or another
    /// part of the preparation failed, `[worktree]` is read again too and the
    /// preparation runs again.
    ///
    /// Only a task that failed, ended in an error, or was dropped is retried. A
    /// dropped one gets a new worktree from its branch, which is prepared like the
    /// first one. Reject a task that needs review first. It is refused, and
    /// nothing changes, if the branch is gone, if the worktree of a task that was
    /// not dropped is gone, or if another branch is checked out in it.
    ///
    /// Returns at once. If no slot is free, the task waits in the queue, and
    /// `nook task drop` cancels it. Follow the task with `nook status`. A task
    /// that `nook run --interactive` started is interactive again: talk to the
    /// agent with `nook task attach`.
    Retry {
        /// The ID of the task to run again.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// What to add to what you asked for. The agent gets the first prompt, with the
        /// text of the issue if there is one, then what you added in earlier retries,
        /// and this last [default: only the first prompt again].
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        prompt: Option<String>,
        /// The name of an agent in nook.toml or ~/.nook/nook.toml [default: the
        /// agent of the last run].
        #[arg(long, value_name = "NAME")]
        agent: Option<String>,
    },
    /// Push a passed task and open its pull request on GitHub.
    ///
    /// Nook does this on its own when a task passes. Use this command if that is
    /// turned off with `auto = false` under `[pull_request]`, if it failed, or if
    /// the pull request was closed and you want another one.
    ///
    /// Prints the repository, the branch, the number of commits, the title, and the
    /// text, which has your prompt in a closed block, and then pushes without asking. The last line is the address of the pull
    /// request. If the branch already has an open one, the commits go to that one, and
    /// its title and text stay.
    ///
    /// Only the commit that the checks ran on is pushed. It is refused, and nothing is
    /// pushed, if the task is not Passed, if its branch has moved since the checks ran,
    /// or if the pull request already has every commit. Nothing is forced, and nothing
    /// is merged.
    ///
    /// It needs a remote `origin` on github.com and the GitHub CLI, `gh`, with a login.
    Pr {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// The title of a new pull request [default: the title of `nook run --title`,
        /// or else the first line of what you wrote for the task].
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        title: Option<String>,
        /// Open a new pull request as a draft.
        #[arg(long)]
        draft: bool,
        /// Print only JSON, in the shape that docs/status-json.md describes.
        #[arg(long)]
        json: bool,
    },
    /// Merge the open pull request of a task on GitHub.
    ///
    /// Nook never does this on its own. The command does not ask, so it has to name the
    /// pull request with `--pr`, and is refused without it. Prints the pull request, the
    /// base branch, the commit, its checks, its review, and the way of merging, and then
    /// merges. A merge cannot be undone.
    ///
    /// It is refused, and nothing is merged, if the pull request is not that of the
    /// task, if a check failed or still runs, if a request for changes has no answer, if
    /// there is a conflict, or if GitHub refuses. There is no way around that. Only the
    /// commit that the checks of Nook ran on is merged, so a push in between stops it.
    ///
    /// Nook then closes the task and removes its worktree. The branch on GitHub is left
    /// to the settings of the repository.
    ///
    /// It needs the GitHub CLI, `gh`, with a login.
    Merge {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// The number of the pull request that you want to merge.
        #[arg(long, value_name = "NUMBER")]
        pr: Option<u64>,
        /// How to merge it, if the repository allows that [default: the default of the
        /// repository, or else a merge commit].
        #[arg(long, value_enum)]
        method: Option<Method>,
    },
    /// Close the open pull request of a task on GitHub without a merge.
    ///
    /// Does not ask, because a closed pull request can be opened again on GitHub. The
    /// task, its worktree, and its branches stay, and the task needs you: let its agent do
    /// it again, or drop it.
    ///
    /// It needs the GitHub CLI, `gh`, with a login.
    ClosePr {
        /// The ID of the task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// Why you close it. It becomes a comment on the pull request.
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        reason: Option<String>,
    },
    /// Give up a task that is queued or has ended.
    ///
    /// Removes the worktree and keeps the branch and the logs. What is not
    /// committed in the worktree is committed to the branch first, and the command
    /// prints the commit. Ignored files, such as build output, are deleted.
    ///
    /// It is refused, and the worktree stays, if a file that Nook copied into it
    /// was edited, because Nook does not commit those, or if another branch is
    /// checked out in it. Stop an active task first.
    ///
    /// `nook status --closed` lists the task, and `nook task retry` runs it again
    /// from its branch. Use `nook task clean` after you merged the branch.
    Drop {
        /// The ID of the task to drop.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
        /// Why you drop it.
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        note: Option<String>,
    },
    /// Remove the worktree of a finished task, or cancel a queued task.
    ///
    /// This is for a task that you are done with, for example after you merged its
    /// branch. `nook task drop` gives one up, and can be undone.
    ///
    /// A task that is queued for a retry is cancelled, and its worktree is
    /// removed as for a finished one.
    ///
    /// The branch is deleted only if it is merged into the base branch. A
    /// worktree with uncommitted changes is not removed, and an active task
    /// cannot be cleaned. The logs of the task are kept until
    /// `nook task delete-logs` deletes them.
    Clean {
        /// The ID of the task to clean.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: TaskId,
    },
    /// Delete the logs of a closed task, or of every closed task.
    ///
    /// A task is closed once its pull request is merged, or it is cleaned or dropped.
    ///
    /// The logs hold the output of setup, the agent, and the checks. What
    /// `nook status` shows of the task besides them is kept.
    #[command(group = ArgGroup::new("target").required(true).args(["task_id", "all"]))]
    DeleteLogs {
        /// The ID of the closed task.
        #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
        task_id: Option<TaskId>,
        /// Delete the logs of every closed task of the current project.
        #[arg(long)]
        all: bool,
    },
}

/// How a pull request is merged, as GitHub calls it.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum Method {
    /// With a merge commit.
    Merge,
    /// As one new commit.
    Squash,
    /// With every commit made again on top of the base branch.
    Rebase,
}

impl From<Method> for MergeMethod {
    fn from(method: Method) -> Self {
        match method {
            Method::Merge => Self::Merge,
            Method::Squash => Self::Squash,
            Method::Rebase => Self::Rebase,
        }
    }
}

#[derive(Debug, Subcommand)]
enum DaemonCommand {
    /// Run the daemon in the foreground until it receives SIGTERM or SIGINT.
    ///
    /// Only one daemon runs per data directory. Commands that need the daemon
    /// start it in the background when none runs.
    ///
    /// Exits with code 3 when another daemon already runs.
    Run {
        /// Leave the terminal: move to a session of its own.
        #[arg(long, hide = true)]
        new_session: bool,
    },
    /// Make sure a daemon of this version runs, and start one if none does.
    Start,
    /// Stop the daemon and wait until it has stopped.
    ///
    /// Active tasks are stopped and end in an error. Queued tasks stay queued
    /// and start with the next daemon. Also stops a daemon of another version.
    Stop,
}

/// Reads `--limit`: the name of a gate, `=`, and a limit such as `90m`.
fn gate_limit(text: &str) -> Result<GateLimit, String> {
    let Some((name, given)) = text.split_once('=') else {
        return Err(format!(
            "expected GATE=LIMIT, such as mutants=90m, not {text:?}"
        ));
    };
    if name.is_empty() {
        return Err(format!("the name of the gate is missing in {text:?}"));
    }
    Ok(GateLimit {
        name: name.to_owned(),
        timeout: limit::parse(given)?,
    })
}

fn main() -> ExitCode {
    let error = match run() {
        Ok(code) => return code,
        Err(error) => error,
    };
    // The standard error of a daemon that runs in the background may be
    // closed, and `eprintln!` would panic on that.
    let _ = writeln!(io::stderr(), "Error: {}", lines(&format!("{error:?}")));
    match error.downcast_ref::<Error>() {
        Some(Error::Daemon(DaemonError::DaemonAlreadyRunning { .. })) => {
            ExitCode::from(EXIT_ALREADY_RUNNING)
        }
        _ => ExitCode::FAILURE,
    }
}

fn run() -> anyhow::Result<ExitCode> {
    match Cli::parse().command {
        None => return open_board_or_help(),
        Some(Command::Init { name }) => init(name)?,
        Some(Command::Run {
            prompt,
            issue,
            interactive: true,
            branch,
            agent,
            scope,
            title,
            wait: _,
        }) => run::run_interactive(prompt, issue, branch, agent, scope, title)?,
        Some(Command::Run {
            prompt,
            issue,
            interactive: false,
            branch,
            agent,
            scope,
            title,
            wait,
        }) => return run::run(prompt, issue, branch, agent, scope, title, wait),
        Some(Command::Status {
            task_id,
            closed,
            json,
        }) => status::status(task_id, closed, json)?,
        Some(Command::Project {
            action: ProjectCommand::Rename { name },
        }) => rename::rename(name)?,
        Some(Command::Project {
            action: ProjectCommand::Remove { project },
        }) => remove::remove(project.as_deref())?,
        Some(Command::Project {
            action: ProjectCommand::Relocate { project },
        }) => relocate::relocate(&project)?,
        Some(Command::Task { action }) => run_task_command(action)?,
        Some(Command::Daemon {
            action: DaemonCommand::Run { new_session },
        }) => run_daemon(new_session)?,
        Some(Command::Daemon {
            action: DaemonCommand::Start,
        }) => start_daemon()?,
        Some(Command::Daemon {
            action: DaemonCommand::Stop,
        }) => stop_daemon()?,
    }
    Ok(ExitCode::SUCCESS)
}

fn run_task_command(action: TaskCommand) -> anyhow::Result<()> {
    match action {
        TaskCommand::Log {
            task_id,
            step,
            run,
            stderr,
            follow,
        } => {
            let choice = step.map(|step| LogChoice {
                step,
                run,
                stderr,
                follow,
            });
            task::log(task_id, choice)
        }
        TaskCommand::Attach { task_id } => task::attach(task_id),
        TaskCommand::Message { task_id, run } => task::message(task_id, run),
        TaskCommand::Diff { task_id, stat } => task::diff(task_id, stat),
        TaskCommand::Approve { task_id, reason } => {
            task::decide(task_id, Verdict::Approved { reason })
        }
        TaskCommand::Reject { task_id, reason } => {
            task::decide(task_id, Verdict::Rejected { reason })
        }
        TaskCommand::Stop { task_id } => task::stop(task_id),
        TaskCommand::Recheck {
            task_id,
            more_time,
            limits,
        } => task::recheck(task_id, more_time, limits),
        TaskCommand::Retry {
            task_id,
            prompt,
            agent,
        } => task::retry(task_id, prompt, agent),
        TaskCommand::Pr {
            task_id,
            title,
            draft,
            json,
        } => task::open_pull_request(task_id, title, draft, json),
        TaskCommand::Merge {
            task_id,
            pr,
            method,
        } => task::merge(task_id, pr, method.map(MergeMethod::from)),
        TaskCommand::ClosePr { task_id, reason } => task::close_pull_request(task_id, reason),
        TaskCommand::Drop { task_id, note } => task::drop_task(task_id, note),
        TaskCommand::Clean { task_id } => task::clean(task_id),
        // The parser makes sure that the ID is missing only with `--all`.
        TaskCommand::DeleteLogs { task_id, all: _ } => task::delete_logs(task_id),
    }
}

/// Opens the board if input and output are a terminal, and prints the help
/// otherwise, so a script that runs `nook` gets the commands and no screen.
fn open_board_or_help() -> anyhow::Result<ExitCode> {
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        return board::open();
    }
    let help = Cli::command().render_help();
    match write!(io::stdout(), "{help}") {
        // The reader, such as `head`, has seen enough.
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {}
        result => result.context("could not print the help")?,
    }
    Ok(ExitCode::SUCCESS)
}

/// The project of the current directory.
fn current_project(registry: &Registry) -> anyhow::Result<Project> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    Ok(registry.resolve(&dir)?)
}

/// Registers the current repository and creates its `nook.toml` if it is missing
/// and `~/.nook/nook.toml` does not already have an agent and a gate. The
/// template would replace those.
///
/// Running it again succeeds if it gives no name or the name that the project
/// has, so that a run that stopped between the two steps can be completed.
fn init(name: Option<DisplayName>) -> anyhow::Result<()> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let nook = NookDir::from_home()?;
    let Initialized {
        registration,
        nook_toml,
    } = init::init(&nook, &dir, name.clone())?;
    match registration {
        Registration::Added(project) => println!(
            "registered {} as the project \"{}\"",
            one_line(&project.git_dir.to_string_lossy()),
            one_line(project.display_name.as_str())
        ),
        Registration::Restored(project) => println!(
            "registered {} again as the project \"{}\", with the tasks it had",
            one_line(&project.git_dir.to_string_lossy()),
            one_line(project.display_name.as_str())
        ),
        Registration::AlreadyRegistered(project) => {
            if name.is_some_and(|name| name != project.display_name) {
                anyhow::bail!(
                    "{} is already registered as the project \"{}\"; \
                     to change the name, run `nook project rename <name>`",
                    project.git_dir.display(),
                    project.display_name
                );
            }
            println!(
                "{} is already registered as the project \"{}\"",
                one_line(&project.git_dir.to_string_lossy()),
                one_line(project.display_name.as_str())
            );
        }
    }
    match nook_toml? {
        NookToml::NotNeeded => println!(
            "created no nook.toml, because ~/.nook/nook.toml has an agent and a gate\n\
             To change a setting for this project, commit a nook.toml to the default branch."
        ),
        NookToml::Created(path) => println!(
            "created {}\n\
             Review it, then commit it to the default branch. Nook reads it only from there.",
            path.display()
        ),
        NookToml::Kept(path) => println!("kept the existing {}", path.display()),
        NookToml::Untouched => unreachable!("a different name was refused above"),
    }
    Ok(())
}

/// Makes sure a daemon of this protocol version runs, and says so.
fn start_daemon() -> anyhow::Result<()> {
    let mut connection = client::connect(&NookDir::from_home()?)?;
    let response = connection.request(&Request::Ping)?;
    anyhow::ensure!(
        response == Response::Pong,
        "the daemon answered a ping with {response:?}"
    );
    println!(
        "the nook daemon is running (version {}, protocol {})",
        connection.version, connection.protocol
    );
    Ok(())
}

/// Stops the daemon if one runs, and says whether one did.
fn stop_daemon() -> anyhow::Result<()> {
    if client::stop_daemon(&NookDir::from_home()?)? {
        println!("stopped the nook daemon");
    } else {
        println!("no nook daemon was running");
    }
    Ok(())
}

/// Sends this process `SIGTERM` once the process that [`STOP_WITH_PID`] names is
/// gone. Does nothing if the variable is not set.
fn stop_with_test() -> anyhow::Result<()> {
    let Some(value) = std::env::var_os(STOP_WITH_PID) else {
        return Ok(());
    };
    let test = value
        .to_str()
        .and_then(|value| value.parse().ok())
        .and_then(Pid::from_raw)
        .with_context(|| format!("{STOP_WITH_PID} is not a process ID: {}", value.display()))?;
    thread::spawn(move || {
        while test_kill_process(test).is_ok() {
            thread::sleep(STOP_WITH_INTERVAL);
        }
        // A process can always signal itself.
        let _ = kill_process(getpid(), Signal::TERM);
    });
    Ok(())
}

/// How often to ask GitHub, if [`FOLLOW_EVERY`] says it.
fn follow_interval() -> anyhow::Result<Option<Duration>> {
    let Some(value) = std::env::var_os(FOLLOW_EVERY) else {
        return Ok(None);
    };
    let millis = value.to_str().and_then(|value| value.parse().ok());
    millis
        .map(|millis| Some(Duration::from_millis(millis)))
        .with_context(|| {
            format!(
                "{FOLLOW_EVERY} is not a number of milliseconds: {}",
                value.display()
            )
        })
}

/// Runs the daemon in the foreground, logging to `daemon.log` in the data
/// directory. With `new_session`, it first leaves the terminal it was started
/// from, so that no login shell, agent, or check can read from it.
fn run_daemon(new_session: bool) -> anyhow::Result<()> {
    if new_session {
        setsid().context("could not start a new session")?;
    }
    stop_with_test()?;
    let follow_interval = follow_interval()?;
    let nook = NookDir::from_home()?;
    nook.create()
        .with_context(|| format!("could not create {}", nook.root().display()))?;
    logging::init(LogSink::File(nook.daemon_log()))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("could not start the async runtime")?;
    let result = runtime.block_on(async {
        let mut daemon = Daemon::start(&nook).await?;
        if let Some(interval) = follow_interval {
            daemon = daemon.follow_every(interval);
        }
        daemon.run().await
    });
    // Dropping the runtime would wait for a git command that hangs.
    runtime.shutdown_background();
    Ok(result?)
}
