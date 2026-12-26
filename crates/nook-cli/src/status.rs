//! `nook status`: show the tasks of a project, as text or as JSON.

mod asked;
mod queue;
mod reach;

use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use clap::Args;
use nook_core::config::OnFail;
use nook_core::event::{
    CheckOutcome, CheckResult, Decider, Decision, DiffSummary, FileChange, MadeEntry, PullRequest,
    Risk, Signal, Subject, Verdict,
};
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
use nook_core::status::{
    AgentReport, LeftRunning, Operations, StartedAt, StepLog, TaskDetails, TaskReport,
    UnfinishedCheck, UnfinishedState,
};
use nook_core::stop::{HOW_TO_START, Stop};
use nook_core::task::TaskId;
use serde::Serialize;

use nook_client::clock::{Now, TimeZone};
use nook_client::text::{
    MADE_ADVICE, NOT_FOUND, WAITS_FOR_YOU, age, made_rule, next_start, one_line, quiet,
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
/// again.
///
/// If Nook keeps reading the issues of the project, the list ends with when it read them
/// last, why not later, and which of them have no task yet. After that, it says which agents
/// of the project lack a `kind` that Nook knows.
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
        let (mut tasks, next, issues, stop, hints) = match here.connection.request(&request)? {
            Response::Tasks {
                tasks,
                next,
                issues,
                stop,
                hints,
            } => (tasks, next, issues, stop, hints),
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
            };
            to_json(&here.project, list)?
        } else if closed {
            closed_list(&here.label, &tasks)
        } else {
            let mut text =
                { stop.as_deref() }.map_or_else(String::new, |stop| stop_text(daemon, stop));
            text += &list(daemon, &here.label, &tasks, next.as_ref());
            if let Some(issues) = issues {
                let issues = issues_text(&issues, SystemTime::now());
                let _ = write!(text, "\n{issues}");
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

/// That the project is stopped, why, and how to start it again.
fn stop_text(daemon: &Address, stop: &Stop) -> String {
    let ago = age(stop.at, SystemTime::now());
    let stop = one_line(&stop.to_string());
    let how = host::commands_in(daemon, HOW_TO_START);
    format!("{stop}\nstopped {ago} ago, {how}\n\n")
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
    let mut parts = vec![one_line(&task.reason)];
    parts.extend(about);
    parts.extend(task.starts.next_start.map(|next| next_start(next, now)));
    let failed = task.starts.start_failed.as_ref();
    parts.extend(failed.map(|failed| one_line(&failed.to_string())));
    parts.extend(task.starts.no_resume.map(|why| why.to_string()));
    parts.extend(quiet(task.activity, now.at));
    parts.join(" · ")
}

/// How many automatic retries the task had, how many its settings allow, and when the next
/// one starts or why none does.
fn retries(task: &TaskReport, now: Now<'_>) -> Option<String> {
    let mut text = task.starts.auto_retries.as_ref()?.describe();
    if let Some(next) = planned(task, StartReason::AutoRetry) {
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
        agent_prompt: _,
        agent_runs,
        asked,
        start: _,
        commit: _,
        runs: _,
        back_in_run: _,
        settled_in_run: _,
        began_again: _,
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
        rule_put_off: _,
        push_failed: _,
        issue_write_failed: _,
        update_conflict: _,
        other_verdict: _,
        left_running,
        pulled,
        made_by_setup,
        logs,
    } = details;
    let facts = facts(daemon, details, now);
    let mut text = format!("task {} {}\n{}", task.id, task.state, table("  ", &facts));

    text += &agent_sections(agent_runs, asked);
    text += &check_sections(details);
    text += &ci_sections(details, now);
    text += &left_section(left_running);
    text += &made_section(made_by_setup);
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
        ..
    } = details;
    let problems = details.pull_request_problems();
    let readiness = details.pull_request_readiness();
    let has_worktree = !task.state.is_pending() && !task.state.is_closed();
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
    let [priority, queue, (needs_you, ways_out)] = queue::facts(task, now);
    let named = |text: String| host::commands_in(daemon, &text);
    let facts = [
        ("activity", activity(task, now)),
        ("waiting", waits_for(task)),
        (needs_you, ways_out.map(named)),
        priority,
        queue,
        ("reason", Some(task.reason.clone())),
        (
            "began again",
            (!began_again.is_empty()).then(|| began_again.join("; ")),
        ),
        ("branch", Some(task.branch.clone())),
        ("start", start.as_ref().and_then(StartedAt::describe)),
        ("earlier tasks", task.about_earlier.clone()),
        (
            "worktree",
            has_worktree.then(|| worktree.to_string_lossy().into_owned()),
        ),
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
        ("scope", (!patterns.is_empty()).then(|| patterns.join(", "))),
        ("reads", reach.as_ref().map(Reach::describe)),
        ("commit", commit.clone()),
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
        ("not dropped", not_dropped(daemon, details)),
        (
            not_pushed,
            push_failed.as_ref().map(|failed| failed.detail.clone()),
        ),
        ("runs", runs),
        ("retries", retries(task, here)),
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

/// What keeps the rules about the closed pull request from dropping the task.
fn not_dropped(daemon: &Address, details: &TaskDetails) -> Option<String> {
    let refused = refused(daemon, &details.drop_rules, details.task.id);
    let why: Vec<_> = { details.rule_put_off.clone().into_iter() }
        .chain(refused)
        .collect();
    (!why.is_empty()).then(|| why.join("; "))
}

/// Which rules about the closed pull request Nook follows no more, because the drop was refused.
fn refused(daemon: &Address, rules: &[DropRule], id: TaskId) -> Option<String> {
    let refused = rules.iter().filter(|known| known.refused);
    let refused = refused.map(|known| match known.rule {
        CloseRule::Label => format!("the label \"{WONTFIX}\""),
        CloseRule::IssueNotPlanned { issue } => format!("issue #{issue}"),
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
    let checks = status.into_iter().flat_map(|status| &status.checks);
    let ended: Vec<_> = checks
        .filter_map(|check| Some([one_line(&check.name), one_line(&check.about_end()?)]))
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
        text += &reach::repositories(run.repositories.as_ref(), &of_run);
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
        .map(|process| {
            [
                name.clone(),
                process.pid.to_string(),
                one_line(&process.command),
            ]
        })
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
    let stem = log.stdout.with_extension("");
    one_line(&stem.to_string_lossy()) + ".{stdout,stderr}"
}

#[cfg(test)]
mod tests {
    use nook_core::event::{AgentExtended, AgentNote, NoteIssue};
    use nook_core::pull_request::{
        Checks, Mergeability, Open, Problem, PullRequestState, PullRequestStatus, Readiness, Rules,
    };
    use std::slice;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_core::activity::Activity;
    use nook_core::during::{GatesDuring, HearsGates};
    use nook_core::queue::Priority;
    use nook_core::requests::{AskedBy, AskedPart};
    use nook_core::status::{AgentReport, Operations, OperationsLog, TaskReport};
    use nook_core::task::{TaskId, TaskState};

    use nook_client::ssh::Host;
    use nook_core::issue::known::{IssueSync, LeftOut};
    use nook_core::paths::NookDir;

    use serde_json::{Value, json};

    use nook_core::event::StartFailed;
    use nook_core::limit_wait::NoResume;
    use nook_core::next_start::{NextStart, StartReason, StartReport};
    use nook_core::retry::auto::AutoRetryReport;

    use nook_client::clock::{Now, TimeZone};

    use super::{
        CloseRule, DropRule, activity, after_limit, agent_sections, issues_text, not_started,
        operations, pull_request_line, retries, rows, short_reason,
    };

    #[test]
    fn a_task_says_that_it_waits_or_how_long_it_is_quiet() {
        let printed = UNIX_EPOCH + Duration::from_hours(1);
        let now = printed + Duration::from_mins(4);
        let task = |last_output, waits_for_user| TaskReport {
            id: TaskId::new(1).expect("the ID is valid"),
            branch: "nook/1".to_owned(),
            state: TaskState::Running,
            reason: "ready".to_owned(),
            waiting_check: None,
            held_back_by: Vec::new(),
            blocked_by: Vec::new(),
            about_earlier: None,
            priority: Priority::Normal,
            turn: None,
            activity: Some(Activity {
                last_output: Some(last_output),
                last_operation: None,
                waits_for_user,
            }),
            starts: Box::default(),
            from_file: None,
        };
        let lines = |task: &TaskReport| {
            let rows = rows(&[task], now);
            let row = rows.lines().nth(1).expect("the task has a row").to_owned();
            (row, activity(task, now))
        };
        let expected = |reason: &str, activity: Option<&str>| {
            let row = format!("1   running  nook/1  {reason}");
            (row, activity.map(str::to_owned))
        };

        assert_eq!(lines(&task(now, false)), expected("ready", None));
        assert_eq!(
            lines(&task(printed, false)),
            expected("ready · quiet 4m", Some("quiet 4m"))
        );
        assert_eq!(
            lines(&task(now, true)),
            expected("waits for you", Some("waits for you"))
        );
        assert_eq!(
            lines(&task(printed, true)),
            expected("waits for you", Some("waits for you · quiet 4m"))
        );
    }

    #[test]
    fn a_failed_task_says_when_it_is_retried_or_why_it_is_not() {
        let now = an_hour();
        let task = |starts| ended(TaskState::Failed, "lint failed", starts);
        let report = |same_gate: Option<&str>| AutoRetryReport {
            had: 1,
            left: 1,
            same_gate: same_gate.map(str::to_owned),
        };
        let planned = task(StartReport {
            auto_retries: Some(report(None)),
            next_start: Some(NextStart {
                at: now.at + Duration::from_secs(40),
                why: StartReason::AutoRetry,
            }),
            ..StartReport::default()
        });
        assert_eq!(short_reason(&planned, now), "lint failed · retry in 40s");
        assert_eq!(
            retries(&planned, now).as_deref(),
            Some("1 of 2, retry in 40s")
        );

        let failed = task(StartReport {
            auto_retries: Some(report(Some("lint"))),
            start_failed: Some(StartFailed {
                why: StartReason::AutoRetry,
                detail: "no\nagent".to_owned(),
            }),
            ..StartReport::default()
        });
        assert_eq!(
            short_reason(&failed, now),
            "lint failed · no retry yet: no agent"
        );
        assert_eq!(
            retries(&failed, now).as_deref(),
            Some("1 of 2, no more because \"lint\" failed twice in a row")
        );
        assert_eq!(
            not_started(&failed).as_deref(),
            Some("no retry yet: no\nagent")
        );
        assert_eq!(not_started(&planned), None);
        assert_eq!(retries(&task(StartReport::default()), now), None);
        assert_eq!(after_limit(&planned, now), None);
    }

    #[test]
    fn a_task_that_stopped_at_a_limit_says_when_it_is_resumed_or_why_it_is_not() {
        let now = an_hour();
        let task = |starts| ended(TaskState::Error, "usage limit", starts);
        let resumed = task(StartReport {
            auto_retries: Some(AutoRetryReport {
                had: 0,
                left: 2,
                same_gate: None,
            }),
            next_start: Some(NextStart {
                at: now.at + Duration::from_mins(65),
                why: StartReason::LimitOver,
            }),
            ..StartReport::default()
        });
        assert_eq!(
            short_reason(&resumed, now),
            "usage limit · resumes at 02:05"
        );
        assert_eq!(
            after_limit(&resumed, now).as_deref(),
            Some("resumes at 02:05, `nook task no-resume 1` prevents that")
        );
        // It is no retry.
        assert_eq!(retries(&resumed, now).as_deref(), Some("0 of 2"));

        let waits = task(StartReport {
            no_resume: Some(NoResume::TimeUnknown),
            ..StartReport::default()
        });
        let why = "no resume by itself: the end of the limit is not known";
        assert_eq!(short_reason(&waits, now), format!("usage limit · {why}"));
        assert_eq!(after_limit(&waits, now).as_deref(), Some(why));

        // It was due and did not start. A person can still end the tries.
        let failed = |why| {
            let detail = "the worktree is gone".to_owned();
            let failed = task(StartReport {
                start_failed: Some(StartFailed { why, detail }),
                ..StartReport::default()
            });
            after_limit(&failed, now)
        };
        let tries = "nook tries again to resume it, `nook task no-resume 1` prevents that";
        assert_eq!(failed(StartReason::LimitOver).as_deref(), Some(tries));
        assert_eq!(failed(StartReason::AutoRetry), None);
    }

    fn an_hour() -> Now<'static> {
        static UTC: TimeZone = TimeZone::UTC;
        Now {
            at: UNIX_EPOCH + Duration::from_hours(1),
            zone: &UTC,
        }
    }

    /// The task 1, which has stopped.
    fn ended(state: TaskState, reason: &str, starts: StartReport) -> TaskReport {
        TaskReport {
            id: TaskId::new(1).expect("the ID is valid"),
            branch: "nook/1".to_owned(),
            state,
            reason: reason.to_owned(),
            waiting_check: None,
            held_back_by: Vec::new(),
            blocked_by: Vec::new(),
            about_earlier: None,
            priority: Priority::Normal,
            turn: None,
            activity: None,
            starts: Box::new(starts),
            from_file: None,
        }
    }

    #[test]
    fn the_text_about_the_issues_says_when_they_were_read_and_which_have_no_task() {
        let read = UNIX_EPOCH + Duration::from_hours(1);
        let with = |last_read, problem: Option<&str>, no_tasks: Option<&str>, left_out: Vec<_>| {
            let issues = IssueSync {
                no_tasks: no_tasks.map(str::to_owned),
                circles: { left_out.iter() }
                    .take(1)
                    .map(|_| "#7 needs #12 needs #7".to_owned())
                    .collect(),
                repository: None,
                label: "nook".to_owned(),
                last_read,
                problem: problem.map(str::to_owned),
                left_out,
            };
            issues_text(&issues, read + Duration::from_mins(4))
        };
        let text = |last_read, problem, left_out| with(last_read, problem, None, left_out);
        assert_eq!(
            with(Some(read), None, Some("Git is\ntoo old"), Vec::new()),
            "issues labeled \"nook\": read 4m ago\n  no issue gets a task: Git is too old\n"
        );
        assert_eq!(
            text(Some(read), Some("no\nanswer"), Vec::new()),
            "issues labeled \"nook\": read 4m ago, no answer\n"
        );
        assert_eq!(
            text(None, Some("no answer"), Vec::new()),
            "issues labeled \"nook\": not read yet, no answer\n"
        );
        let left_out = |number, title: &str| LeftOut {
            number,
            title: title.to_owned(),
            reason: "it is blocked by #4".to_owned(),
            needs_agreement: false,
        };
        assert_eq!(
            text(
                Some(read),
                None,
                vec![left_out(7, "Fix it"), left_out(12, "Go")]
            ),
            "issues labeled \"nook\": read 4m ago\n  \
             in a circle: #7 needs #12 needs #7; what their tasks wait for stays as it was\n  \
             #7   Fix it  no task: it is blocked by #4\n  \
             #12  Go      no task: it is blocked by #4\n"
        );
    }

    #[test]
    fn a_note_says_which_run_left_it_if_there_are_several() {
        let left = |run, is_cut| AgentReport {
            run,
            agent: "claude".to_owned(),
            account: None,
            has_account: false,
            repositories: None,
            resumed: false,
            prompt: None,
            agent_prompt: None,
            added: AgentExtended::default(),
            fix: Vec::new(),
            last_message: None,
            note: Some(AgentNote {
                text: "look".to_owned(),
                is_cut,
                is_complete: true,
                before_sent_back: false,
            }),
            issue: None,
            session: None,
            operations: Operations::default(),
            gates_during: None,
        };

        let only = agent_sections(&[left(1, false)], &[]);
        assert_eq!(only, "\nnote of the agent\n  look\n");

        let both = agent_sections(&[left(1, false), left(2, true)], &[]);
        let notes = "\nnote of the agent of run 1\n  look\n\
             \nnote of the agent of run 2\n  look\n  (cut here, the last message has more)\n";
        assert!(both.ends_with(notes), "{both}");

        let opened = AgentReport {
            issue: Some(NoteIssue {
                number: 61,
                url: "https://github.com/yournook/app/issues/61".to_owned(),
            }),
            ..left(1, false)
        };
        assert_eq!(
            agent_sections(&[opened], &[]),
            "\nnote of the agent  issue #61 https://github.com/yournook/app/issues/61\n  look\n"
        );
    }

    #[test]
    fn the_account_of_each_run_that_has_started_is_named_if_one_is_not_the_default() {
        let work = json!({ "id": "0000000a", "name": "work" });
        let run = |number: u32, account: Value, has_account: bool| -> AgentReport {
            serde_json::from_value(json!({
                "run": number,
                "agent": "claude",
                "account": account,
                "has_account": has_account,
                "resumed": false,
                "prompt": null,
                "agent_prompt": null,
                "added": AgentExtended::default(),
                "fix": [],
                "last_message": null,
                "note": null,
                "issue": null,
                "session": null,
                "operations": Operations::default(),
                "gates_during": null,
            }))
            .unwrap()
        };
        let default = run(1, Value::Null, true);
        let of_work = run(2, work, true);
        let queued = run(3, Value::Null, false);

        let several = agent_sections(&[default.clone(), of_work.clone(), queued], &[]);
        assert!(several.contains("claude  account default\n"), "{several}");
        assert!(several.contains("claude  account work\n"), "{several}");
        assert_eq!(several.matches("account").count(), 2, "{several}");
        let only = agent_sections(&[of_work], &[]);
        assert!(only.contains("claude  account work\n"), "{only}");
        let unnamed = agent_sections(&[default.clone(), default], &[]);
        assert!(!unnamed.contains("account"), "{unnamed}");
    }

    #[test]
    fn what_nook_added_to_the_start_of_an_agent_is_shown_without_control_characters() {
        let run = AgentReport {
            run: 1,
            agent: "claude".to_owned(),
            account: None,
            has_account: false,
            repositories: None,
            resumed: false,
            prompt: Some("Fix it".to_owned()),
            agent_prompt: None,
            added: AgentExtended {
                args: vec!["--settings".to_owned(), "a\u{1b}[2J".to_owned()],
                variables: vec!["AGENT_CONFIG".to_owned()],
                sandbox: None,
            },
            fix: Vec::new(),
            last_message: None,
            note: None,
            issue: None,
            session: None,
            operations: Operations::default(),
            gates_during: None,
        };
        let part = |by| AskedPart {
            text: "Fix it".to_owned(),
            by,
            run: Some(1),
        };
        let rest = "\nadded by Nook for the agent\n  no sandbox\n  --settings\n  a\\u{1b}[2J\n  \
                    the variable AGENT_CONFIG\n";
        // The prompt is there once, with its run or as a part.
        assert_eq!(
            agent_sections(slice::from_ref(&run), &[part(AskedBy::User)]),
            format!("\nprompt\n  Fix it\n{rest}")
        );
        assert_eq!(
            agent_sections(slice::from_ref(&run), &[part(AskedBy::Issue)]),
            format!("\nasked by the issue, for run 1\n  Fix it\n{rest}")
        );
        let later = AskedPart {
            run: Some(2),
            ..part(AskedBy::Issue)
        };
        assert_eq!(
            agent_sections(&[run], &[later]),
            format!("\nasked by the issue, for run 2\n  Fix it\n\nprompt\n  Fix it\n{rest}")
        );
    }

    #[test]
    fn the_gates_that_sent_an_agent_back_are_shown_without_control_characters() {
        let gates = GatesDuring {
            hears: HearsGates::Yes,
            sent_back: vec![vec!["a\u{1b}[2J".to_owned()], vec!["fmt".to_owned()]],
            no_result: Vec::new(),
        };
        let run = AgentReport {
            run: 1,
            agent: "claude".to_owned(),
            account: None,
            has_account: false,
            repositories: None,
            prompt: None,
            agent_prompt: None,
            resumed: false,
            added: AgentExtended::default(),
            fix: Vec::new(),
            last_message: None,
            note: None,
            issue: None,
            session: None,
            operations: Operations::default(),
            gates_during: Some(gates),
        };
        assert_eq!(
            agent_sections(&[run], &[]),
            "\ngates before the agent ended\n  sent back 2 times by a\\u{1b}[2J; fmt\n"
        );
    }

    #[test]
    fn the_number_of_operations_says_what_is_not_known() {
        let counted = |total: Option<(usize, bool)>, refused| {
            let log = total.map(|(total, is_cut)| OperationsLog {
                total,
                is_cut,
                file: "agent.operations".into(),
            });
            operations(&Operations {
                refused,
                log,
                ..Operations::default()
            })
        };
        assert_eq!(counted(None, 0), None);
        assert_eq!(counted(None, 2).as_deref(), Some("2 refused"));
        assert_eq!(counted(Some((0, false)), 0).as_deref(), Some("0"));
        assert_eq!(
            counted(Some((12, true)), 1).as_deref(),
            Some("at least 12, 1 refused")
        );
    }

    #[test]
    fn only_the_rules_whose_drop_was_refused_are_named_with_what_drops_the_task_instead() {
        let nook = NookDir::new("/home/me/.nook");
        let there = Host::new("build", &nook).unwrap().into();
        let shown = |refused: [bool; 2]| {
            let rules = [CloseRule::Label, CloseRule::IssueNotPlanned { issue: 7 }];
            let rules = rules.into_iter().zip(refused);
            let rules: Vec<_> = rules
                .map(|(rule, refused)| DropRule { rule, refused })
                .collect();
            super::refused(&there, &rules, TaskId::new(3).unwrap())
        };
        let refused_for = |what: &str| {
            Some(format!(
                "Nook does not try again to drop the task for {what}, but `nook --host build \
                 task drop 3` drops it"
            ))
        };
        assert_eq!(shown([false, false]), None);
        let label = "the label \"nook: wontfix\"";
        assert_eq!(shown([true, false]), refused_for(label));
        assert_eq!(shown([false, true]), refused_for("issue #7"));
        let both = format!("{label} or issue #7");
        assert_eq!(shown([true, true]), refused_for(&both));
    }

    #[test]
    fn the_line_about_github_says_what_the_card_says() {
        let status = PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0de".to_owned(),
            base: "main".to_owned(),
            base_commit: None,
            mergeability: Mergeability::Clean,
            checks: Vec::new(),
            reviews: Vec::new(),
            comments: Vec::new(),
            has_more: false,
            is_draft: true,
            rules: Rules::Met,
            checks_registered: true,
        };
        let open = Readiness::Open(Open {
            has_other_commits: false,
            checks: Checks::Passed,
            stops: vec!["draft".to_owned()],
        });
        assert_eq!(
            pull_request_line(&status, &[], &open),
            "✓ checks passed, draft"
        );
        let problems = [
            Problem::Conflict("main"),
            Problem::ChecksFailed(vec!["test"]),
        ];
        assert_eq!(
            pull_request_line(&status, &problems, &Readiness::NeedsYou(problems.to_vec())),
            "conflicts with main, CI failed: test"
        );
        // A task that works again has the pull request of an earlier run.
        assert_eq!(
            pull_request_line(&status, &[], &Readiness::NotPushed),
            "open"
        );
        let merged = PullRequestStatus {
            state: PullRequestState::Merged,
            ..status
        };
        assert_eq!(
            pull_request_line(&merged, &[], &Readiness::Merged),
            "merged"
        );
    }
}
