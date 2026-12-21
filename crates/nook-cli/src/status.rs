//! `nook status`: show the tasks of a project, as text or as JSON.

use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_core::config::OnFail;
use nook_core::event::{
    CheckOutcome, CheckResult, Decider, Decision, DiffSummary, FileChange, PullRequest, Risk,
    Subject, Verdict,
};
use nook_core::limit;
use nook_core::paths::NookDir;
use nook_core::pattern::PathPattern;
use nook_core::project::{DisplayName, Project, ProjectName, Registry};
use nook_core::pull_request::{Problem, PullRequestState, PullRequestStatus, Readiness};
use nook_core::status::{
    AgentReport, StepLog, TaskDetails, TaskReport, UnfinishedCheck, UnfinishedState,
};
use nook_core::task::{TaskId, TaskState};
use serde::Serialize;

use nook_client as client;
use nook_client::text::{WAITS_FOR_YOU, one_line, quiet};

use crate::{current_project, terminal};

/// The `version` of the JSON output. Raise it when a field is removed, renamed,
/// or changes its meaning, and describe the new shape in `docs/status-json.md`.
const JSON_VERSION: u32 = 2;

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
#[derive(Debug, Args)]
pub struct StatusArgs {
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
    StatusArgs {
        task_id: id,
        closed,
        json,
    }: StatusArgs,
) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let registry = Registry::load(&nook)?;
    let project = current_project(&registry)?;
    let mut connection = client::connect(&nook)?;
    let text = if let Some(id) = id {
        let task = connection.task_details(project.name.clone(), id)?;
        if json {
            let task = TaskDetails {
                settled_in_run: None,
                ..task
            };
            to_json(&project, One { task })?
        } else {
            details(&task, SystemTime::now())
        }
    } else {
        let mut tasks = connection.tasks(project.name.clone())?;
        if closed {
            tasks.retain(|task| task.state.is_closed());
        }
        if json {
            to_json(&project, List { tasks })?
        } else if closed {
            closed_list(&registry.label(&project), &tasks)
        } else {
            list(&registry.label(&project), &tasks)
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

/// The open tasks, and how many are closed.
fn list(project: &str, tasks: &[TaskReport]) -> String {
    let project = one_line(project);
    if tasks.is_empty() {
        return format!("the project \"{project}\" has no tasks\n");
    }
    let (closed, open): (Vec<_>, Vec<_>) = tasks.iter().partition(|task| task.state.is_closed());
    let mut text = if open.is_empty() {
        format!("the project \"{project}\" has no open tasks\n")
    } else {
        rows(&open, SystemTime::now())
    };
    if !closed.is_empty() {
        let plural = if closed.len() == 1 { "" } else { "s" };
        let _ = writeln!(
            text,
            "\n{} closed task{plural}, see `nook status --closed`",
            closed.len()
        );
    }
    text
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

fn rows(tasks: &[&TaskReport], now: SystemTime) -> String {
    let header = ["ID", "STATE", "BRANCH", "REASON"].map(str::to_owned);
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
fn short_reason(task: &TaskReport, now: SystemTime) -> String {
    if let Some(waiting) = &task.waiting_check {
        return one_line(&waiting.to_string());
    }
    if task
        .activity
        .is_some_and(|activity| activity.waits_for_user)
    {
        return WAITS_FOR_YOU.to_owned();
    }
    let reason = one_line(&task.reason);
    match quiet(task.activity, now) {
        Some(quiet) => format!("{reason} · {quiet}"),
        None => reason,
    }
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

/// How many runs a task had, and which one its state is from if that is not the last.
fn runs_line(details: &TaskDetails) -> Option<String> {
    let runs = details.runs;
    match details.back_in_run {
        Some(run) => Some(format!("{runs}, nothing happened after run {run}")),
        None => (runs > 1).then(|| runs.to_string()),
    }
}

fn agent_line(agent: &str, interactive: bool) -> String {
    let how = if interactive { " (interactive)" } else { "" };
    format!("{agent}{how}")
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

/// The pull request of a task, what GitHub says about it, and why it says nothing newer.
fn pull_request_facts(details: &TaskDetails) -> Vec<(&'static str, String)> {
    let problems = details.pull_request_problems();
    let readiness = details.pull_request_readiness();
    let open = details.pull_request.as_ref();
    let status = details.pull_request_status.as_ref();
    let unreachable = details.pull_request_unreachable.as_ref();
    let line = |status| pull_request_line(status, &problems, &readiness);
    let facts = [
        open.map(|open| ("pull request", open.url.clone())),
        status.map(|status| ("on GitHub", line(status))),
        details
            .about_other_commits()
            .map(|said| ("other commits", said.to_owned())),
        unreachable.map(|unreachable| ("no answer", unreachable.detail.clone())),
        details.push_failed.as_ref().map(|failed| {
            let name = if open.is_some() {
                "not pushed"
            } else {
                "no pull request"
            };
            (name, failed.detail.clone())
        }),
    ];
    facts.into_iter().flatten().collect()
}

fn details(details: &TaskDetails, now: SystemTime) -> String {
    let TaskDetails {
        task,
        worktree,
        agent,
        interactive,
        prompt: _,
        issue,
        scope,
        agent_prompt: _,
        agent_runs,
        commit,
        runs: _,
        back_in_run: _,
        settled_in_run: _,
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
        push_failed: _,
        logs,
    } = details;
    let agent = agent.as_ref().map(|agent| agent_line(agent, *interactive));
    let mut facts = vec![["reason", &task.reason], ["branch", &task.branch]];
    let waiting = task.waiting_check.as_ref().map(ToString::to_string);
    if let Some(waiting) = &waiting {
        facts.insert(0, ["waiting", waiting]);
    }
    let activity = activity(task, now);
    if let Some(activity) = &activity {
        facts.insert(0, ["activity", activity]);
    }
    let worktree = worktree.to_string_lossy();
    if task.state != TaskState::Queued && !task.state.is_closed() {
        facts.push(["worktree", &worktree]);
    }
    if let Some(agent) = &agent {
        facts.push(["agent", agent]);
    }
    let issue = issue
        .as_ref()
        .map(|issue| format!("#{} {}, {}", issue.number, issue.title, issue.url));
    if let Some(issue) = &issue {
        facts.push(["issue", issue]);
    }
    let patterns: Vec<_> = scope.iter().map(PathPattern::to_string).collect();
    let patterns = patterns.join(", ");
    if !patterns.is_empty() {
        facts.push(["scope", &patterns]);
    }
    if let Some(commit) = commit {
        facts.push(["commit", commit]);
    }
    let on_github = pull_request_facts(details);
    facts.extend(on_github.iter().map(|(name, text)| [*name, text]));
    let runs = runs_line(details);
    if let Some(runs) = &runs {
        facts.push(["runs", runs]);
    }
    let facts: Vec<_> = facts.iter().map(|fact| fact.map(one_line)).collect();
    let mut text = format!("task {} {}\n{}", task.id, task.state, table("  ", &facts));

    text.push_str(&agent_sections(agent_runs));
    text.push_str(&check_sections(details));
    if let Some(risk) = risk {
        let _ = write!(text, "\n{}", risk_rules(risk));
    }
    if !signals.is_empty() {
        let rows: Vec<_> = signals
            .iter()
            .map(|signal| {
                let detail = match &signal.subject {
                    Some(subject) => format!("{subject}: {}", signal.detail),
                    None => signal.detail.clone(),
                };
                let log = match &signal.subject {
                    Some(Subject::Check { name }) => check_log(details, name),
                    _ => None,
                };
                let output =
                    log.map_or_else(String::new, |log| format!(", see {}", log_files(log)));
                [signal.kind.as_str().to_owned(), one_line(&detail) + &output]
            })
            .collect();
        let _ = write!(text, "\nsignals\n{}", table("  ", &rows));
    }
    if let Some(decision) = decision {
        let _ = write!(text, "\ndecision\n{}", decision_rows(decision));
    }
    if let Some(diff) = diff {
        let _ = write!(text, "\n{}", changes(diff));
    }
    text.push_str(&log_section(logs));
    text
}

/// The files of the logs of every run, if there are any.
fn log_section(logs: &[StepLog]) -> String {
    if logs.is_empty() {
        return String::new();
    }
    let rows: Vec<_> = logs
        .iter()
        .map(|log| {
            let name = one_line(&log.name);
            let name = if log.run > 1 {
                format!("{name} (run {})", log.run)
            } else {
                name
            };
            [name, log_files(log)]
        })
        .collect();
    format!("\nlogs\n{}", table("  ", &rows))
}

/// What the agent was asked to do, with the agent and the prompt of each run if it
/// ran more than once. The whole text that it got is left out if it is what the user
/// wrote. After that, the notes that it left.
fn agent_sections(runs: &[AgentReport]) -> String {
    let mut text = String::new();
    let several = runs.len() > 1;
    if several {
        let rows: Vec<_> = runs
            .iter()
            .map(|run| {
                let mut agent = one_line(run.agent.as_deref().unwrap_or("unknown"));
                if !run.fix.is_empty() {
                    let faults: Vec<_> = run.fix.iter().map(ToString::to_string).collect();
                    let _ = write!(agent, "  fix: {}", one_line(&faults.join(", ")));
                }
                [format!("run {}", run.run), agent]
            })
            .collect();
        let _ = write!(text, "\nagents\n{}", table("  ", &rows));
    }
    for run in runs {
        let of_run = if several {
            format!(" of run {}", run.run)
        } else {
            String::new()
        };
        if let Some(prompt) = &run.prompt {
            let _ = write!(text, "\nprompt{of_run}\n{}", indented(prompt));
        }
        if run.agent_prompt != run.prompt
            && let Some(whole) = &run.agent_prompt
        {
            let title = format!("whole text for the agent{of_run}");
            let _ = write!(text, "\n{title}\n{}", indented(whole));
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

/// What a person decided, why, and about which commit.
fn decision_rows(decision: &Decision) -> String {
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
    table("  ", &rows)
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
        let _ = write!(text, "\n{title}\n{}", table("  ", &rows));
    }
    text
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
fn risk_rules(risk: &Risk) -> String {
    let rows: Vec<_> = risk
        .rules
        .iter()
        .map(|rule| {
            let files: Vec<_> = rule.files.iter().map(|file| one_line(file)).collect();
            let detail = format!("{}: {}", one_line(&rule.reason), files.join(", "));
            [rule.level.to_string(), detail]
        })
        .collect();
    format!("risk {}\n{}", risk.level, table("  ", &rows))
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
        (CheckOutcome::TimedOut, _) => result
            .did_not_finish()
            .unwrap_or_else(|| format!("timed out after {seconds:.1}s")),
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
    use nook_core::event::{AgentNote, NoteIssue};
    use nook_core::pull_request::{
        Checks, Mergeability, Open, Problem, PullRequestState, PullRequestStatus, Readiness, Rules,
    };
    use std::time::{Duration, UNIX_EPOCH};

    use nook_core::activity::Activity;
    use nook_core::status::{AgentReport, TaskReport};
    use nook_core::task::{TaskId, TaskState};

    use super::{activity, agent_sections, pull_request_line, rows};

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
            activity: Some(Activity {
                last_output: Some(last_output),
                waits_for_user,
            }),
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
    fn a_note_says_which_run_left_it_if_there_are_several() {
        let left = |run, is_cut| AgentReport {
            run,
            agent: None,
            prompt: None,
            agent_prompt: None,
            fix: Vec::new(),
            last_message: None,
            note: Some(AgentNote {
                text: "look".to_owned(),
                is_cut,
                is_complete: true,
            }),
            issue: None,
        };

        let only = agent_sections(&[left(1, false)]);
        assert_eq!(only, "\nnote of the agent\n  look\n");

        let both = agent_sections(&[left(1, false), left(2, true)]);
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
            agent_sections(&[opened]),
            "\nnote of the agent  issue #61 https://github.com/yournook/app/issues/61\n  look\n"
        );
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
