//! `nook status`: show the tasks of a project, as text or as JSON.

mod asked;
mod by_hand;
mod needs_you;
mod queue;
mod reach;

pub(crate) use queue::by_closing;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use clap::Args;
use nook_core::config::OnFail;
use nook_core::conflicts::TaskConflicts;
use nook_core::disk_use::ProjectDiskUse;
use nook_core::event::{
    CheckOutcome, CheckResult, Decider, Decision, DiffSummary, FileChange, MadeEntry, PullRequest,
    Risk, Signal, Subject, Verdict,
};
use nook_core::hold::Hold;
use nook_core::issue::known::IssueSync;
use nook_core::limit;
use nook_core::next_start::{NextStart, StartReason};
use nook_core::pattern::PathPattern;
use nook_core::project::{DisplayName, Project, ProjectName};
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::{
    CloseRule, DropRule, Problem, PullRequestState, PullRequestStatus, Readiness, WONTFIX,
};
use nook_core::queue::Next;
use nook_core::reach::Reach;
use nook_core::requests::AskedPart;
use nook_core::retry_stop::{HOW_TO_ALLOW, RetryStop};
use nook_core::status::{
    AgentReport, LeftRunning, Operations, StartedAt, StepLog, TaskDetails, TaskReport,
    UnfinishedCheck, UnfinishedState,
};
use nook_core::stop::{HOW_TO_START, Stop};
use nook_core::task::{TaskId, TaskState};
use serde::Serialize;

use nook_client::clock::{Now, TimeZone};
use nook_client::conflicts::describe;
use nook_client::text::{
    KEPT_ADVICE, MADE_ADVICE, NOT_FOUND, WAITS_FOR_YOU, age, disk_use, left_command, made_rule,
    next_start, one_line, project_disk_use, quiet,
};
use nook_client::{self as client, Address};

use crate::{Here, host, terminal};

/// The `version` of the JSON output. Raise it when a field is removed, renamed,
/// or changes its meaning, and describe the new shape in `docs/status-json.md`.
pub const JSON_VERSION: u32 = 2;

/// Show the tasks of the current project.
///
/// Lists every open task with its state, its branch, and the reason for the
/// state, and says how many are closed: merged, cleaned, or dropped. With a task ID,
/// open or closed, shows the agent, the scope, each part of what the task was asked, the
/// whole text that the agent got if it differs, the arguments and variables that Nook added
/// for its kind, how many operations the agent told Nook about and how many of them were
/// refused, what it could read of other projects, the notes that it left for you, the check
/// results, what a step left running, why the task needs review, the changed files, and the log
/// files of that task.
/// `nook task message` prints the last message of the agent.
///
/// The reason of a failed task that Nook retries by itself ends with when that is. With its ID,
/// you also see how many of these retries it had, and how many `[retry]` allows.
///
/// If the agent stopped at a limit of its plan, the reason ends with when Nook resumes the
/// task by itself, or with why it does not. `nook task resume` resumes it now, and
/// `nook task no-resume` keeps Nook from doing it.
///
/// Below the list are the tasks that have not started, in the order in which they start if
/// each one passes, with their priority, how long they have waited, and why the first one
/// does not start yet. A task that waits for one that was dropped or cleaned needs you.
///
/// If the project is stopped, the list begins with that, the reason, and how to start it
/// again. The same is there if Nook stopped retrying the tasks of the project by itself, because
/// 5 such retries failed in a row. `nook project allow-retries` allows them again.
///
/// If Nook keeps reading the issues of the project, the list ends with when it read them
/// last, why not later, and which of them have no task yet. After that, it says which agents
/// of the project lack a `kind` that Nook knows.
///
/// Once Nook has measured a worktree, the list and the task say what is on the disk, how much
/// of that Nook can remove at most before the worktrees go, and how old the numbers are. Files
/// that are clones of others free less.
///
/// If the task needs you, its details say why, where you can see that, and what you can do, with
/// what helps best first. Nook names no command there that it would refuse for what it knows.
///
/// The exit code does not depend on the state of a task.
#[derive(Debug, Args)]
pub struct StatusArgs {
    /// The ID of the task to show.
    task_id: Option<TaskId>,
    /// List the closed tasks instead. The reason of a dropped one is your note.
    #[arg(long, conflicts_with = "task_id")]
    closed: bool,
    /// Print JSON, in the shape that docs/status-json.md describes. The list
    /// has every task, unless you give --closed.
    #[arg(long)]
    json: bool,
}

/// What `--json` prints.
#[derive(Debug, Serialize)]
struct Output<'a, T> {
    version: u32,
    /// The internal name of the project.
    project: &'a ProjectName,
    /// The name shown for the project.
    project_name: &'a DisplayName,
    #[serde(flatten)]
    content: T,
}

