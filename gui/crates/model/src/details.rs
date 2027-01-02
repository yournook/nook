//! Everything that is known of a task, as a list in the order in which a person needs it. Why it
//! needs the person is not in it: that is the [`Review`](crate::review::Review).

use nook_client::by_hand::in_the_way;
use nook_client::history::{Room, of_task};
use nook_client::text::{kept_advice, left_command, made_advice, made_rule, not_found};
use nook_protocol::by_hand::{CommitBy, CommitLine, NewCommit};
use nook_protocol::cause::CauseKind;
use nook_protocol::commits::TaskCommit;
use nook_protocol::event::{CheckOutcome, Risk, Verdict, WaitsFor};
use nook_protocol::limit;
use nook_protocol::line_note::LinePlace;
use nook_protocol::requests::AskedBy;
use nook_protocol::status::{
    AgentReport, CheckReport, LeftRunning, OperationsSource, StepLog, TaskDetails, UnfinishedCheck,
    UnfinishedState,
};
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_protocol::timeline::Timeline;
use nook_words::{list, said_by_daemon, say};

use crate::card::{Mark, Now, Tone};
use crate::clean::{everything, one_line, sentence};

mod pull_request;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    /// Beside the title, such as `3 files`.
    pub sub: Option<String>,
    pub items: Vec<Item>,
    /// An app puts it behind a button.
    pub is_seldom: bool,
}

/// Every text is cleaned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub mark: Option<(Mark, Tone)>,
    pub name: String,
    /// Beside the name, such as `Exit code 1`.
    pub more: Option<String>,
    /// At the right end, such as `1.2s`.
    pub right: Option<String>,
    pub look: Look,
    /// It is a note of the person on a line, which they can settle.
    pub note: Option<NoteOnLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoteOnLine {
    /// For [`Machine::settle_note`](crate::Machine::settle_note).
    pub number: u64,
    pub is_settled: bool,
}

/// What to show if a person chooses the item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Text(String),
    /// See [`Machine::log`](crate::Machine::log).
    Log {
        step: String,
        /// It is still written.
        grows: bool,
    },
    /// See [`Machine::file`](crate::Machine::file).
    File {
        path: String,
        is_new: bool,
        /// `None` for a binary file.
        added: Option<u64>,
        removed: Option<u64>,
    },
    /// See [`Machine::diff`](crate::Machine::diff).
    Changes,
    /// See [`Machine::commit`](crate::Machine::commit).
    Commit {
        hash: String,
    },
    /// See [`Machine::history`](crate::Machine::history) and [`history`].
    History,
}

impl Item {
    fn new(name: impl Into<String>, look: Look) -> Self {
        Self {
            mark: None,
            name: name.into(),
            more: None,
            right: None,
            look,
            note: None,
        }
    }

    fn text(name: impl Into<String>, text: &str) -> Self {
        Self::new(name, Look::Text(everything(text.trim_end())))
    }
}

fn section(title: &str, sub: Option<String>, items: Vec<Item>) -> Option<Section> {
    (!items.is_empty()).then(|| Section {
        title: title.to_owned(),
        sub,
        items,
        is_seldom: false,
    })
}

/// `commits` is empty until they were read.
#[must_use]
pub fn sections(task: &Task, details: &TaskDetails, commits: &[TaskCommit]) -> Vec<Section> {
    let causes = { details.task.needs_you.iter() }.flat_map(|it| &it.causes);
    let kinds: Vec<CauseKind> = causes.map(|cause| cause.kind).collect();
    let is_about_github = kinds.iter().any(|kind| {
        matches!(
            kind,
            CauseKind::PushFailed | CauseKind::UpdateFailed | CauseKind::CiFailed
        )
    });
    let last = details.checked_run();
    let often = [
        section(
            say!("Asked"),
            details.agent.as_deref().map(one_line),
            asked(details),
        ),
        section(say!("Your notes on lines"), None, line_notes(task)),
        section(say!("The issue"), None, about_issue(details)),
        by_hand(details),
        section(say!("In the worktree"), None, worktree(details)),
        why_it_needed_you(details),
        section(say!("Why it stopped"), None, why_it_stopped(task, details)),
        section(say!("The agent left a note"), None, notes(details)),
        not_pushed(details).filter(|_| !is_about_github),
        kept_output(details),
        pull_request(details, commits.len()),
        details.risk.as_ref().and_then(risk),
        gates(details, last),
        section(
            say!("Commits"),
            Some(commits.len().to_string()),
            commit_items(details, commits),
        ),
        changes(details),
    ];
    let (written, read): (Vec<_>, Vec<_>) = { details.logs.iter() }
        .filter(|log| !log.is_gate())
        .partition(|log| !log.ended);
    let logs =
        |logs: Vec<&StepLog>| section(say!("Logs"), None, logs.into_iter().map(step).collect());
    let mut seldom = vec![
        section(say!("What the agent said"), None, messages(details)),
        operations(details),
        decision(details),
        history_of(details),
        start(details),
        section(say!("Still ran afterwards"), None, left_running(details)),
        section(say!("Pulled while it ran"), None, pulled(details)),
        made_by_setup(details),
        logs(read),
    ];
    let earlier = (1..details.runs).rev().filter(|&run| run != last);
    seldom.extend(earlier.map(|run| gates(details, run)));
    let seldom = seldom.into_iter().flatten().map(|section| Section {
        is_seldom: true,
        ..section
    });
    // A log that is being written is what there is to see of a task that works.
    let often = often.into_iter().chain([logs(written)]).flatten();
    often.chain(seldom).collect()
}

