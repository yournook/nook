//! Fixing what is wrong with a task after one confirmation of the user.
//!
//! [`faults`] is the only place that decides what can be fixed: the gates that a Failed
//! task did not pass, the problems of the pull request of a Passed or Failed one, and a
//! conflict with newer changes of the earlier tasks, also if the task needs review. The
//! user sees them with the [`FixPlan`] and confirms them, and the fix starts only if they
//! are still the same.
//!
//! The fix is another run of the task, like a retry, but its agent always works alone.
//! The agent gets a fixed text for each fault, and what belongs to it: the end of a log,
//! the files in conflict, or comments. No AI writes that text or decides to offer it.
//!
//! The text holds the end of a log itself, because an agent that works alone may not be
//! allowed to read a file outside its worktree. Of the comments, it holds only those of
//! people who belong to the repository. Anyone can comment in a public one, and nobody
//! watches this agent.

mod room;

use std::fmt::{self, Write as _};
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::OnFail;
use crate::conversation::{comments, conflict_with, how_it_ended};
use crate::event::{CheckOutcome, Verdict};
use crate::prompt::LONGEST_TEXT;
use crate::pull_request::{
    Comment, Conflict, JobEnd, Mergeability, Problem, PullRequestCheck, PullRequestStatus, cut_off,
};
use crate::requests::{Requests, asked_now};
use crate::retry::opening::TEXT_LIMIT;
use crate::status::{CheckReport, TaskDetails, TaskReport};
use crate::task::{TaskId, TaskState};
use crate::task_log::reports_failure;
use crate::text::plain;

/// How many bytes of logs the agent gets at most. They and the comments get only the room that
/// what the user asked for leaves in [`TEXT_LIMIT`]. A sentence of Nook about them can go over it.
const LOGS_LIMIT: usize = 48 * 1024;

/// How many bytes of one log the agent gets at most.
const LOG_LIMIT: usize = 16 * 1024;

/// How many bytes are read of the end of a log. Escape sequences in it are left out.
const READ_LIMIT: u64 = 256 * 1024;

/// How many bytes of comments the agent gets at most.
const COMMENTS_LIMIT: usize = 32 * 1024;

/// What is before each line of a log in the text for the agent.
const INDENT: &str = "\n    ";

/// What the agent is told after a comment that did not fit.
const CUT: &str = " [...]\n\nNook cut this comment here. All of it is on GitHub.\n\n";

/// How long the text of a fix can be: what the user asked for, which is no longer than
/// [`LONGEST_TEXT`], and what Nook says about the faults apart from logs and comments. The rest of
/// the 128 KiB that Linux allows is for the settings of the agent.
const LONGEST_FIX: usize = LONGEST_TEXT + room::OWN;

/// How many lines the user sees about one fault.
const DETAILS: usize = 3;

/// Something that is wrong with a task and that its agent can fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fault {
    /// A gate that fails the task did not pass.
    GateNotPassed {
        /// The name of the gate.
        name: String,
    },
    /// Newer changes of the tasks that this one needs conflict with its own.
    EarlierConflict {
        /// The earlier tasks, such as `task 1 and task 2`.
        tasks: String,
    },
    /// The pull request conflicts with its base branch.
    Conflict {
        /// The base branch.
        base: String,
    },
    /// The review of the pull request requests changes.
    ChangesRequested {
        /// The people who request them.
        by: Vec<String>,
    },
    /// A check of the pull request failed.
    CheckFailed {
        /// The name of the check.
        name: String,
    },
    /// A check of the pull request ended without a result.
    CheckCutOff {
        /// The name of the check.
        name: String,
        /// How often that happened on this commit.
        times: usize,
    },
    /// The pull request was closed without a merge.
    Closed,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GateNotPassed { name } => write!(f, "gate did not pass: {name}"),
            Self::EarlierConflict { tasks } => {
                write!(f, "conflict with the last changes of {tasks}")
            }
            Self::Conflict { base } => write!(f, "conflict with {base}"),
            Self::ChangesRequested { by } => write!(f, "changes requested by {}", by.join(", ")),
            Self::CheckFailed { name } => write!(f, "CI failed: {name}"),
            Self::CheckCutOff { name, times } => write!(f, "CI {}: {name}", cut_off(*times)),
            Self::Closed => f.write_str("the pull request was closed without a merge"),
        }
    }
}