#[derive(Debug, Serialize)]
struct List {
    tasks: Vec<TaskReport>,
    next: Option<Next>,
    issues: Option<Box<IssueSync>>,
    stop: Option<Box<Stop>>,
    retry_stop: Option<RetryStop>,
    disk: Option<Box<ProjectDiskUse>>,
}

#[derive(Debug, Serialize)]
struct One {
    task: TaskDetails,
}

/// What `nook task pr --json` prints.
#[derive(Debug, Serialize)]
pub struct Pushed {
    pub task: TaskReport,
    pub pull_request: PullRequest,
}

/// Prints the tasks of the project of the current directory, or only the `closed`
/// ones, or the details of the task `id`.
pub fn status(
    daemon: &Address,
    StatusArgs {
        task_id: id,
        closed,
        json,
    }: StatusArgs,
) -> anyhow::Result<()> {
    let mut here = Here::open(daemon)?;
    let text = if let Some(id) = id {
        let task = here.details(id)?;
        if json {
            let task = TaskDetails {
                settled_in_run: None,
                if_resumed: None,
                gate_runs_since: None,
                ..task
            };
            to_json(&here.project, One { task })?
        } else {
            details(daemon, &task, SystemTime::now())
        }
    } else {
        let request = Request::ListTasks {
            project: here.name(),
        };
        let (mut tasks, next, issues, stop, retry_stop, hints, disk) =
            match here.connection.request(&request)? {
                Response::Tasks {
                    tasks,
                    next,
                    issues,
                    stop,
                    retry_stop,
                    hints,
                    disk,
                } => (tasks, next, issues, stop, retry_stop, hints, disk),
                other => return Err(client::unexpected(other)),
            };
        if closed {
            tasks.retain(|task| task.state.is_closed());
        }
        if json {
            let list = List {
                tasks,
                next,
                issues,
                stop,
                retry_stop,
                disk,
            };
            to_json(&here.project, list)?
        } else if closed {
            closed_list(&here.label, &tasks)
        } else {
            let mut text = stops_text(daemon, stop.as_deref(), retry_stop);
            text += &list(daemon, &here.label, &tasks, next.as_ref());
            if let Some(issues) = issues {
                let issues = issues_text(&issues, SystemTime::now());
                let _ = write!(text, "\n{issues}");
            }
            if let Some(disk) = disk.filter(|disk| disk.oldest_measured_at.is_some()) {
                let disk = project_disk_use(&disk, SystemTime::now());
                let _ = write!(text, "\ndisk: {disk}\n");
            }
            // A nook.toml that is not valid is reported where it matters, by `nook run`.
            for hint in hints {
                let _ = write!(text, "\n{}\n", one_line(&hint));
            }
            text
        }
    };
    terminal::print(&text)
}

/// `content` as the JSON that `--json` prints for `project`.
pub fn to_json(project: &Project, content: impl Serialize) -> anyhow::Result<String> {
    let output = Output {
        version: JSON_VERSION,
        project: &project.name,
        project_name: &project.display_name,
        content,
    };
    let json = serde_json::to_string_pretty(&output).context("could not write the JSON")?;
    Ok(json + "\n")
}

/// Aligns the columns of `rows`, except for the last one.
pub fn table<const N: usize>(indent: &str, rows: &[[String; N]]) -> String {
    let mut widths = [0; N];
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.chars().count().max(*width);
        }
    }
    widths[N - 1] = 0;
    let mut text = String::new();
    for row in rows {
        text += indent;
        for (column, (cell, width)) in row.iter().zip(widths).enumerate() {
            let gap = if column == 0 { "" } else { "  " };
            let _ = write!(text, "{gap}{cell:width$}");
        }
        text.push('\n');
    }
    text
}

/// Every line of `text`, indented, with control characters escaped.
pub fn indented(text: &str) -> String {
    text.lines()
        .map(|line| format!("  {}", one_line(line)).trim_end().to_owned() + "\n")
        .collect()
}

/// That the project is stopped or its automatic retries are, why, and how to end that.
fn stops_text(daemon: &Address, stop: Option<&Stop>, retry_stop: Option<RetryStop>) -> String {
    let now = SystemTime::now();
    let stop = stop.map(|stop| (stop.to_string(), stop.at, HOW_TO_START));
    let retry_stop = retry_stop.map(|stop| (stop.to_string(), stop.at, HOW_TO_ALLOW));
    let stops = { stop.into_iter().chain(retry_stop) }.map(|(why, at, how)| {
        let (why, ago) = (one_line(&why), age(at, now));
        let how = host::commands_in(daemon, how);
        format!("{why}\nstopped {ago} ago, {how}\n\n")
    });
    stops.collect()
}