pub(crate) fn of_run(name: &str, run: u32) -> String {
    if run > 1 {
        say!("{name}, run {run}", name, run)
    } else {
        name.to_owned()
    }
}

/// What a person asked beyond the title, which is the first line of it. `None` if that is all.
#[must_use]
pub fn beyond_title<'a>(asked: &'a str, title: &str) -> Option<&'a str> {
    let asked = asked.trim_start();
    let (first, rest) = asked.split_once('\n').unwrap_or((asked, ""));
    let text = if one_line(first) == title {
        rest.trim_start()
    } else {
        asked
    };
    (!text.is_empty()).then_some(text)
}

fn asked(details: &TaskDetails) -> Vec<Item> {
    let parts = details.asked.iter().map(|part| {
        let by = match (part.by, &details.issue) {
            (AskedBy::Issue, Some(issue)) => say!("From issue #{number}", number = issue.number),
            (AskedBy::Issue, None) => say!("From the issue").to_owned(),
            (AskedBy::User, _) => say!("By you").to_owned(),
        };
        let name = match part.run {
            Some(run) => of_run(&by, run),
            None => say!("{by}, for the next run", by),
        };
        let first = part.text.lines().find(|line| !line.trim().is_empty());
        Item {
            more: first.map(one_line),
            ..Item::text(name, &part.text)
        }
    });
    let mut items: Vec<Item> = parts.collect();
    let last = details.agent_runs.last();
    let whole = last.and_then(|run| run.agent_prompt.as_deref().zip(run.prompt.as_deref()));
    if let Some((whole, prompt)) = whole
        && whole.trim() != prompt.trim()
    {
        items.push(Item::text(say!("The whole text for the agent"), whole));
    }
    items
}

/// Those that are settled are last.
fn line_notes(task: &Task) -> Vec<Item> {
    let settled = task.line_notes.iter().filter(|note| note.is_settled);
    let notes = task.open_notes().into_iter().chain(settled);
    let items = notes.map(|note| {
        let LinePlace { path, line, .. } = &note.place;
        let right = match (note.is_settled, note.is_gone) {
            (true, _) => Some(say!("settled")),
            (false, true) => Some(say!("the line is gone")),
            (false, false) => None,
        };
        let whole = format!("{}\n\n{}", note.code.trim(), note.text);
        Item {
            more: Some(one_line(&note.text)),
            right: right.map(str::to_owned),
            note: Some(NoteOnLine {
                number: note.number,
                is_settled: note.is_settled,
            }),
            ..Item::text(format!("{}:{line}", one_line(path)), &whole)
        }
    });
    items.collect()
}

fn about_issue(details: &TaskDetails) -> Vec<Item> {
    let changed = details.about_issue().map(|now| {
        let now = sentence(&one_line(&now));
        Item::text(say!("The issue changed"), &now)
    });
    let failed = details.issue_write_failed.as_deref().map(|why| {
        let text = format!(
            "{}\n\n{}",
            sentence(&said_by_daemon(why)),
            say!("nook tries again.")
        );
        Item::text(say!("The issue does not have this state"), &text)
    });
    changed.into_iter().chain(failed).collect()
}