/// A fault with what the user sees about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaultReport {
    /// What is wrong.
    #[serde(flatten)]
    pub fault: Fault,
    /// A few lines about it, such as those of the log that report a failure. They can be
    /// from anyone who can write to the pull request.
    pub details: Vec<String>,
}

/// What a fix of a task would do. The user confirms it. The answer to
/// [`Request::PlanFix`](crate::protocol::Request::PlanFix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixPlan {
    /// What is wrong. One fix is for all of it.
    pub faults: Vec<FaultReport>,
    /// The pull request that something is wrong with, if it is not only a gate.
    pub pull_request: Option<u64>,
    /// What the agent is told, which the user can change.
    pub prompt: String,
    /// How many comments the agent does not get, because their authors do not belong
    /// to the repository.
    pub ignored_comments: usize,
    /// The last event of the task that the plan knew. [`Request::FixTask`] needs it: what the
    /// user wrote for the task after it is added to the text, and nothing that was in the plan is.
    ///
    /// [`Request::FixTask`]: crate::protocol::Request::FixTask
    #[serde(default)]
    pub as_of: u64,
}

impl FixPlan {
    /// What is wrong, without the lines about it.
    #[must_use]
    pub fn faults(&self) -> Vec<Fault> {
        let faults = self.faults.iter();
        faults.map(|report| report.fault.clone()).collect()
    }

    /// What the agent is told if the user adds `added` and changes nothing else.
    #[must_use]
    pub fn prompt_with(&self, added: &str) -> String {
        self.prompt.clone() + &asked_now(added)
    }
}

/// The text of a fix that the user confirmed, with what they wrote for the task `after` the fix was
/// planned.
///
/// # Errors
///
/// Fails if an agent cannot get all of it.
pub(crate) fn with_added<'a>(
    prompt: &str,
    after: impl Iterator<Item = &'a str>,
) -> Result<String, Error> {
    let mut text = prompt.to_owned();
    for added in after {
        text = text.trim_end().to_owned() + "\n" + &asked_now(added);
    }
    if text.len() <= LONGEST_FIX {
        return Ok(text);
    }
    let kib = |bytes: usize| bytes.div_ceil(1024);
    Err(Error::other(format!(
        "the text of the fix is too long: it has {} KiB with everything that you asked for, and \
         an agent can get {} KiB; put a part of what you wrote in a file of the repository and \
         name that",
        kib(text.len()),
        kib(LONGEST_FIX)
    )))
}

/// What is wrong with the task of `details` that its agent can fix. It is empty for a
/// task that the user rejected, because only they can say what is wrong.
fn faults(details: &TaskDetails) -> Vec<Fault> {
    let decision = details.decision.as_ref();
    let was_rejected =
        decision.is_some_and(|decision| matches!(decision.verdict, Verdict::Rejected { .. }));
    let state = verdict_state(details);
    let has_faults = matches!(
        state,
        TaskState::NeedsReview | TaskState::Failed | TaskState::Passed
    );
    if !has_faults || was_rejected {
        return Vec::new();
    }
    let mut found: Vec<Fault> = failed_gates(details)
        .map(|gate| Fault::GateNotPassed {
            name: gate.result.name.clone(),
        })
        .collect();
    let conflict = details.update_conflict.as_ref();
    found.extend(conflict.map(|conflict| Fault::EarlierConflict {
        tasks: conflict.built_on.tasks(),
    }));
    if state == TaskState::NeedsReview {
        // A person decides about the task before anything else is done about it.
        return found;
    }
    for problem in details.pull_request_problems() {
        match problem {
            // There is nothing left to push to, and the user decides about the rest.
            Problem::Merged => {}
            Problem::ChecksCutOff(names, times) => {
                found.extend(names.into_iter().map(|name| Fault::CheckCutOff {
                    name: name.to_owned(),
                    times,
                }));
            }
            Problem::Closed => found.push(Fault::Closed),
            Problem::Conflict(base) => found.push(Fault::Conflict {
                base: base.to_owned(),
            }),
            Problem::ChangesRequested(by) => found.push(Fault::ChangesRequested {
                by: by.into_iter().map(str::to_owned).collect(),
            }),
            Problem::ChecksFailed(names) => {
                found.extend(names.into_iter().map(|name| Fault::CheckFailed {
                    name: name.to_owned(),
                }));
            }
        }
    }
    found
}