/// The open tasks, the order in which they start, and how many are closed.
fn list(daemon: &Address, project: &str, tasks: &[TaskReport], next: Option<&Next>) -> String {
    let now = SystemTime::now();
    let project = one_line(project);
    if tasks.is_empty() {
        return format!("the project \"{project}\" has no tasks\n");
    }
    let (closed, open): (Vec<_>, Vec<_>) = tasks.iter().partition(|task| task.state.is_closed());
    let mut text = if open.is_empty() {
        format!("the project \"{project}\" has no open tasks\n")
    } else {
        rows(&open, now)
    };
    text += &queue::order(tasks, next, now);
    if !closed.is_empty() {
        let plural = if closed.len() == 1 { "" } else { "s" };
        let _ = writeln!(
            text,
            "\n{} closed task{plural}, see `{}`",
            closed.len(),
            host::command_for(daemon, "status --closed")
        );
    }
    text
}

/// When the issues on GitHub were read last, and why not later. After that, why none of them gets
/// a task, or those that have none, and why.
pub fn issues_text(issues: &IssueSync, now: SystemTime) -> String {
    let read = match issues.last_read {
        Some(time) => format!("read {} ago", age(time, now)),
        None => "not read yet".to_owned(),
    };
    let problem = { issues.problem.as_ref() }
        .map_or_else(String::new, |problem| format!(", {}", one_line(problem)));
    let no_tasks = { issues.no_tasks.as_ref() }.map_or_else(String::new, |why| {
        format!("  no issue gets a task: {}\n", one_line(why))
    });
    let left_out = issues.left_out.iter().map(|issue| {
        [
            format!("#{}", issue.number),
            one_line(&issue.title),
            format!("no task: {}", one_line(&issue.reason)),
        ]
    });
    let circles = issues.circles.iter().map(|circle| {
        let circle = one_line(circle);
        format!("  in a circle: {circle}; what their tasks wait for stays as it was\n")
    });
    format!(
        "issues labeled \"{}\": {read}{problem}\n{no_tasks}{}{}",
        one_line(&issues.label),
        circles.collect::<String>(),
        table("  ", &left_out.collect::<Vec<_>>())
    )
}

fn closed_list(project: &str, tasks: &[TaskReport]) -> String {
    if tasks.is_empty() {
        return format!(
            "the project \"{}\" has no closed tasks\n",
            one_line(project)
        );
    }
    rows(&tasks.iter().collect::<Vec<_>>(), SystemTime::now())
}

/// `tasks` as a table with a header.
pub fn rows(tasks: &[&TaskReport], now: SystemTime) -> String {
    let header = ["ID", "STATE", "BRANCH", "REASON"].map(str::to_owned);
    let zone = &TimeZone::system();
    let now = Now { at: now, zone };
    let rows = tasks.iter().map(|task| {
        [
            task.id.to_string(),
            task.state.to_string(),
            one_line(&task.branch),
            short_reason(task, now),
        ]
    });
    table("", &[header].into_iter().chain(rows).collect::<Vec<_>>())
}

/// What the task waits for, or why it is in its state and how long it has been quiet.
fn short_reason(task: &TaskReport, now: Now<'_>) -> String {
    if let Some(waits) = waits_for(task) {
        return one_line(&waits);
    }
    if task
        .activity
        .is_some_and(|activity| activity.waits_for_user)
    {
        return WAITS_FOR_YOU.to_owned();
    }
    let about = task.about_earlier.as_deref().map(one_line);
    let mut parts: Vec<_> = by_hand::note(task).into_iter().collect();
    parts.push(one_line(&task.reason));
    parts.extend(about);
    if task.starts.retry_stop.is_none() {
        parts.extend(task.starts.next_start.map(|next| next_start(next, now)));
    } else if task.state != TaskState::Queued {
        // The reason of a queued one says it.
        parts.push(Hold::Retries.to_string());
    }
    let failed = task.starts.start_failed.as_ref();
    parts.extend(failed.map(|failed| one_line(&failed.to_string())));
    parts.extend(needs_you::in_the_list(task));
    parts.extend(task.starts.no_resume.map(|why| why.to_string()));
    parts.extend(quiet(task.activity, now.at));
    parts.join(" · ")
}

/// How many automatic retries the task had, how many its settings allow, and when the next
/// one starts or why none does, and what to do then.
fn retries(task: &TaskReport, now: Now<'_>) -> Option<String> {
    let mut text = task.starts.auto_retries.as_ref()?.describe();
    if task.starts.retry_stop.is_some() {
        let (stopped, id) = (Hold::Retries, task.id);
        let _ = write!(
            text,
            ", but {stopped}, {HOW_TO_ALLOW}, `nook task retry {id}` retries only this task"
        );
    } else if let Some(next) = planned(task, StartReason::AutoRetry) {
        let _ = write!(text, ", {}", next_start(next, now));
    }
    Some(text)
}