fn by_hand(details: &TaskDetails) -> Option<Section> {
    let found = details.task.by_hand.as_ref()?;
    let item = |line: &CommitLine, right: String| {
        let CommitLine {
            hash,
            author,
            subject,
        } = line;
        let text = {
            let (commit, by) = (
                say!("Commit {hash}", hash),
                say!("Author: {author}", author),
            );
            format!("{commit}\n{by}\n\n{subject}\n\n{right}\n")
        };
        Item {
            right: Some(right),
            ..Item::text(one_line(&line.describe()), &text)
        }
    };
    let new = found.commits.iter();
    let mut items: Vec<Item> = new
        .map(|commit| item(&commit.line, sentence(commit.by.describe())))
        .collect();
    if found.is_rewritten() {
        let lost = found.lost.iter();
        items.extend(lost.map(|line| item(line, say!("Lost if you go on").to_owned())));
    }
    section(&sentence(&one_line(&found.describe())), None, items)
}

fn worktree(details: &TaskDetails) -> Vec<Item> {
    let now = details.worktree_now.as_ref().map_or_default(in_the_way);
    let items = now.iter().map(|said| {
        let said = sentence(&one_line(said));
        Item::text(said.clone(), &said)
    });
    items.collect()
}

/// Once it is decided.
fn why_it_needed_you(details: &TaskDetails) -> Option<Section> {
    if details.task.needs_you.is_some() {
        return None;
    }
    let items = details.signals.iter().map(|signal| {
        let detail = sentence(&one_line(&said_by_daemon(&signal.detail)));
        Item {
            more: Some(detail.clone()),
            ..Item::text(signal.kind.words(), &detail)
        }
    });
    section(say!("Why it needed you"), None, items.collect())
}

fn why_it_stopped(task: &Task, details: &TaskDetails) -> Vec<Item> {
    let has_reason = match task.state {
        // Otherwise, that is why it needs the person.
        TaskState::Failed | TaskState::Error => details.task.needs_you.is_none(),
        TaskState::Dropped => true,
        _ => false,
    };
    let reason = said_by_daemon(&details.task.reason);
    let item = has_reason.then(|| Item::text(sentence(&one_line(&reason)), &reason));
    item.into_iter().collect()
}

/// Those that are not among the reasons, because the task did not get that far or is decided.
fn notes(details: &TaskDetails) -> Vec<Item> {
    if !details.signals.is_empty() && details.task.needs_you.is_some() {
        return Vec::new();
    }
    let runs = details.agent_runs.iter().rev();
    let notes = runs.filter_map(|report| {
        let note = report.note.as_ref()?;
        let text = match note.caveat() {
            Some(caveat) => format!("({})\n\n{}", sentence(&caveat), note.text),
            None => note.text.clone(),
        };
        Some(Item {
            more: Some(one_line(&note.first_line())),
            right: { report.issue.as_ref() }
                .map(|issue| say!("Issue #{number}", number = issue.number)),
            ..Item::text(of_run(say!("Note of the agent"), report.run), &text)
        })
    });
    notes.collect()
}

fn messages(details: &TaskDetails) -> Vec<Item> {
    let runs = details.agent_runs.iter().rev();
    let messages = runs.filter_map(|report| {
        let message = report.last_message.as_ref()?;
        let mut text = message.text.trim_end().to_owned();
        if message.is_cut {
            text += "\n\n";
            text += say!("The agent printed more before this, which is in its log.");
        }
        Some(Item::text(of_run(say!("Last message"), report.run), &text))
    });
    messages.collect()
}

fn not_pushed(details: &TaskDetails) -> Option<Section> {
    let failed = details.push_failed.as_ref()?;
    let title = if details.pull_request.is_some() {
        say!("Not pushed")
    } else {
        say!("No pull request")
    };
    let told = failed.told();
    let item = Item::text(sentence(&one_line(&told)), &told);
    section(title, None, vec![item])
}

fn kept_output(details: &TaskDetails) -> Option<Section> {
    let places = details.kept_output.iter();
    let places: Vec<String> = places.map(|it| it.to_string_lossy().into_owned()).collect();
    let text = format!("{}\n\n{}", places.join("\n"), kept_advice());
    let item = Item {
        right: Some(places.len().to_string()),
        ..Item::text(one_line(places.first()?), &text)
    };
    section(say!("Taken out of the worktree and kept"), None, vec![item])
}

fn pull_request(details: &TaskDetails, commits: usize) -> Option<Section> {
    let open = details.pull_request.as_ref()?;
    let problems = details.pull_request_problems();
    let sub = problems.first().map(pull_request::short).map(sentence);
    let name = format!("#{} {}", open.number, one_line(&open.title));
    let text = pull_request::text(details, open, commits);
    section(say!("Pull request"), sub, vec![Item::text(name, &text)])
}