/// The state of the task of `details` as far as its commit goes, see
/// [`Task::verdict_state`](crate::task::Task::verdict_state).
fn verdict_state(details: &TaskDetails) -> TaskState {
    details.other_verdict.unwrap_or(details.task.state)
}

/// The gates that failed the Failed task of `details`.
fn failed_gates(details: &TaskDetails) -> impl Iterator<Item = &CheckReport> {
    let run = details.checked_run();
    let checks = details.checks.iter();
    checks.filter(move |check| {
        verdict_state(details) == TaskState::Failed
            && check.run == run
            && check.result.on_fail == OnFail::Fail
            && check.result.outcome != CheckOutcome::Passed
    })
}

/// Fails unless exactly `confirmed` is wrong with the task of `details`.
///
/// # Errors
///
/// Fails if nothing is wrong anymore, or something else is.
pub(crate) fn ensure_still(details: &TaskDetails, confirmed: &[Fault]) -> Result<(), Error> {
    let id = details.task.id;
    let found = faults(details);
    if found.is_empty() {
        return Err(nothing_to_fix(id));
    }
    if found != confirmed {
        return Err(Error::other(format!(
            "something else is wrong with task {id} by now, so no agent was started; look at it \
             again"
        )));
    }
    Ok(())
}

/// What a fix of the task of `details` would do, which has the events up to `as_of`. Reads the logs
/// that the agent gets.
///
/// Logs and comments get only the room that what the user asked for leaves, with the `adds` bytes
/// that they are about to add. If even the rest is too long, some faults are only named
/// ([`room`]). So whether a fix is too long depends on what they wrote alone.
///
/// # Errors
///
/// Fails if nothing is wrong that an agent can fix, or if there is a conflict and the
/// repository does not have the commit to merge.
pub(crate) fn plan(details: &TaskDetails, as_of: u64, adds: usize) -> Result<FixPlan, Error> {
    let task = &details.task;
    let found = faults(details);
    if found.is_empty() {
        return Err(nothing_to_fix(task.id));
    }
    let mut text = begin(task);
    let mut words = adds;
    for (heading, asked) in Requests::of(&details.asked).parts() {
        words += asked.len();
        text += &part(heading, asked);
    }
    let evidence = Evidence::of(details, &found, room::of_files(words));
    let uses_comments = found
        .iter()
        .any(|fault| matches!(fault, Fault::ChangesRequested { .. } | Fault::Closed));
    let is_on_github = |fault: &Fault| {
        !matches!(
            fault,
            Fault::GateNotPassed { .. } | Fault::EarlierConflict { .. }
        )
    };
    let pull_request = details.pull_request.as_ref().map(|open| open.number);
    let pull_request = pull_request.filter(|_| found.iter().any(is_on_github));
    let abouts = { found.iter() }.map(|fault| evidence.about(fault));
    let abouts = abouts.collect::<Result<Vec<About>, Error>>()?;
    let has_comments = uses_comments && !evidence.said.comments.is_empty();

    // How long the text is without any log or comment.
    let mut least = text.len() + asked_now("").len() + adds;
    let comments = |limit| {
        let said = evidence.said.text(limit);
        part("Comments on the pull request", &said)
    };
    if has_comments {
        least += comments(0).len();
    }
    let sizes = { found.iter().zip(&abouts) }.map(|(fault, about)| (fault, about.least()));
    let sizes: Vec<(&Fault, usize)> = sizes.collect();
    let fits = room::that_fit(&sizes, room::limit(words).saturating_sub(least));
    let (mut named, mut logs_left) = (Vec::new(), 0);
    for ((&fits, about), (fault, size)) in fits.iter().zip(&abouts).zip(sizes) {
        if fits {
            least += size;
            logs_left += about.logs.len();
        } else {
            named.push(fault.to_string());
        }
    }
    let named = (!named.is_empty()).then(|| room::named(&named));
    least += named.as_ref().map_or(0, String::len);
    let mut room = TEXT_LIMIT.saturating_sub(least);
    let comments = has_comments.then(|| {
        // The logs keep their part if there is not enough for both.
        let share = if logs_left > 0 { room * 2 / 5 } else { room };
        comments(COMMENTS_LIMIT.min(share))
    });
    room = room.saturating_sub(comments.as_ref().map_or(0, String::len));

    let mut faults = Vec::new();
    for ((fault, about), fits) in found.into_iter().zip(abouts).zip(fits) {
        if fits {
            let mut body = about.body;
            for log in about.logs {
                // A short one leaves its part to the next ones.
                let told = log.told(room / logs_left);
                room = room.saturating_sub(told.len());
                logs_left -= 1;
                body += &told;
            }
            text += &part(&about.heading, &body);
        }
        faults.push(FaultReport {
            fault,
            details: about.lines,
        });
    }
    text += &named.unwrap_or_default();
    text += &comments.unwrap_or_default();
    Ok(FixPlan {
        as_of,
        faults,
        pull_request,
        ignored_comments: if uses_comments {
            evidence.said.ignored
        } else {
            0
        },
        prompt: text,
    })
}