/// When Nook resumes a task whose agent stopped at a limit of its plan, and how to prevent
/// that, or why it does not.
fn after_limit(task: &TaskReport, now: Now<'_>) -> Option<String> {
    let next = planned(task, StartReason::LimitOver).map(|next| next_start(next, now));
    // If the start failed, the row below this one says why.
    let failed = { task.starts.start_failed.as_ref() }
        .filter(|failed| failed.why == StartReason::LimitOver)
        .map(|_| "nook tries again to resume it".to_owned());
    let resumes = next.or(failed);
    let resumes =
        resumes.map(|it| format!("{it}, `nook task no-resume {}` prevents that", task.id));
    resumes.or_else(|| Some(task.starts.no_resume?.to_string()))
}

/// Why the last start by Nook itself did not work.
fn not_started(task: &TaskReport) -> Option<String> {
    Some(task.starts.start_failed.as_ref()?.to_string())
}

/// The next start of the task, if that is why Nook starts it.
fn planned(task: &TaskReport, why: StartReason) -> Option<NextStart> {
    task.starts.next_start.filter(|next| next.why == why)
}

/// The other tasks or the gate of another task that the task waits for.
fn waits_for(task: &TaskReport) -> Option<String> {
    let gate = || task.waiting_check.as_ref().map(ToString::to_string);
    queue::waits_for_tasks(task).or_else(gate)
}

/// What the agent or the gate that runs is doing, if there is something to say about it.
fn activity(task: &TaskReport, now: SystemTime) -> Option<String> {
    let activity = task.activity?;
    let waits = activity.waits_for_user.then(|| WAITS_FOR_YOU.to_owned());
    let facts: Vec<_> = waits
        .into_iter()
        .chain(quiet(Some(activity), now))
        .collect();
    (!facts.is_empty()).then(|| facts.join(" · "))
}

/// What GitHub says about a pull request, with what needs the user first, and then whether
/// it can be merged, in the words of the card.
fn pull_request_line(
    status: &PullRequestStatus,
    problems: &[Problem],
    readiness: &Readiness,
) -> String {
    if !problems.is_empty() {
        let problems: Vec<_> = problems.iter().map(Problem::to_string).collect();
        return problems.join(", ");
    }
    if let Readiness::Open(open) = readiness {
        return open.to_string();
    }
    let state = match status.state {
        PullRequestState::Open => "open",
        PullRequestState::Merged => "merged",
        PullRequestState::Closed => "closed",
    };
    state.to_owned()
}

fn details(daemon: &Address, details: &TaskDetails, now: SystemTime) -> String {
    // Every field, so that the compiler asks about each new one.
    let TaskDetails {
        task,
        worktree: _,
        agent: _,
        interactive: _,
        prompt: _,
        issue: _,
        issue_change: _,
        scope: _,
        reach: _,
        by_lead: _,
        agent_prompt: _,
        agent_runs,
        asked,
        start: _,
        commit: _,
        commits_by_hand: _,
        has_base_commits: _,
        worktree_now: _,
        runs: _,
        back_in_run: _,
        settled_in_run: _,
        began_again: _,
        stops: _,
        cannot_resume: _,
        if_resumed: _,
        gate_runs_since: _,
        checks: _,
        unfinished_checks: _,
        limits: _,
        risk,
        signals,
        decision,
        diff,
        pull_request: _,
        pull_request_status: _,
        pull_request_unreachable: _,
        ci_reruns: _,
        closing_rules: _,
        drop_rules: _,
        takes_a_comment: _,
        rule_put_off: _,
        push_failed: _,
        issue_write_failed: _,
        update_conflict: _,
        other_verdict: _,
        left_running,
        pulled,
        made_by_setup,
        disk: _,
        kept_output,
        conflicts,
        logs,
    } = details;
    let facts = facts(daemon, details, now);
    let mut text = format!("task {} {}\n{}", task.id, task.state, table("  ", &facts));

    let zone = &TimeZone::system();
    text += &needs_you::sections(daemon, task, Now { at: now, zone });
    if let Some(known) = conflicts {
        text += &conflicts_with(daemon, task.id, known);
    }
    text += &agent_sections(agent_runs, asked);
    text += &by_hand::sections(details);
    text += &check_sections(details);
    text += &ci_sections(details, now);
    text += &left_section(left_running);
    text += &made_section(made_by_setup);
    text += &kept_section(kept_output);
    if let Some(risk) = risk {
        text += &section(&format!("risk {}", risk.level), &risk_rules(risk));
    }
    if !signals.is_empty() {
        text += &section("signals", &signal_rows(details, signals));
    }
    if !pulled.is_empty() {
        let rows: Vec<_> = { pulled.iter() }
            .map(|change| [one_line(&change.to_string())])
            .collect();
        text += &section("pulled while the task ran, which is no signal", &rows);
    }
    if let Some(decision) = decision {
        text += &section("decision", &decision_rows(decision));
    }
    if let Some(diff) = diff {
        let _ = write!(text, "\n{}", changes(diff));
    }
    text += &logs_section(logs);
    text
}

