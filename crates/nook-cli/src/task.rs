mod by_hand;
pub mod change;
pub mod fix;
pub mod history;
pub mod hold_merge;
pub mod log;
pub mod no_resume;
pub mod prompt;
pub mod pull_request;
pub mod resume;

use std::path::Path;

use anyhow::bail;
use clap::builder::NonEmptyStringValueParser;
use clap::{ArgGroup, Subcommand};
use nook_client::text::{lines, one_line};
use nook_client::{self as client, Address};
use nook_core::records::status::TaskReport;
use nook_core::records::task::{TaskId, TaskState};
use nook_core::run::worktree::{DropOutcome, Ended, KeptBecause, Outcome};
use nook_core::service::protocol::{Request, Response};
use nook_core::service::task_text::TaskText;
use nook_protocol::dependency;
use nook_protocol::event::Verdict;
use nook_protocol::limit::{self, GateLimit};

use crate::terminal::{self, Copier};
use crate::{Here, host, session, status};

/// The commands about the tasks of the current project, in the order of the help. A
/// variant that holds the options of a command has no documentation here: it would
/// replace the help that the type has.
#[derive(Debug, Subcommand)]
pub enum TaskCommand {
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
        task_id: TaskId,
    },
    History(history::HistoryArgs),
    Log(log::LogArgs),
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
        task_id: TaskId,
        /// Print the changed files with their line counts instead.
        #[arg(long)]
        stat: bool,
    },
    /// Approve a task that needs review, so that it passes.
    ///
    /// One decision covers the whole task, with every signal it has. nook
    /// records that you approved it, with your reason if you give one, and the
    /// commit that the checks ran against. If the agent left a note for you, this says
    /// that you have read it.
    ///
    /// Approving merges nothing. It is refused if the task branch no longer
    /// points to the commit that was checked.
    Approve {
        /// The ID of the task to approve.
        task_id: TaskId,
        /// Why you approve the task.
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        reason: Option<String>,
    },
    /// Reject a task that needs review, so that it fails.
    ///
    /// One decision covers the whole task, with every signal it has. nook
    /// records that you rejected it, with your reason, and the commit that the
    /// checks ran against.
    ///
    /// Your notes on lines of the changes that are not settled go along with the
    /// reason. With such a note, you need no reason.
    ///
    /// A rejected task is Failed and keeps its worktree and branch, until you
    /// retry, drop, or clean it.
    Reject {
        /// The ID of the task to reject.
        task_id: TaskId,
        /// Why you reject the task.
        #[arg(long, value_parser = NonEmptyStringValueParser::new())]
        reason: Option<String>,
    },
    /// Stop an active task, so that it ends in an error.
    ///
    /// Stops setup, the agent, or the check that runs, with every process in
    /// its process group, and waits until the task has ended. Processes that
    /// ignore SIGTERM are killed after 5 seconds. The next queued task then
    /// starts.
    ///
    /// A conversation about a task that had stopped is no error if nothing happened in it: the task
    /// is as it was before. If something else needs a look, its gates run at once. Stop the task
    /// again to end those.
    ///
    /// The task keeps its worktree and branch, until you drop or clean it. A
    /// waiting or queued task is cancelled with `nook task drop` instead.
    Stop {
        /// The ID of the task to stop.
        task_id: TaskId,
    },
    /// Run the checks of a task again, also on commits that you added to its branch.
    ///
    /// The agent does not run again. nook reads `nook.toml` and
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
    /// If you committed something in the worktree of the task since, the checks run
    /// on that, and it becomes the commit of the task. The command names the commits
    /// first. It asks if the branch does not have the commit anymore that was checked,
    /// or if nook cannot tell that a person made the new ones. What you decided about
    /// the task before does not count for them.
    ///
    /// Only a task that needs review, failed, or ended in an error is rechecked,
    /// and not one that you rejected. With new commits, it can also have passed or be
    /// rejected. It is refused, and nothing changes, if it has no recorded commit, if
    /// its branch is gone or is not checked out in its worktree, if its worktree is
    /// gone or has changes that are not committed, or if no slot is free. A recheck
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
        task_id: TaskId,
        /// Run again only the gates that did not finish, with twice their last limit.
        #[arg(long)]
        more_time: bool,
        /// The limit of a gate that did not finish, such as `mutants=90m`, instead of
        /// twice its last one. Implies `--more-time`. Can be given more than once.
        #[arg(long = "limit", value_name = "GATE=LIMIT", value_parser = gate_limit)]
        limits: Vec<GateLimit>,
        /// Do not ask before new commits are taken over.
        #[arg(long)]
        yes: bool,
    },
    /// Bring the present commits of the earlier tasks into a task, and check it again.
    ///
    /// A task that started from the changes of others rests on the commits that they
    /// had then. If one of them was fixed or run again since, or its pull request was
    /// merged with a squash, this merges what it has now into the branch of the task.
    /// Nothing is rewritten, and the agent does not run. Then every check runs, and
    /// the state is decided as for a new task.
    ///
    /// Only a task that needs review, passed, or failed is updated, and not one that
    /// you rejected. It is refused, and nothing changes, if there is nothing to bring
    /// in, if the worktree has changes, or if no slot is free. If the changes conflict,
    /// the task stays as it is, and `nook task fix` lets its agent solve them.
    ///
    /// Returns at once. Follow the task with `nook status`.
    Update {
        /// The ID of the task to update.
        task_id: TaskId,
    },
    Resume(resume::ResumeArgs),
    NoResume(no_resume::NoResumeArgs),
    /// Run the agent of a task again, on top of what it already did.
    ///
    /// The agent starts a new conversation, so it remembers nothing of the earlier
    /// ones: `nook task resume` lets it go on in the last one.
    ///
    /// The agent runs in the same worktree and on the same branch. Earlier
    /// commits stay, and so do changes that the agent or you left there: what is
    /// not committed is committed after the agent. Then every check runs as for a
    /// new task, and the whole change since the task began is judged.
    ///
    /// nook reads `nook.toml` and `~/.nook/nook.toml` again, except for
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
        task_id: TaskId,
        /// What to add to what you asked for. The agent gets the first prompt, with the
        /// text of the issue if there is one, then what you added in earlier retries,
        /// and this last [default: only the first prompt again, or what you wrote
        /// last if no agent got it yet].
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        prompt: Option<String>,
        /// The name of an agent in nook.toml or ~/.nook/nook.toml [default: the
        /// agent of the last run].
        #[arg(long, value_name = "NAME")]
        agent: Option<String>,
    },
    Fix(fix::FixArgs),
    Change(change::ChangeArgs),
    Prompt(prompt::PromptArgs),
    Pr(pull_request::PrArgs),
    Merge(pull_request::MergeArgs),
    HoldMerge(hold_merge::HoldMergeArgs),
    ClosePr(pull_request::ClosePrArgs),
    /// Give up a task that is waiting or queued, or has ended.
    ///
    /// Removes the worktree and keeps the branch, and the logs until 20 more tasks
    /// are closed. What is not committed in the worktree is committed to the branch
    /// first, and the command prints the commit. Ignored files, such as build output, are deleted.
    ///
    /// It is refused, and the worktree stays, if a file that nook copied into it
    /// was edited, because nook does not commit those, or if another branch is
    /// checked out in it. Stop an active task first, and wait for one that is
    /// being pushed.
    ///
    /// The tasks that wait for it need you then, and the command names them: take this one
    /// away from each with `nook task change`, or drop it too. They also go on once you retry
    /// this one and it passes.
    ///
    /// `nook status --closed` lists the task, and `nook task retry` runs it again
    /// from its branch. Use `nook task clean` after you merged the branch.
    Drop {
        /// The ID of the task to drop.
        task_id: TaskId,
        /// Why you drop it.
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        note: Option<String>,
    },
    /// Remove the worktree of a finished task, or cancel a waiting or queued task.
    ///
    /// This is for a task that you are done with, for example after you merged its
    /// branch. `nook task drop` gives one up, and can be undone.
    ///
    /// A task that is waiting or queued for a retry is cancelled, and its worktree is
    /// removed as for a finished one. A cleaned task never passes, so the tasks that wait
    /// for it need you, and the command names them: take this one away from each with
    /// `nook task change`, or drop it too.
    ///
    /// The branch is deleted only if it is merged into the base branch. A
    /// worktree with uncommitted changes is not removed, and a task that is
    /// active or being pushed cannot be cleaned. The logs of the task are kept until
    /// `nook task delete-logs` deletes them, or 20 more tasks are closed.
    ///
    /// A task whose pull request was merged is closed as merged, as nook does by itself, unless
    /// its last checked commit is not the one that was pushed, or it ended in an error. Changes
    /// that are not committed are then committed to its branch, and the worktree is removed. The
    /// branch is deleted if its last commit is the one that GitHub merged. Otherwise it stays, for
    /// example because of such changes, and the command says why.
    Clean {
        /// The ID of the task to clean.
        task_id: TaskId,
    },
    /// Delete the logs of a closed task, or of every closed task.
    ///
    /// A task is closed once its pull request is merged, or it is cleaned or dropped.
    ///
    /// The logs hold the output of setup, the agent, the checks, and the
    /// teardown. What `nook status` shows of the task besides them is kept.
    #[command(group = ArgGroup::new("target").required(true).args(["task_id", "all"]))]
    DeleteLogs {
        /// The ID of the closed task.
        task_id: Option<TaskId>,
        /// Delete the logs of every closed task of the current project.
        #[arg(long)]
        all: bool,
    },
}