/// The beginning of the text for the agent that fixes `task`.
fn begin(task: &TaskReport) -> String {
    format!(
        "Fix what is wrong with task {}. An agent worked on it before you, in this worktree and \
         on the branch {}. What it changed is still here.\n\n\
         Nobody can answer questions while you work. When you are done, Nook commits what you \
         changed and runs every gate. Do not push, and do not remove or weaken a test or a gate \
         to make it pass.\n",
        task.id, task.branch
    )
}

fn part(heading: &str, body: &str) -> String {
    format!("\n## {heading}\n\n{}\n", body.trim_end())
}

/// What the agent is told about one fault, and the lines that the user sees.
#[derive(Default)]
struct About {
    heading: String,
    body: String,
    /// The logs that come after the `body`.
    logs: Vec<End>,
    lines: Vec<String>,
}

impl About {
    /// How many bytes the agent is told at least, with nothing of the logs but where they are.
    fn least(&self) -> usize {
        let logs = self.logs.iter().map(|log| log.told(0).len());
        part(&self.heading, &self.body).len() + logs.sum::<usize>()
    }
}

/// What there is to say about the faults of a task.
struct Evidence<'a> {
    details: &'a TaskDetails,
    status: Option<&'a PullRequestStatus>,
    said: Said<'a>,
    /// How many bytes the agent gets of each log.
    limit: usize,
    /// How many bytes it gets of the list of files of each conflict.
    files: usize,
}

impl<'a> Evidence<'a> {
    fn of(details: &'a TaskDetails, faults: &[Fault], files: usize) -> Self {
        let logs = faults.iter().map(|fault| match fault {
            // Standard output and standard error.
            Fault::GateNotPassed { .. } => 2,
            Fault::CheckFailed { .. } | Fault::CheckCutOff { .. } => 1,
            Fault::EarlierConflict { .. }
            | Fault::Conflict { .. }
            | Fault::ChangesRequested { .. }
            | Fault::Closed => 0,
        });
        let status = details.pull_request_status.as_ref();
        Self {
            details,
            status,
            said: Said::of(status),
            limit: LOG_LIMIT.min(LOGS_LIMIT / logs.sum::<usize>().max(1)),
            files,
        }
    }