/// What the task `id` conflicts with, after a blank line, or nothing if there is nothing to say.
fn conflicts_with(daemon: &Address, id: TaskId, known: &TaskConflicts) -> String {
    let fix = host::command_for(daemon, &format!("task fix {id}"));
    let said = describe(known, &format!("`{fix}`"));
    if said.is_empty() {
        return said;
    }
    format!("\n{said}\n")
}

/// The rows about `signals`, each with what it is about below it.
fn signal_rows(details: &TaskDetails, signals: &[Signal]) -> Vec<[String; 2]> {
    signals
        .iter()
        .flat_map(|signal| {
            let below: Vec<String> = match &signal.subject {
                Some(Subject::MovedTests { tests }) => {
                    tests.iter().map(ToString::to_string).collect()
                }
                Some(Subject::Refs { refs }) => refs.iter().map(ToString::to_string).collect(),
                _ => Vec::new(),
            };
            let detail = match &signal.subject {
                // It names all of that itself.
                Some(Subject::Repository(_) | Subject::Agent { .. }) => signal.detail.clone(),
                Some(subject) if below.is_empty() => format!("{subject}: {}", signal.detail),
                _ => signal.detail.clone(),
            };
            let log = match &signal.subject {
                Some(Subject::Check { name }) => check_log(details, name),
                _ => None,
            };
            let output = log.map_or_else(String::new, |log| format!(", see {}", log_files(log)));
            let row = [signal.kind.as_str().to_owned(), one_line(&detail) + &output];
            let below = below
                .into_iter()
                .map(|line| [String::new(), format!("  {}", one_line(&line))]);
            [row].into_iter().chain(below)
        })
        .collect()
}

/// The log files of each step, or nothing if there is none.
fn logs_section(logs: &[StepLog]) -> String {
    if logs.is_empty() {
        return String::new();
    }
    let rows: Vec<_> = logs
        .iter()
        .map(|log| [step_name(&log.name, log.run), log_files(log)])
        .collect();
    section("logs", &rows)
}

/// The facts at the top of the details, in one table.
fn facts(daemon: &Address, details: &TaskDetails, now: SystemTime) -> Vec<[String; 2]> {
    let TaskDetails {
        task,
        worktree,
        agent,
        interactive,
        issue,
        scope,
        reach,
        start,
        commit,
        runs,
        back_in_run,
        began_again,
        pull_request,
        pull_request_status,
        pull_request_unreachable,
        push_failed,
        disk,
        ..
    } = details;
    let problems = details.pull_request_problems();
    let readiness = details.pull_request_readiness();
    let has_worktree = !task.state.is_pending() && !task.state.is_closed();
    let worktree = has_worktree.then(|| worktree.to_string_lossy().into_owned());
    let how = if *interactive { " (interactive)" } else { "" };
    let patterns: Vec<_> = scope.iter().map(PathPattern::to_string).collect();
    let not_pushed = if pull_request.is_some() {
        "not pushed"
    } else {
        "no pull request"
    };
    let runs = runs_so_far(*runs, *back_in_run);
    let zone = &TimeZone::system();
    let here = Now { at: now, zone };
    let [priority, queue] = queue::facts(task, now);
    let named = |text: String| host::commands_in(daemon, &text);
    let facts = [
        ("activity", activity(task, now)),
        ("waiting", waits_for(task)),
        priority,
        queue,
        ("reason", Some(task.reason.clone())),
        (
            "began again",
            (!began_again.is_empty()).then(|| began_again.join("; ")),
        ),
        ("branch", Some(task.branch.clone())),
        ("start", start.as_ref().and_then(StartedAt::describe)),
        // It is about the earlier tasks or the base branch, and names them itself.
        ("built on", task.about_earlier.clone()),
        ("worktree", worktree),
        ("disk", disk.as_ref().map(|disk| disk_use(disk, now))),
        ("agent", agent.as_ref().map(|agent| format!("{agent}{how}"))),
        ("resume", details.about_resume()),
        (
            "issue",
            issue
                .as_ref()
                .map(|issue| format!("#{} {}, {}", issue.number, issue.title, issue.url)),
        ),
        ("issue now", details.about_issue()),
        ("not on issue", details.issue_write_failed.clone()),
        ("made", details.by_lead.as_ref().map(|it| it.describe())),
        ("scope", (!patterns.is_empty()).then(|| patterns.join(", "))),
        ("reads", reach.as_ref().map(Reach::describe)),
        ("commit", commit.clone()),
        ("new commits", by_hand::fact(task).map(named)),
        // The pull request, what GitHub says about it, and why it says nothing newer.
        (
            "pull request",
            pull_request.as_ref().map(|open| open.url.clone()),
        ),
        (
            "on GitHub",
            pull_request_status
                .as_ref()
                .map(|status| pull_request_line(status, &problems, &readiness)),
        ),
        (
            "other commits",
            details.about_other_commits().map(str::to_owned),
        ),
        (
            "no answer",
            pull_request_unreachable
                .as_ref()
                .map(|unreachable| unreachable.detail.clone()),
        ),
        ("rules", kept_from_deciding(daemon, details)),
        (
            not_pushed,
            push_failed.as_ref().map(|failed| failed.detail.clone()),
        ),
        ("runs", runs),
        ("retries", retries(task, here).map(named)),
        ("after limit", after_limit(task, here).map(named)),
        ("not started", not_started(task)),
    ];
    { facts.into_iter() }
        .filter_map(|(name, fact)| Some([name.to_owned(), one_line(&fact?)]))
        .collect()
}