pub fn run(daemon: &Address, command: TaskCommand) -> anyhow::Result<()> {
    if matches!(command, TaskCommand::Attach { .. }) {
        session::ensure_terminal()?;
    }
    let mut here = Here::open(daemon)?;
    let project = here.name();
    match command {
        TaskCommand::Attach { task_id } => return session::attach(here, task_id),
        TaskCommand::History(args) => return history::history(&mut here, &args),
        TaskCommand::Log(args) => return log::log(&mut here, args),
        TaskCommand::Message { task_id, run } => return message(&mut here, task_id, run),
        TaskCommand::Diff { task_id, stat } => return diff(&mut here, task_id, stat),
        TaskCommand::Approve { task_id, reason } => {
            decide(&mut here, task_id, Verdict::Approved { reason })?;
            println!("approved task {task_id}");
        }
        TaskCommand::Reject { task_id, reason } => {
            let reason = reason.unwrap_or_default();
            decide(&mut here, task_id, Verdict::Rejected { reason })?;
            println!("rejected task {task_id}");
        }
        TaskCommand::Stop { task_id } => return stop(&mut here, task_id),
        TaskCommand::Recheck {
            task_id,
            more_time,
            limits,
            yes,
        } => return recheck(&mut here, task_id, more_time, limits, yes),
        TaskCommand::Update { task_id } => return update(&mut here, task_id),
        TaskCommand::Retry {
            task_id: id,
            prompt,
            agent,
        } => {
            let task = here.connection.request_task(&Request::RetryTask {
                project,
                task: id,
                run: None,
                prompt,
                agent,
            })?;
            match task.state {
                TaskState::Waiting => {
                    let waits = dependency::describe(&task.held_back_by, &task.blocked_by);
                    println!("task {id} {waits}, and then runs again");
                }
                TaskState::Queued => println!("queued task {id} for a retry"),
                _ => println!("retrying task {id}"),
            }
        }
        TaskCommand::Resume(args) => return resume::resume(&mut here, args),
        TaskCommand::NoResume(args) => return no_resume::no_resume(&mut here, &args),
        TaskCommand::Fix(args) => return fix::fix(&mut here, args),
        TaskCommand::Change(args) => return change::change(&mut here, args),
        TaskCommand::Prompt(args) => return prompt::prompt(&mut here, args),
        TaskCommand::Pr(args) => return pull_request::open_pull_request(&mut here, args),
        TaskCommand::Merge(args) => return pull_request::merge(&mut here, args),
        TaskCommand::HoldMerge(args) => return hold_merge::hold_merge(&mut here, &args),
        TaskCommand::ClosePr(args) => return pull_request::close_pull_request(&mut here, args),
        TaskCommand::Drop { task_id: id, note } => {
            let request = Request::DropTask {
                project,
                task: id,
                run: None,
                note,
            };
            match here.connection.request(&request)? {
                Response::TaskDropped(ended) => print_ended(&ended, drop_summary),
                other => return Err(client::unexpected(other)),
            }
            name_stuck(&mut here, id);
        }
        TaskCommand::Clean { task_id: id } => {
            match here.connection.request(&Request::CleanTask {
                project,
                task: id,
                run: None,
            })? {
                Response::TaskCleaned(ended) => print_ended(&ended, clean_summary),
                other => return Err(client::unexpected(other)),
            }
            name_stuck(&mut here, id);
        }
        // The parser makes sure that the ID is missing only with `--all`.
        TaskCommand::DeleteLogs { task_id: id, .. } => {
            let request = Request::DeleteLogs { project, task: id };
            let deleted = match here.connection.request(&request)? {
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
        }
    }
    Ok(())
}

/// Names the tasks that wait for the task `id` itself, which was just closed. That is done, so the
/// command does not fail if they cannot be read.
fn name_stuck(here: &mut Here, id: TaskId) {
    if let Err(error) = stuck_after(here, id).and_then(|text| terminal::print(&text)) {
        let why = one_line(&format!("{error:#}"));
        eprintln!("warning: could not look for the tasks that wait for task {id}: {why}");
    }
}

fn stuck_after(here: &mut Here, id: TaskId) -> anyhow::Result<String> {
    let request = Request::ListTasks {
        project: here.name(),
    };
    let tasks = match here.connection.request(&request)? {
        Response::Tasks { tasks, .. } => tasks,
        other => return Err(client::unexpected(other)),
    };
    let waits = |task: &&TaskReport| {
        task.state == TaskState::Waiting && task.held_back_by.iter().any(|it| it.task == id)
    };
    let stuck: Vec<_> = { tasks.iter().filter(waits) }
        .map(|task| task.id.to_string())
        .collect();
    if stuck.is_empty() {
        return Ok(String::new());
    }
    let what = if stuck.len() == 1 { "task" } else { "tasks" };
    let change = format!("task change <TASK_ID> --not-after {id}");
    let change = host::command_for(&here.daemon, &change);
    let drop = host::command_for(&here.daemon, "task drop <TASK_ID>");
    Ok(format!(
        "still waiting for it: {what} {}; free each with `{change}`, or give it up with `{drop}`\n",
        stuck.join(", ")
    ))
}

fn decide(here: &mut Here, id: TaskId, verdict: Verdict) -> anyhow::Result<()> {
    let request = Request::DecideTask {
        project: here.name(),
        task: id,
        run: None,
        verdict,
    };
    match here.connection.request(&request)? {
        Response::TaskDecided { .. } => Ok(()),
        other => Err(client::unexpected(other)),
    }
}

/// Prints the last message of the agent of the task `id`: of `run`, or else of the
/// latest run that has one.
fn message(here: &mut Here, id: TaskId, run: Option<u32>) -> anyhow::Result<()> {
    let details = here.recorded(id)?;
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

fn diff(here: &mut Here, id: TaskId, stat: bool) -> anyhow::Result<()> {
    let details = here.recorded(id)?;
    let Some(summary) = details.diff else {
        bail!(
            "task {id} is {} and has no diff; nook records it after the agent has exited with code 0",
            details.task.state
        );
    };
    if stat {
        return terminal::print(&status::changes(&summary));
    }
    let project = here.name();
    let patch = here.connection.read_text(project, id, TaskText::Diff)?;
    let mut copier = Copier::new();
    if copier.copy(patch)?.is_break() {
        return Ok(());
    }
    copier.finish()
}

/// Stops the active task `id`, waits until it has ended, and prints the recorded reason. If only its
/// conversation was stopped, its gates can run then, and nobody waits for those.
fn stop(here: &mut Here, id: TaskId) -> anyhow::Result<()> {
    let task = here.connection.request_task(&Request::StopTask {
        project: here.name(),
        task: id,
        run: None,
    })?;
    if task.state == TaskState::Verifying {
        println!(
            "stopped the conversation about task {id}. It is verifying now: {}",
            one_line(&task.reason)
        );
        return Ok(());
    }
    if task.state != TaskState::Error {
        if here.recorded(id)?.back_in_run.is_some() {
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

fn update(here: &mut Here, id: TaskId) -> anyhow::Result<()> {
    here.connection.request_task(&Request::UpdateTask {
        project: here.name(),
        task: id,
        run: None,
    })?;
    println!("updated task {id}, and its checks run again");
    Ok(())
}

/// Runs the checks of the task `id` again and says so, without waiting for them.
///
/// With `more_time` or `limits`, only the gates that did not finish run again, each
/// with the limit in `limits` or else with twice its last one. If the branch has new commits, the
/// checks run on those, and the user is asked first unless they said `yes` or made all of them.
fn recheck(
    here: &mut Here,
    id: TaskId,
    more_time: bool,
    limits: Vec<GateLimit>,
    yes: bool,
) -> anyhow::Result<()> {
    let details = here.details(id)?;
    let found = details.task.by_hand.as_ref();
    if let Some(found) = found
        && !by_hand::agrees(found, yes)?
    {
        println!("changed nothing");
        return Ok(());
    }
    let seen = found.map(|found| found.commit.clone());
    let more_time = if more_time || !limits.is_empty() {
        let given = with_more_time(id, details.did_not_finish(), limits)?;
        Some(given)
    } else {
        None
    };
    here.connection.request_task(&Request::RecheckTask {
        project: here.name(),
        task: id,
        run: None,
        more_time: more_time.clone().unwrap_or_default(),
        seen,
    })?;
    match more_time {
        Some(given) => {
            let given: Vec<String> = given
                .iter()
                .map(|gate| format!("{} {}", one_line(&gate.name), limit::show(gate.timeout)))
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

/// Prints the `summary` of how a task was closed, and warns on the standard error if its
/// teardown did not succeed or files are left. The task is closed all the same, so the command
/// succeeds.
fn print_ended<O>(ended: &Ended<O>, summary: impl Fn(&TaskReport, &Path, &O) -> String) {
    print!("{}", summary(&ended.task, &ended.worktree, &ended.outcome));
    if let Some(failure) = &ended.teardown_failure {
        eprintln!(
            "warning: {}; what it should delete may still be there",
            one_line(failure)
        );
    }
    if let Some(left) = &ended.left {
        eprintln!("warning: {}", one_line(left));
    }
}

fn drop_summary(task: &TaskReport, worktree: &Path, outcome: &DropOutcome) -> String {
    let id = task.id;
    let branch = one_line(&task.branch);
    let removed = format!(
        "dropped task {id}\nremoved the worktree {}\n",
        one_line(&worktree.to_string_lossy())
    );
    match outcome {
        DropOutcome::Cancelled => format!("dropped task {id}, which had not started\n"),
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

fn clean_summary(task: &TaskReport, worktree: &Path, outcome: &Outcome) -> String {
    let id = task.id;
    let branch = one_line(&task.branch);
    let worktree = one_line(&worktree.to_string_lossy());
    match outcome {
        Outcome::Cancelled => format!("cancelled task {id}, which had not started\n"),
        Outcome::BranchDeleted => format!(
            "cleaned task {id}\n\
             removed the worktree {worktree}\n\
             deleted the branch {branch}, which was merged\n"
        ),
        Outcome::BranchKept(KeptBecause::Unmerged { base }) => format!(
            "cleaned task {id}\n\
             removed the worktree {worktree}\n\
             kept the branch {branch}, which has commits not merged into {}\n",
            one_line(base)
        ),
        Outcome::BranchKept(KeptBecause::WorktreeNotFound) => format!(
            "cleaned task {id}\n\
             found no worktree of the task at {worktree}\n\
             kept the branch {branch}, which may not be the task's own\n"
        ),
        Outcome::NothingFound => {
            format!("cleaned task {id}\nfound no worktree or branch to remove\n")
        }
        Outcome::Merged { branch_deleted } => {
            let deleted = format!("deleted the branch {branch}, which was merged\n");
            let deleted = if *branch_deleted { &*deleted } else { "" };
            format!(
                "closed task {id} as merged: {}\nthe worktree {worktree} is gone\n{deleted}",
                one_line(&task.reason)
            )
        }
    }
}

#[cfg(test)]
mod tests;