    fn about(&self, fault: &Fault) -> Result<About, Error> {
        let (heading, body, lines) = match fault {
            Fault::GateNotPassed { name } => {
                let gate = failed_gates(self.details).find(|gate| gate.result.name == *name);
                let about = gate.map_or_default(|gate| gate_log(self.details, gate, self.limit));
                let heading = format!("Fix the gate that did not pass: {name}");
                return Ok(About { heading, ..about });
            }
            Fault::CheckFailed { name } => {
                let checks = self.status.into_iter().flat_map(|status| &status.checks);
                let mut failed = checks.filter(|check| check.outcome.counts_as_failed());
                let about = failed
                    .find(|check| check.name == *name)
                    .map_or_default(|check| check_log(check, self.limit));
                let heading = format!("Fix the check that failed on GitHub: {name}");
                return Ok(About { heading, ..about });
            }
            Fault::CheckCutOff { name, times } => {
                let mut checks = self.status.into_iter().flat_map(|status| &status.checks);
                let about = checks
                    .find(|check| check.name == *name && check.times_cut_off() == *times)
                    .map_or_default(|check| cut_off_log(check, *times, self.limit));
                let heading = format!("Find out why a check on GitHub was cut off: {name}");
                return Ok(About { heading, ..about });
            }
            Fault::EarlierConflict { tasks } => {
                let conflict = self.details.update_conflict.as_ref();
                let (start, files) = conflict.map_or_default(|conflict| {
                    (conflict.built_on.start.clone(), conflict.files.clone())
                });
                let body = format!(
                    "This task was made on top of the changes of {tasks}, which are others by \
                     now. The last ones conflict with this branch in these files:\n\n- {}\n\nTo \
                     solve it, run `git merge {start}`, which has the last changes of {tasks}. \
                     The repository has it already, so fetch nothing. Do not rebase: Nook never \
                     forces a push.",
                    room::listed(&files, self.files).join("\n- ")
                );
                let heading = format!("Solve the conflict with the last changes of {tasks}");
                (heading, body, files)
            }
            Fault::Conflict { base } => {
                let mergeability = self.status.map(|status| &status.mergeability);
                let Some(Mergeability::Conflict(
                    conflict @ Conflict {
                        files: Some(files), ..
                    },
                )) = mergeability
                else {
                    return Err(Error::other(format!(
                        "Nook could not get the last commit of {base} from GitHub; try again in a \
                         moment"
                    )));
                };
                let told = Conflict {
                    files: Some(room::listed(files, self.files)),
                    ..conflict.clone()
                };
                let body = format!(
                    "The pull request of the task cannot be merged. {}",
                    conflict_with(base, Some(&told), "To solve it")
                );
                let heading = format!("Solve the conflict with {base}");
                (heading, body, files.clone())
            }
            Fault::ChangesRequested { by } => {
                let body = format!(
                    "{} requested changes of the pull request. Do what the comments below ask \
                     for. Some may be about what has changed since.",
                    by.join(", ")
                );
                let lines = self.said.lines.iter().take(DETAILS).cloned().collect();
                ("Do what the review asks for".to_owned(), body, lines)
            }
            Fault::Closed => {
                let why = if self.said.comments.is_empty() {
                    "Nobody who belongs to the repository said why."
                } else {
                    "The comments below may say why, and the last ones most likely do."
                };
                let body = format!(
                    "The pull request was closed without a merge, so the changes were not \
                     wanted as they are. Do the task again in another way. {why} Your changes go \
                     into a new pull request."
                );
                // The reason comes last.
                let skipped = self.said.lines.len().saturating_sub(DETAILS);
                let lines = self.said.lines[skipped..].to_vec();
                ("Do the task again in another way".to_owned(), body, lines)
            }
        };
        Ok(About {
            heading,
            body,
            logs: Vec::new(),
            lines,
        })
    }
}

/// The comments of people who belong to the repository.
struct Said<'a> {
    comments: Vec<&'a Comment>,
    /// The beginning of each of them, for the user.
    lines: Vec<String>,
    /// How many others there are.
    ignored: usize,
    has_more: bool,
}