/// How often the task ran, and which run its state is from, if that is not the last.
fn runs_so_far(runs: u32, back_in_run: Option<u32>) -> Option<String> {
    match back_in_run {
        Some(run) => Some(format!("{runs}, nothing happened after run {run}")),
        None => (runs > 1).then(|| runs.to_string()),
    }
}

/// What keeps the rules about the closed pull request from dropping the task or having it done
/// again.
fn kept_from_deciding(daemon: &Address, details: &TaskDetails) -> Option<String> {
    let refused = refused(daemon, &details.drop_rules, details.task.id);
    let why: Vec<_> = { details.rule_put_off.clone().into_iter() }
        .chain(refused)
        .collect();
    (!why.is_empty()).then(|| why.join("; "))
}

/// Which rules about the closed pull request Nook follows no more, because the drop was refused.
fn refused(daemon: &Address, rules: &[DropRule], id: TaskId) -> Option<String> {
    let refused = rules.iter().filter(|known| known.refused);
    let refused = refused.filter_map(|known| match known.rule {
        CloseRule::Label => Some(format!("the label \"{WONTFIX}\"")),
        CloseRule::IssueNotPlanned { issue } => Some(format!("issue #{issue}")),
        // It drops nothing.
        CloseRule::Retry => None,
    });
    let refused: Vec<String> = refused.collect();
    (!refused.is_empty()).then(|| {
        let refused = refused.join(" or ");
        let drop = host::command_for(daemon, &format!("task drop {id}"));
        format!("Nook does not try again to drop the task for {refused}, but `{drop}` drops it")
    })
}

/// A part of the details: a blank line, the title, and the rows, indented.
fn section<const N: usize>(title: &str, rows: &[[String; N]]) -> String {
    format!("\n{title}\n{}", table("  ", rows))
}

/// What the rules did about a closed pull request, how the checks on GitHub ended that did not
/// simply fail, and each time that they were run again, or nothing if there is none.
fn ci_sections(details: &TaskDetails, now: SystemTime) -> String {
    let status = details.pull_request_status.as_ref();
    let checks = status.map_or_default(PullRequestStatus::shown_checks);
    let ended: Vec<_> = { checks.into_iter() }
        .filter_map(|(name, check)| Some([one_line(name), one_line(&check.about_end()?)]))
        .collect();
    let again: Vec<_> = { details.ci_reruns.iter() }
        .map(|rerun| {
            let ago = format!("{} ago", age(rerun.asked_at, now));
            [ago, one_line(&rerun.describe(status))]
        })
        .collect();
    let rules: Vec<_> = { details.closing_rules.iter() }
        .map(|report| {
            let ago = format!("{} ago", age(report.at, now));
            [ago, one_line(&report.to_string())]
        })
        .collect();
    let mut text = String::new();
    if !rules.is_empty() {
        text += &section("rules about the closed pull request", &rules);
    }
    if !ended.is_empty() {
        text += &section("checks on GitHub", &ended);
    }
    if !again.is_empty() {
        text += &section("run again on GitHub", &again);
    }
    text
}

/// What the setup made and Git does not ignore, or nothing if there is none.
fn made_section(made_by_setup: &[MadeEntry]) -> String {
    if made_by_setup.is_empty() {
        return String::new();
    }
    let rows: Vec<_> = { made_by_setup.iter() }
        .map(|made| [one_line(&made.ignore), made_rule(made).to_owned()])
        .collect();
    let title = "made by the setup and left out of the change";
    section(title, &rows) + &format!("  {MADE_ADVICE}\n")
}

/// What Nook moved out of the worktree and does not delete, or nothing if there is none.
fn kept_section(kept_output: &[PathBuf]) -> String {
    if kept_output.is_empty() {
        return String::new();
    }
    let rows: Vec<_> = { kept_output.iter() }
        .map(|place| [one_line(&place.to_string_lossy())])
        .collect();
    section("taken out of the worktree and kept", &rows) + &format!("  {KEPT_ADVICE}\n")
}