fn risk(risk: &Risk) -> Option<Section> {
    let rules = risk.rules.iter().map(|rule| {
        let level = rule.level.words();
        let (reason, files) = (said_by_daemon(&rule.reason), rule.files.join("\n"));
        let text = {
            let changed = say!("These files changed:");
            format!(
                "{}\n\n{changed}\n\n{files}\n",
                say!("{level} risk: {reason}", level, reason)
            )
        };
        Item {
            right: Some(level.to_owned()),
            ..Item::text(one_line(&reason), &text)
        }
    });
    section(
        say!("Risk"),
        Some(risk.level.words().to_owned()),
        rules.collect(),
    )
}

fn gates(details: &TaskDetails, run: u32) -> Option<Section> {
    let checks = || details.checks.iter().filter(|check| check.run == run);
    // Their logs say that they began.
    let begun = details.logs.iter().filter(|log| {
        log.run == run && log.is_gate() && checks().all(|check| check.step != log.step)
    });
    let to_come = { details.unfinished_checks.iter() }
        .filter(|check| check.run == run)
        .filter_map(|check| gate_to_come(details, check));
    let checked = checks().map(|check| gate(details, check));
    let items = checked.chain(begun.map(step)).chain(to_come);
    let sub = (details.runs > 1).then(|| say!("Run {run} of {total}", run, total = details.runs));
    section(say!("Gates"), sub, items.collect())
}

fn gate(details: &TaskDetails, check: &CheckReport) -> Item {
    let result = &check.result;
    let (mark, tone, how) = match (result.outcome, result.exit_code) {
        (CheckOutcome::Passed, _) => (Mark::Good, Tone::Done, None),
        (CheckOutcome::Failed, Some(code)) => (
            Mark::Bad,
            Tone::Stopped,
            Some(say!("exit code {code}", code)),
        ),
        (CheckOutcome::Failed, None) => (Mark::Bad, Tone::Stopped, Some(say!("killed").to_owned())),
        (CheckOutcome::TimedOut, _) => (Mark::Bad, Tone::Stopped, result.did_not_finish()),
    };
    let limit = match details.given_limit(result) {
        Some(_) if result.outcome == CheckOutcome::TimedOut => Some(say!("your limit").to_owned()),
        Some(given) => Some(say!("with your limit {time}", time = limit::show(given))),
        None => None,
    };
    let from = result.taken_from.map(|run| say!("from run {run}", run));
    let more: Vec<String> = how.into_iter().chain(limit).chain(from).collect();
    let has_log = details.logs.iter().any(|log| log.step == check.step);
    let look = if has_log {
        Look::Log {
            step: check.step.clone(),
            grows: false,
        }
    } else {
        Look::Text(say!("The log was deleted.").to_owned())
    };
    // One that did not finish took as long as its limit, which is said already.
    let took = result.did_not_finish().is_none();
    Item {
        mark: Some((mark, tone)),
        more: (!more.is_empty()).then(|| sentence(&one_line(&list(more.clone())))),
        right: took.then(|| {
            let seconds = format!("{:.1}", result.duration.as_secs_f64());
            say!("{seconds}s", seconds)
        }),
        ..Item::new(one_line(&result.name), look)
    }
}

/// Such a gate has no log.
fn gate_to_come(details: &TaskDetails, check: &UnfinishedCheck) -> Option<Item> {
    let name = one_line(&check.name);
    let (mark, more, text) = match check.state {
        // These are known from their logs.
        UnfinishedState::Running | UnfinishedState::Stopped => return None,
        UnfinishedState::Waiting => {
            let waiting = details.task.waiting_check.as_ref()?;
            let why = match waiting.waits_for {
                WaitsFor::Task(_) => {
                    say!("Only one gate with exclusive = true runs at a time, over all projects.")
                }
                WaitsFor::Memory { .. } => {
                    say!(
                        "Memory is short. The gate starts when there is enough again, or when \
                         nothing else of nook works."
                    )
                }
            };
            let waiting = one_line(&waiting.to_string());
            let text = {
                let limit = say!("Its time limit counts from its start.");
                format!("{waiting}\n\n{why}\n{limit}")
            };
            (Mark::Open, Some(say!("Waits")), text)
        }
        UnfinishedState::ToCome => (Mark::Open, None, say!("It has not run yet.").to_owned()),
        UnfinishedState::DidNotRun => {
            let text = say!("It did not run.").to_owned();
            (Mark::Without, Some(say!("Did not run")), text)
        }
    };
    Some(Item {
        mark: Some((mark, Tone::Quiet)),
        more: more.map(str::to_owned),
        ..Item::text(name, &text)
    })
}