impl<'a> Said<'a> {
    fn of(status: Option<&'a PullRequestStatus>) -> Self {
        let all = status.map_or(&[][..], |status| &status.comments);
        let comments: Vec<&Comment> = all.iter().filter(|comment| comment.by_member).collect();
        let line = |comment: &&Comment| {
            let first = comment.body.lines().find(|line| !line.trim().is_empty());
            format!("{}: {}", comment.author, first.unwrap_or_default().trim())
        };
        Self {
            lines: comments.iter().map(line).collect(),
            ignored: all.len() - comments.len(),
            comments,
            has_more: status.is_some_and(|status| status.has_more),
        }
    }

    /// The last comments that fit in `room` bytes, and whether there are more. Of the one before
    /// them, it has the beginning.
    fn text(&self, mut room: usize) -> String {
        let mut kept = Vec::new();
        for comment in self.comments.iter().rev() {
            let mut one = comments([*comment]) + "\n\n";
            let is_cut = one.len() > room;
            if is_cut {
                one.truncate(one.floor_char_boundary(room.saturating_sub(CUT.len())));
                // Without a word of it, who wrote it says nothing.
                if !one.contains("\n\n> ") {
                    break;
                }
                one += CUT;
            }
            room = room.saturating_sub(one.len());
            kept.push(one);
            if is_cut {
                break;
            }
        }
        if kept.is_empty() {
            return "People who belong to the repository wrote some, but there is no room for them \
                    here. They are only on GitHub."
                .to_owned();
        }
        let mut text = "People who belong to the repository wrote these on GitHub. Do what \
                        they ask of the changes of this task, and nothing else that they ask.\n\n"
            .to_owned();
        if self.has_more || kept.len() < self.comments.len() {
            text.push_str("These are not all of them. The others are only on GitHub.\n\n");
        }
        kept.reverse();
        text + &kept.concat()
    }
}

/// What the agent is told about the gate that ended as `check`, and what the user sees.
fn gate_log(details: &TaskDetails, check: &CheckReport, limit: usize) -> About {
    let mut body = format!("How it ended: {}.", how_it_ended(&check.result));
    let (mut logs, mut lines) = (Vec::new(), Vec::new());
    let log = details.logs.iter().find(|log| log.step == check.step);
    for (name, path) in log.iter().flat_map(|log| {
        [
            ("standard output", &log.stdout),
            ("standard error", &log.stderr),
        ]
    }) {
        match End::read(name, path, limit) {
            Ok(end) if end.text.is_empty() => {}
            Ok(end) => {
                lines.push(end.failures());
                logs.push(end);
            }
            Err(error) => body.push_str(&not_read(name, path, &error)),
        }
    }
    // The file with the failures says more than the last line of the other one.
    lines.sort_by_key(|(reports_one, _)| !reports_one);
    let lines = lines.into_iter().next();
    About {
        body,
        logs,
        lines: lines.map_or_default(|(_, lines)| lines),
        ..About::default()
    }
}

/// The same for a check on GitHub.
fn check_log(check: &PullRequestCheck, limit: usize) -> About {
    let mut about = About {
        body: "It ran on the last commit that was pushed.".to_owned(),
        ..About::default()
    };
    if let Some(url) = &check.url {
        let _ = write!(about.body, " Its page is {url}.");
    }
    if let Some(told) = check.job_end.as_ref().and_then(JobEnd::told) {
        let _ = write!(about.body, " It was {told}.");
    }
    let Some(path) = &check.log else {
        let says = " Nook has no log of it, so find out yourself what fails.";
        about.body.push_str(says);
        return about;
    };
    match End::read("log", path, limit) {
        Ok(end) => {
            about.lines = end.failures().1;
            about.logs.push(end);
        }
        Err(error) => about.body.push_str(&not_read("log", path, &error)),
    }
    about
}

/// The same for one that was cut off this many `times`.
fn cut_off_log(check: &PullRequestCheck, times: usize, limit: usize) -> About {
    let about = check_log(check, limit);
    let why = if times > 1 {
        format!(
            "This check was cut off {times} times on the same commit. The code may be why, such \
             as a test that stops other processes or uses up the memory of the machine."
        )
    } else {
        "This check was cut off. Nobody knows why, and it may have nothing to do with the code."
            .to_owned()
    };
    let body = format!(
        "{why} It has no result, and no step of it failed. Change nothing if you find no reason \
         in the code.\n\n{}",
        about.body
    );
    About { body, ..about }
}