/// What the agent was asked to do, with the agent and the prompt of each run if it
/// ran more than once. What is in `asked` comes first, and not again with its run. The account of
/// each run is there if one is not the default. The whole text that the agent got is left out if it
/// is what the user wrote. After that, the notes that it left.
fn agent_sections(runs: &[AgentReport], asked: &[AskedPart]) -> String {
    let mut text = asked::sections(asked);
    let several = runs.len() > 1;
    let names_accounts = runs.iter().any(|run| run.account.is_some());
    if several || names_accounts {
        let rows: Vec<_> = runs
            .iter()
            .map(|run| {
                let mut agent = one_line(&run.agent);
                if let Some(account) = run.account_name().filter(|_| names_accounts) {
                    let _ = write!(agent, "  account {account}");
                }
                if !run.fix.is_empty() {
                    let faults: Vec<_> = run.fix.iter().map(ToString::to_string).collect();
                    let _ = write!(agent, "  fix: {}", one_line(&faults.join(", ")));
                }
                [format!("run {}", run.run), agent]
            })
            .collect();
        text += &section("agents", &rows);
    }
    for run in runs {
        let of_run = if several {
            format!(" of run {}", run.run)
        } else {
            String::new()
        };
        if let Some(prompt) = &run.prompt
            && !asked::has_prompt_of(asked, run)
        {
            let _ = write!(text, "\nprompt{of_run}\n{}", indented(prompt));
        }
        if run.agent_prompt != run.prompt
            && let Some(whole) = &run.agent_prompt
        {
            let title = format!("whole text for the agent{of_run}");
            let _ = write!(text, "\n{title}\n{}", indented(whole));
        }
        if !run.added.is_empty() {
            let rows = run.added.describe();
            let rows: Vec<_> = rows.iter().map(|added| [one_line(added)]).collect();
            text += &section(&format!("added by Nook for the agent{of_run}"), &rows);
        }
        text += &reach::repositories(run, &of_run);
        let session = run.session.as_deref().map(one_line);
        let told = [
            ("operations", operations(&run.operations)),
            ("conversation", session),
        ];
        let rows: Vec<_> = { told.into_iter() }
            .filter_map(|(name, told)| Some([name.to_owned(), told?]))
            .collect();
        if !rows.is_empty() {
            text += &section(&format!("told by the agent{of_run}"), &rows);
        }
        if let Some(gates) = &run.gates_during {
            let title = format!("gates before the agent{of_run} ended");
            text += &section(&title, &[[one_line(&gates.describe())]]);
        }
    }
    for run in runs {
        let Some(note) = &run.note else { continue };
        let of_run = if several {
            format!(" of run {}", run.run)
        } else {
            String::new()
        };
        let caveat = note
            .caveat()
            .map_or_else(String::new, |caveat| format!("  ({caveat})\n"));
        let text_of_note = indented(&note.text);
        let issue = run.issue.as_ref().map_or_else(String::new, |issue| {
            format!("  issue #{} {}", issue.number, one_line(&issue.url))
        });
        let _ = write!(
            text,
            "\nnote of the agent{of_run}{issue}\n{text_of_note}{caveat}"
        );
    }
    text
}

/// How many operations there were, as far as that is known, and how many Nook refused.
fn operations(operations: &Operations) -> Option<String> {
    let total = operations.log.as_ref().map(|log| {
        let at_least = if log.is_cut { "at least " } else { "" };
        format!("{at_least}{}", log.total)
    });
    let refused = (operations.refused > 0).then(|| format!("{} refused", operations.refused));
    let known: Vec<_> = total.into_iter().chain(refused).collect();
    (!known.is_empty()).then(|| known.join(", "))
}

/// What a person decided, why, and about which commit.
fn decision_rows(decision: &Decision) -> Vec<[String; 2]> {
    let (verdict, reason) = match &decision.verdict {
        Verdict::Approved { reason } => ("approved", reason.as_deref()),
        Verdict::Rejected { reason } => ("rejected", Some(reason.as_str())),
    };
    let by = match decision.by {
        Decider::User => "the user",
    };
    let mut rows = vec![["verdict".to_owned(), format!("{verdict} by {by}")]];
    if let Some(reason) = reason {
        rows.push(["reason".to_owned(), one_line(reason)]);
    }
    rows.push(["commit".to_owned(), one_line(&decision.commit)]);
    rows
}

/// What became of the checks, in the order they run, as one section for a task that ran
/// once and one for each run that has checks otherwise.
fn check_sections(details: &TaskDetails) -> String {
    let runs = details.runs;
    let mut text = String::new();
    for run in 1..=runs {
        let ended = { details.checks.iter() }
            .filter(|check| check.run == run)
            .map(|check| {
                let outcome = check_outcome(&check.result, details.given_limit(&check.result));
                [one_line(&check.result.name), outcome]
            });
        let unfinished = { details.unfinished_checks.iter() }
            .filter(|check| check.run == run)
            .map(|check| [one_line(&check.name), unfinished_state(details, check)]);
        let rows: Vec<_> = ended.chain(unfinished).collect();
        if rows.is_empty() {
            continue;
        }
        let title = if runs > 1 {
            format!("checks of run {run}")
        } else {
            "checks".to_owned()
        };
        text += &section(&title, &rows);
    }
    text
}