/// A gate has its name from nook.toml, and the other steps have theirs from nook.
pub(crate) fn name_of_step(step: &str, name: &str) -> String {
    let own = match step.rsplit('/').next() {
        Some("agent") => say!("agent", as "the name of a log"),
        Some("setup") => say!("setup", as "the name of a log"),
        Some("teardown") => say!("teardown", as "the name of a log"),
        _ => return one_line(name),
    };
    own.to_owned()
}

fn step(log: &StepLog) -> Item {
    let name = name_of_step(&log.step, &log.name);
    let (name, works) = if log.is_gate() {
        (name, Tone::Checks)
    } else {
        (of_run(&sentence(&name), log.run), Tone::Works)
    };
    let look = Look::Log {
        step: log.step.clone(),
        grows: !log.ended,
    };
    Item {
        mark: (!log.ended).then_some((Mark::Turns, works)),
        more: (!log.ended).then(|| say!("Runs now").to_owned()),
        ..Item::new(name, look)
    }
}

fn commit_items(details: &TaskDetails, commits: &[TaskCommit]) -> Vec<Item> {
    let items = commits.iter().map(|commit| {
        let hash = commit.hash.clone();
        let short = hash.get(..7).unwrap_or(&hash);
        let subject = commit.message.lines().next().unwrap_or_default();
        Item {
            more: Some(short.to_owned()),
            right: made_by(details, &hash).map(str::to_owned),
            ..Item::new(one_line(subject), Look::Commit { hash })
        }
    });
    items.collect()
}

/// `None` if the task has no commit but those of the agent.
fn made_by(details: &TaskDetails, hash: &str) -> Option<&'static str> {
    let by_hand = &details.commits_by_hand;
    let is_it = |commit: &&NewCommit| commit.line.hash == hash;
    match by_hand.iter().find(is_it).map(|commit| commit.by) {
        // Those of the base branch are among them, and nothing says which ones.
        None if details.has_base_commits => Some(say!("Not by hand")),
        _ if by_hand.is_empty() => None,
        Some(CommitBy::Person) => Some(say!("By you")),
        Some(CommitBy::Unknown) => Some(say!("By whom?")),
        Some(CommitBy::Agent) | None => Some(say!("By the agent")),
    }
}

fn changes(details: &TaskDetails) -> Option<Section> {
    let files = &details.diff.as_ref()?.files;
    let items = files.iter().map(|file| {
        let look = Look::File {
            path: file.path.clone(),
            is_new: file.is_new,
            added: file.added,
            removed: file.deleted,
        };
        Item::new(one_line(&file.path), look)
    });
    let all = (files.len() > 1).then(|| Item::new(say!("All changes"), Look::Changes));
    let sub = say!(one "{count} file", many "{count} files", count = files.len());
    section(
        say!("Changes"),
        Some(sub),
        all.into_iter().chain(items).collect(),
    )
}

/// What nook refused, and how much else the agent did. The list of all of it is only in the
/// terminal UI.
fn operations(details: &TaskDetails) -> Option<Section> {
    let runs = details.agent_runs.iter().rev();
    let runs: Vec<&AgentReport> = runs
        .filter(|run| run.operations.source != OperationsSource::NotStarted)
        .collect();
    let refused: u32 = runs.iter().map(|run| run.operations.refused).sum();
    let items = runs.iter().flat_map(|run| {
        let refused = run.operations.last_refused.iter().rev();
        refused.map(|refused| {
            let (kind, about) = refused.operation.describe();
            let what = sentence(&format!("{kind}  {}", one_line(&about)));
            let reason = sentence(&one_line(&said_by_daemon(&refused.refusal.reason)));
            let told = one_line(&refused.refusal.instead);
            Item {
                mark: Some((Mark::Bad, Tone::Stopped)),
                more: Some(reason.clone()),
                right: (run.run > 1).then(|| say!("Run {run}", run = run.run)),
                ..Item::text(
                    what.clone(),
                    &format!(
                        "{what}\n\n{reason}\n\n{}",
                        say!("The agent was told: {told}", told)
                    ),
                )
            }
        })
    });
    let sub = say!("{count} refused", count = refused);
    section(say!("What the agent did"), Some(sub), items.collect())
}