fn not_read(name: &str, path: &Path, error: &io::Error) -> String {
    format!(
        "\n\nIts {name} in {} could not be read: {error}.",
        path.display()
    )
}

/// The end of a log.
struct End {
    /// Which log it is, such as `standard error`.
    name: &'static str,
    path: PathBuf,
    text: String,
    /// Whether there is more before it.
    is_cut: bool,
}

impl End {
    /// Reads at most `limit` bytes of the end of the log `name` at `path`, in whole lines if
    /// they fit, and without escape sequences.
    fn read(name: &'static str, path: &Path, limit: usize) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(READ_LIMIT)))?;
        let mut bytes = Vec::new();
        file.take(READ_LIMIT).read_to_end(&mut bytes)?;
        let whole = plain(&String::from_utf8_lossy(&bytes));
        let whole = whole.trim_end();
        let mut from = whole.len().saturating_sub(limit);
        while !whole.is_char_boundary(from) {
            from += 1;
        }
        let is_cut = length > READ_LIMIT || from > 0;
        if is_cut
            && !whole[..from].ends_with('\n')
            && let Some(line) = whole[from..].find('\n')
        {
            from += line + 1;
        }
        Ok(Self {
            name,
            path: path.to_owned(),
            text: whole[from..].to_owned(),
            is_cut,
        })
    }

    /// What the agent is told about the log, with as much of its end as fits in `room` bytes.
    fn told(&self, room: usize) -> String {
        let (name, path) = (self.name, self.path.display());
        let end = last_lines(&self.text, room);
        let is_cut = self.is_cut || end.len() < self.text.len();
        let mut text = if is_cut && end.is_empty() {
            return format!(
                "\n\nThere is no room for its {name} here. All that Nook has of it is in {path}. If \
                 you cannot read that, find out yourself what fails."
            );
        } else if is_cut {
            format!(
                "\n\nIts {name} was too long and was cut. This is only the end of it. All that \
                 Nook has is in {path}.\n"
            )
        } else {
            format!("\n\nIts {name}:\n")
        };
        for line in end.lines() {
            text.push_str(if line.is_empty() { "\n" } else { INDENT });
            text.push_str(line);
        }
        text
    }

    /// The first lines that report a failure and true, or else the last line and false.
    fn failures(&self) -> (bool, Vec<String>) {
        let lines = || {
            let lines = self.text.lines().map(|line| without_time(line).trim());
            lines.filter(|line| !line.is_empty())
        };
        let failures: Vec<&str> = lines()
            .filter(|line| reports_failure(line.as_bytes()))
            .take(DETAILS)
            .collect();
        let reports_one = !failures.is_empty();
        let shown = if reports_one {
            failures
        } else {
            lines().next_back().into_iter().collect()
        };
        (reports_one, shown.into_iter().map(str::to_owned).collect())
    }
}

/// The last lines of `text` that fit in `room` bytes with their [`INDENT`], or the end of the last
/// one if that alone does not fit.
fn last_lines(text: &str, room: usize) -> &str {
    let mut left = room;
    let fitting = text.rsplit('\n').take_while(|line| {
        let rest = left.checked_sub(INDENT.len() + line.len());
        left = rest.unwrap_or_default();
        rest.is_some()
    });
    let kept = match fitting.map(|line| line.len() + 1).sum::<usize>() {
        0 => room.saturating_sub(INDENT.len()),
        lines => lines - 1,
    };
    &text[text.ceil_char_boundary(text.len().saturating_sub(kept))..]
}

fn nothing_to_fix(id: TaskId) -> Error {
    Error::other(format!(
        "there is nothing left to fix about task {id}, so no agent was started"
    ))
}