/// The step `name`, with its run if that is a later one.
fn step_name(name: &str, run: u32) -> String {
    let name = one_line(name);
    if run > 1 {
        format!("{name} (run {run})")
    } else {
        name
    }
}

/// The processes that went on after their step had ended, if there are any.
fn left_section(left: &[LeftRunning]) -> String {
    if left.is_empty() {
        return String::new();
    }
    let rows: Vec<_> = left.iter().flat_map(left_rows).collect();
    section("still ran after its step had ended", &rows)
}

/// The step, the process ID, and the command of each process that a step left.
fn left_rows(left: &LeftRunning) -> Vec<[String; 3]> {
    let name = step_name(&left.name, left.run);
    if left.processes.is_empty() {
        return vec![[name, "?".to_owned(), NOT_FOUND.to_owned()]];
    }
    let processes = left.processes.iter();
    processes
        .map(|process| [name.clone(), process.pid.to_string(), left_command(process)])
        .collect()
}

/// Why `check` has no result.
fn unfinished_state(details: &TaskDetails, check: &UnfinishedCheck) -> String {
    match check.state {
        UnfinishedState::Running => "runs now".to_owned(),
        UnfinishedState::Stopped => "stopped before it ended".to_owned(),
        UnfinishedState::Waiting => {
            let waiting = details.task.waiting_check.as_ref();
            waiting.map_or_else(
                || "waits".to_owned(),
                |waiting| one_line(&format!("waits for {}", waiting.waits_for)),
            )
        }
        UnfinishedState::ToCome => "· has not run yet".to_owned(),
        UnfinishedState::DidNotRun => "did not run".to_owned(),
    }
}

/// The level of the risk and the rules that match, each with its files.
fn risk_rules(risk: &Risk) -> Vec<[String; 2]> {
    { risk.rules.iter() }
        .map(|rule| {
            let files: Vec<_> = rule.files.iter().map(|file| one_line(file)).collect();
            let detail = format!("{}: {}", one_line(&rule.reason), files.join(", "));
            [rule.level.to_string(), detail]
        })
        .collect()
}

/// The log of the latest check called `name`, if it still exists.
fn check_log<'a>(details: &'a TaskDetails, name: &str) -> Option<&'a StepLog> {
    let check = details
        .checks
        .iter()
        .rfind(|check| check.result.name == name)?;
    details.logs.iter().find(|log| log.step == check.step)
}

/// How the check of `result` ended. `given` is the limit that the user gave it, if it
/// ran with one.
fn check_outcome(result: &CheckResult, given: Option<Duration>) -> String {
    let seconds = result.duration.as_secs_f64();
    let mut outcome = match (result.outcome, result.exit_code) {
        (CheckOutcome::Passed, _) => format!("passed in {seconds:.1}s"),
        (CheckOutcome::Failed, Some(code)) => {
            format!("failed with exit code {code} after {seconds:.1}s")
        }
        (CheckOutcome::Failed, None) => format!("killed by a signal after {seconds:.1}s"),
        (CheckOutcome::TimedOut, _) => result.did_not_finish().unwrap_or_default(),
    };
    match given {
        Some(_) if result.outcome == CheckOutcome::TimedOut => {
            outcome.push_str(", the limit that you gave");
        }
        Some(given) => {
            let _ = write!(
                outcome,
                " with the limit {} that you gave",
                limit::show(given)
            );
        }
        None => {}
    }
    if let Some(run) = result.taken_from {
        let _ = write!(outcome, ", kept from run {run}");
    }
    match result.on_fail {
        OnFail::Fail => outcome,
        OnFail::Review => outcome + " (on_fail = \"review\")",
    }
}

/// The changed files with their line counts.
pub fn changes(diff: &DiffSummary) -> String {
    if diff.files.is_empty() {
        return "no changed files\n".to_owned();
    }
    let rows: Vec<_> = diff
        .files
        .iter()
        .map(|file| [line_counts(file), one_line(&file.path)])
        .collect();
    format!(
        "changed files ({})\n{}",
        diff.files.len(),
        table("  ", &rows)
    )
}

fn line_counts(file: &FileChange) -> String {
    match (file.added, file.deleted) {
        (Some(added), Some(deleted)) => format!("+{added} -{deleted}"),
        _ => "binary".to_owned(),
    }
}

/// Both files of `log`, as a pattern that a shell expands.
fn log_files(log: &StepLog) -> String {
    output_files(&log.stdout)
}

/// The file `stdout` and the one for the standard error beside it.
fn output_files(stdout: &Path) -> String {
    let stem = stdout.with_extension("");
    one_line(&stem.to_string_lossy()) + ".{stdout,stderr}"
}

#[cfg(test)]
pub(crate) mod tests;