fn decision(details: &TaskDetails) -> Option<Section> {
    let decision = details.decision.as_ref()?;
    let (mark, word, reason) = match &decision.verdict {
        Verdict::Approved { reason } => {
            let mark = (Mark::Good, Tone::Done);
            (mark, say!("Approved by you"), reason.as_deref())
        }
        Verdict::Rejected { reason } => {
            let mark = (Mark::Bad, Tone::Stopped);
            (mark, say!("Rejected by you"), Some(&**reason))
        }
    };
    let reason = reason.unwrap_or(say!("No reason was given."));
    let text = {
        let commit = say!("Commit {hash}", hash = decision.commit);
        format!("{word}\n\n{reason}\n\n{commit}")
    };
    let item = Item {
        mark: Some(mark),
        more: Some(one_line(reason)),
        ..Item::text(word, &text)
    };
    section(say!("Decision"), None, vec![item])
}

fn history_of(details: &TaskDetails) -> Option<Section> {
    let times = match details.stops {
        0 => return None,
        count => say!(one "Stopped {count} time", many "Stopped {count} times", count = count),
    };
    let item = Item::new(say!("Every stop and start"), Look::History);
    section(say!("History"), Some(times), vec![item])
}

/// Every stop and start of a task, in lines that an app breaks itself.
#[must_use]
pub fn history(task: TaskId, history: &Timeline, now: Now<'_>) -> String {
    let room = Room {
        columns: None,
        is_narrow: true,
    };
    let lines = of_task(task, history, now, room);
    let lines = lines.iter().map(|line| one_line(&line.text));
    lines.collect::<Vec<_>>().join("\n")
}

fn start(details: &TaskDetails) -> Option<Section> {
    let start = details.start.as_ref()?;
    let commit = &start.commit;
    let said = start.describe().unwrap_or_else(|| {
        let short = commit.get(..7).unwrap_or(commit);
        say!("{commit} without changes of other tasks", commit = short)
    });
    let text = format!(
        "{}\n\n{commit}",
        say!("Its branch started at {said}.", said)
    );
    let item = Item::text(sentence(&one_line(&said)), &text);
    section(say!("Where it started"), None, vec![item])
}

fn left_running(details: &TaskDetails) -> Vec<Item> {
    let item = |left: &LeftRunning| {
        let processes = left.processes.iter().map(|process| {
            let command = one_line(&left_command(process));
            format!("{}  {command}", process.pid)
        });
        let processes: Vec<String> = processes.collect();
        let is_known = left.processes.iter().all(|it| it.started.is_some());
        let why = if is_known {
            say!(
                "nook did not stop this, because build tools leave some processes on purpose. It \
                 can have ended since. If you do not need it, stop it yourself."
            )
        } else {
            say!(
                "nook cannot tell whether what may be another program is still of this step, so \
                 it does not stop it. It can have ended since. Look what it is before you stop it \
                 yourself."
            )
        };
        let (right, said) = match processes.len() {
            0 => (None, sentence(not_found())),
            count => {
                let count = say!(one "{count} process", many "{count} processes", count = count);
                (Some(count), processes.join("\n"))
            }
        };
        let name = of_run(&sentence(&name_of_step(&left.step, &left.name)), left.run);
        Item {
            right,
            ..Item::text(name, &format!("{said}\n\n{why}"))
        }
    };
    details.left_running.iter().rev().map(item).collect()
}

fn pulled(details: &TaskDetails) -> Vec<Item> {
    let items = details.pulled.iter().map(|change| {
        let name = change.name.strip_prefix("refs/heads/");
        let why = say!(
            "The remote has this commit on the same branch, so it is no reason to look at the task."
        );
        let name = one_line(name.unwrap_or(&change.name));
        Item::text(name, &format!("{change}\n\n{why}"))
    });
    items.collect()
}

fn made_by_setup(details: &TaskDetails) -> Option<Section> {
    let made = &details.made_by_setup;
    let lines = made.iter().map(|made| {
        let ignore = one_line(&made.ignore);
        format!("{ignore}\n  {}\n", sentence(made_rule(made)))
    });
    let text = format!("{}\n{}", lines.collect::<String>(), made_advice());
    let item = Item {
        right: Some(made.len().to_string()),
        ..Item::text(say!("Left out of the change"), &text)
    };
    section(say!("Made by the setup"), None, vec![item]).filter(|_| !made.is_empty())
}

#[cfg(test)]
mod tests;