/// `line` without the time that GitHub Actions puts before each line of a log.
fn without_time(line: &str) -> &str {
    match line.split_once(' ') {
        Some((time, rest))
            if time.len() >= 20
                && time.ends_with('Z')
                && time.as_bytes()[..4].iter().all(u8::is_ascii_digit) =>
        {
            rest
        }
        _ => line,
    }
}

#[cfg(test)]
mod tests {
    use nook_test_support::TempHome;

    use super::{CUT, End, FixPlan, LONGEST_FIX, Said, last_lines, with_added};
    use crate::pull_request::Comment;

    #[test]
    fn what_was_added_after_the_plan_comes_last_and_the_text_stays_short_enough() {
        let planned = "Fix it.\n\n## Log\n\na test\n";
        let added = |text: &'static str| with_added(planned, [text].into_iter()).unwrap();
        let told = format!("{planned}\n## What the user asks for now\n\ntest");
        assert_eq!(added("test\n"), told);
        assert_eq!(with_added(planned, [].into_iter()).unwrap(), planned);

        let longest = "x".repeat(LONGEST_FIX);
        assert!(with_added(&longest, [].into_iter()).is_ok());
        assert!(with_added(&(longest + "x"), [].into_iter()).is_err());
    }

    #[test]
    fn a_log_gets_the_room_that_there_is_in_whole_lines_and_says_what_is_missing() {
        let text = "ä first\nsecond\n\nlast";
        // Each line has 5 bytes before it.
        for (room, kept) in [
            (100, text),
            (38, text),
            (37, "second\n\nlast"),
            (25, "second\n\nlast"),
            (24, "\nlast"),
            (9, "last"),
            (8, "ast"),
            (5, ""),
            (0, ""),
        ] {
            assert_eq!(last_lines(text, room), kept, "{room}");
        }
        assert_eq!(last_lines("aä", 6), "");

        let home = TempHome::new();
        let path = home.path().join("log");
        std::fs::write(&path, "first\nlast\n").unwrap();
        let log = End::read("log", &path, 100).unwrap();
        assert_eq!(log.told(100), "\n\nIts log:\n\n    first\n    last");
        let cut = log.told(9);
        assert!(cut.contains("was cut") && cut.ends_with(".\n\n    last"));
        let none = log.told(0);
        let is_named = none.contains(&path.display().to_string());
        assert!(is_named && none.contains("There is no room for its log here."));
    }

    #[test]
    fn of_the_comments_the_last_ones_fit_and_the_one_before_is_cut_where_that_shows() {
        let comments = ["first", "second", "third"].map(|body| Comment {
            author: "mika".to_owned(),
            body: format!("{body} {}", "ä".repeat(100)),
            by_member: true,
            path: None,
            line: None,
        });
        let said = Said {
            comments: comments.iter().collect(),
            lines: Vec::new(),
            ignored: 0,
            has_more: false,
        };
        let one = "mika:\n\n> third ".len() + 200 + 2;
        let all = said.text(1024);
        assert!(all.contains("> first") && !all.contains("not all of them"));
        assert!(!all.contains("Nook cut"), "{all}");

        let two = said.text(one + CUT.len() + "mika:\n\n> second".len());
        let end = format!("mika:\n\n> second{CUT}mika:\n\n> third ää");
        assert!(two.contains(&end) && !two.contains("first"), "{two}");
        assert!(two.contains("These are not all of them."), "{two}");

        let last = said.text(one);
        assert!(last.contains("> third ää"), "{last}");
        assert!(!last.contains("Nook cut") && !last.contains("second"));
        for room in [0, CUT.len() + 5] {
            let none = said.text(room);
            assert!(none.contains("there is no room for them here"), "{none}");
        }
    }

    #[test]
    fn what_the_user_adds_comes_last_and_has_a_heading() {
        let plan = FixPlan {
            faults: Vec::new(),
            pull_request: None,
            prompt: "Fix it.\n".to_owned(),
            ignored_comments: 0,
            as_of: 0,
        };
        assert_eq!(
            plan.prompt_with("Say fixed.\n"),
            "Fix it.\n\n## What the user asks for now\n\nSay fixed."
        );
    }
}
