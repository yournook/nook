//! When and why a task stopped and started again: `nook task history`.
//!
//! Nothing is recorded for it. It is read from the events of the task, with one entry for each stop
//! and each start, and for what decided about the task. [`Timeline`] is all that a client gets, and
//! it asks for that on its own, because it can be long.
//!
//! Every [`Event`] and every state that a task can come to has a place in this file, so a new one
//! does not compile before somebody decided what the history shows for it. A test does the same for
//! each new [`Trigger`](crate::transition::Trigger).
//!
//! It never guesses. If an event cannot be read, its entry says so. What other people or an agent
//! wrote is on one line, without escape sequences, and shortened.

use std::mem;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::cause::small::STEPS_PER_TASK;
use crate::config::OnFail;
use crate::event::{
    CheckOutcome, CheckResult, Event, RecordedEvent, StateChanged, Unused, Verdict, unix_millis,
};
use crate::issue::Issue;
use crate::lead::event::ByLead;
use crate::limit;
use crate::limit_wait::LimitStep;
use crate::prompt::parts::{GATES, REJECTED, has_part};
use crate::resume::without_question;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::text::{cut, plain};

/// The most entries that a client gets. They are the last ones.
const MOST: usize = 200;

/// The most characters of a reason. A list of files in conflict can be long.
const REASON: usize = 500;

/// The most characters of what the agent was told.
const TOLD: usize = 200;

/// What the recorded reason of each stop by the user says, after the step that ran.
const BY_USER: &str = "interrupted by the user";

/// How the recorded reason of an end at the limit of the plan begins.
const AT_LIMIT: &str = "usage limit";

/// Every stop and start of a task, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timeline {
    /// How many times the task stopped, also those that were left out.
    pub stops: u32,
    /// How many entries were left out, which are older than those that are here.
    pub left_out: usize,
    /// The last entries, at most 200.
    pub entries: Vec<Entry>,
}

/// One stop or start of a task, or what decided about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// When it was recorded.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// The run of the task that it belongs to, from 1. A start begins a new one.
    pub run: u32,
    /// What happened.
    pub what: What,
    /// Who did it, if that is known.
    pub by: Option<By>,
    /// Why, on one line, for a person.
    pub reason: Option<String>,
    /// What the agent was told that is new, on one line. `None` if there is nothing, or if no agent
    /// got it.
    pub told: Option<String>,
}

/// What happened to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// It was made without that a person had asked for it. The other tasks begin without an entry.
    Added,
    /// It stopped because something went wrong.
    Stopped,
    /// It stopped although nothing went wrong: at the limit of the plan, or because of the user.
    Paused,
    /// Something was recorded that cannot be read. It can be a stop, a start, or a detail.
    Unreadable,
    /// An agent works on it again.
    Retried,
    /// The agent goes on where it was.
    WentOn,
    /// The agent is to fix what is wrong.
    Fixing,
    /// The agent solved the conflict with the base branch that Nook asked it about before the gates.
    Solved,
    /// It did not, so a person has to.
    NotSolved,
    /// The user talks to the agent.
    Talked,
    /// The checks alone run again.
    Rechecked,
    /// The checks run again with newer changes of the tasks that it needs.
    Updated,
    /// The agent could not go on in its conversation, and began a new one in the same run.
    BeganAnew,
    /// The run changed nothing, so the task is what it was before.
    AsBefore,
    /// It waits for other tasks, whose changes conflict.
    Waits,
    /// Every gate passed.
    GatesPassed,
    /// A person has to look at it, and not because every gate passed.
    ToReview,
    Approved,
    Rejected,
    /// Nook could not start it when that was due, or its agent did not start and only its checks run.
    NoStart,
    /// Nook does not resume it after the limit.
    NoResume,
    Merged,
    Dropped,
    Cleaned,
}

/// Who did something to a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The user of Nook.
    User,
    /// Nook, by itself.
    Nook,
    /// Who wrote a comment on its closed pull request.
    Comment,
    /// The lead of the project or of its group, by itself.
    Lead,
}

impl What {
    /// The sign in front of the entry.
    #[must_use]
    pub fn sign(self) -> char {
        match self {
            Self::Added => '+',
            Self::Stopped | Self::Rejected | Self::NoStart | Self::Dropped => '✗',
            Self::Paused | Self::Waits | Self::NoResume => '‖',
            Self::Unreadable => '?',
            Self::Retried
            | Self::WentOn
            | Self::Fixing
            | Self::Talked
            | Self::Rechecked
            | Self::Updated
            | Self::BeganAnew => '↻',
            Self::AsBefore => '=',
            Self::ToReview | Self::NotSolved => '!',
            Self::Solved | Self::GatesPassed | Self::Approved | Self::Merged | Self::Cleaned => '✓',
        }
    }

    /// What a person reads after the sign. Only [`What::GatesPassed`], which has no reason, is longer
    /// than ten characters.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Stopped | Self::Paused => "stopped",
            Self::Unreadable => "unreadable",
            Self::Retried => "retried",
            Self::WentOn => "went on",
            Self::Fixing => "fixing",
            Self::Solved => "solved",
            Self::NotSolved => "not solved",
            Self::Talked => "talked",
            Self::Rechecked => "rechecked",
            Self::Updated => "updated",
            Self::BeganAnew => "began anew",
            Self::AsBefore => "as before",
            Self::Waits => "waits",
            Self::GatesPassed => "gates passed",
            Self::ToReview => "to review",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::NoStart => "no start",
            Self::NoResume => "no resume",
            Self::Merged => "merged",
            Self::Dropped => "dropped",
            Self::Cleaned => "cleaned",
        }
    }

    /// Whether the task stopped with it, so that it counts for [`Timeline::stops`].
    fn is_stop(self) -> bool {
        matches!(self, Self::Stopped | Self::Paused)
    }
}

/// What an entry says: what happened, who did it, and why.
type Said = (What, Option<By>, Option<String>);

/// Why the agent begins a new conversation after a limit, and does not go on in the one before.
const OVER_BUT_ANEW: &str = "the limit is over, in a new conversation";

/// Why Nook did not start the agent of a run that it had begun by itself.
const GIVEN_BACK: &str = "not started, because the branch has changed or cannot be read";

/// What a text for an agent has from Nook that the history names.
#[derive(Debug)]
struct ByNook {
    has_logs: bool,
    has_rejection: bool,
    /// The whole text for the agent of a fix. The user can take out of it what they wrote before.
    of_fix: Option<String>,
}

/// Reads the history of one task, event by event.
#[derive(Debug)]
pub(crate) struct Reader {
    /// The task after the last event.
    task: Option<Task>,
    /// Its runs after the last event, which know what each agent got and whether it goes on.
    history: History,
    /// Its last run, from 1.
    run: u32,
    entries: Vec<Entry>,
    /// The results of the last checks, or `None` if it is not known whether these are all.
    results: Option<Vec<CheckResult>>,
    /// Whether the next run is there for newer changes of other tasks.
    is_update: bool,
    /// What the next checks take over that somebody added to the branch.
    taken: Option<String>,
    /// The entry of the last start. The first start of a task has none.
    start: Option<usize>,
    /// Whether Nook says in the last run where the task stands, also if its agent does not go on:
    /// it began the run by itself, or the user began a conversation.
    has_opening: bool,
    /// What Nook wrote in the text for the agent of the last start. `None` if that has no text, or
    /// not yet.
    by_nook: Option<ByNook>,
    /// Why the agent that gets this text, once it starts, begins a new conversation in the same run.
    anew_because: Option<String>,
    /// Whether the user started the last run with the first prompt, which an agent may have already.
    has_first: bool,
    /// The comment because of which the last run started.
    comment: Option<String>,
    /// What there is to say of the lead that starts the next run, if one does.
    by_lead: Option<String>,
}

impl Reader {
    pub(crate) fn new() -> Self {
        Self {
            task: None,
            history: History::new(),
            run: 0,
            entries: Vec::new(),
            results: None,
            is_update: false,
            taken: None,
            start: None,
            has_opening: false,
            by_nook: None,
            anew_because: None,
            has_first: false,
            comment: None,
            by_lead: None,
        }
    }

    /// Takes in the next event of the task.
    pub(crate) fn take(&mut self, recorded: &RecordedEvent) {
        let waited = self.task.as_ref().is_some_and(waits_for_conflict);
        let Some(after) = Task::after(self.task.take(), recorded) else {
            return;
        };
        self.history.take(recorded.clone());
        self.run = after.runs;
        self.take_event(waited, &after, recorded);
        self.task = Some(after);
    }

    /// Takes in `recorded`, after which the task is as `after` says. `waited` is whether it waited
    /// before because the changes that it needs conflict.
    fn take_event(&mut self, waited: bool, after: &Task, recorded: &RecordedEvent) {
        let at = recorded.recorded_at;
        match &recorded.event {
            Event::StateChanged(change) => self.change_state(waited, after, change, at),
            Event::CheckResult(result) => {
                if let Some(results) = &mut self.results {
                    results.push(result.clone());
                }
            }
            Event::UpdatePrepared(_) => self.is_update = true,
            Event::CommitsTaken(taken) => self.taken = Some(taken.describe()),
            Event::AgentPrompted(prompted) => {
                self.anew_because.clone_from(&prompted.anew_because);
                let has_opening = self.has_opening || self.history.resumes();
                // What the user or an issue says is in the text too, and can have such a heading.
                let asked = &self.history.asked;
                let is_of_nook = |heading| !asked.iter().any(|part| part.text.contains(heading));
                let has = |heading| {
                    has_opening && is_of_nook(heading) && has_part(&prompted.prompt, heading)
                };
                self.by_nook = Some(ByNook {
                    has_logs: has(GATES),
                    has_rejection: has(REJECTED),
                    of_fix: self.history.fixes().then(|| prompted.prompt.clone()),
                });
            }
            Event::AgentStarted(_) => {
                if let Some(asks) = self.anew_because.take() {
                    let reason = without_question(&asks).to_owned();
                    self.add_start(at, (What::BeganAnew, Some(By::Nook), Some(reason)));
                }
                self.tell();
            }
            // That agent got nothing. Another one can still fail to start.
            Event::ConversationLeft(_) => self.tell(),
            Event::RetryTakenOver(_) => self.take_over(at),
            Event::Rescheduled(_) => self.change_agent(),
            Event::StartFailed(failed) => {
                self.add(
                    at,
                    (What::NoStart, Some(By::Nook), Some(failed.detail.clone())),
                );
            }
            // The change that starts the run comes right after it.
            Event::LeadActed(acted) if acted.step.is_some() => {
                let number = self.history.steps_of_leads;
                let says = format!("by the lead, {number} of {STEPS_PER_TASK}");
                self.by_lead = Some(format!("{says}: {}", acted.reason));
            }
            Event::ResumeDeclined(_) => self.add(at, by_you(What::NoResume, None)),
            // What is left of the conflict is recorded before the commit.
            Event::CommitRecorded(_) if self.history.solves() => self.add(at, came_of_it(after)),
            Event::TaskCreated(task) => {
                if let Some(by_lead) = task.by_lead.as_ref().filter(|it| it.by_itself) {
                    self.add(at, added(by_lead, task.issue.as_ref()));
                }
            }
            // None of these stops or starts a task. The change of the state after it says what came
            // of it, and `nook status` shows the rest.
            Event::CommitRecorded(_)
            | Event::DiffSummaryRecorded(_)
            | Event::ProcessGroupStarted(_)
            | Event::WorktreePrepared(_)
            | Event::RefsChanged(_)
            | Event::NoteLeft(_)
            | Event::ChecksPlanned(_)
            | Event::CheckStarted(_)
            | Event::CheckWaiting(_)
            | Event::SignalsFound(_)
            | Event::ConfigRecorded(_)
            | Event::RiskJudged(_)
            | Event::WorktreeCreated(_)
            | Event::PullRequestRecorded(_)
            | Event::PullRequestObserved(_)
            | Event::PullRequestUnreachable(_)
            | Event::PushFailed(_)
            | Event::IssueOpened(_)
            | Event::ProcessesLeft(_)
            | Event::AgentExtended(_)
            | Event::IssueChanged(_)
            | Event::IssueUpdated(_)
            | Event::BlockersChanged(_)
            | Event::PriorityChanged(_)
            | Event::OperationRefused(_)
            | Event::SessionReported(_)
            | Event::AgentUnheard(_)
            | Event::StartConflicted(_)
            | Event::StartFound(_)
            | Event::ChangesTaken(_)
            | Event::UpdateConflicted(_)
            | Event::TaskTakenIn(_)
            | Event::AgentSentBack(_)
            | Event::GateWithoutResult(_)
            | Event::ChecksRunAgain(_)
            | Event::ChecksNotRunAgain(_)
            | Event::AccountTaken(_)
            | Event::Replanned(_)
            | Event::ReposGiven(_)
            | Event::ReposCompared(_)
            | Event::PromptAdded(_)
            | Event::PromptChanged(_)
            | Event::NotDropped(_)
            | Event::BranchLeft(_)
            | Event::CommitsFound(_)
            // What a lead found out is with the reasons of the task.
            | Event::LeadActed(_)
            // It is about the retries of the whole project.
            | Event::RetriesAllowed(_) => {}
        }
    }

    /// Takes in that the next event, which is of this `kind`, cannot be read because of `why`. What
    /// its kind alone says still counts.
    pub(crate) fn miss(&mut self, kind: &str, at: SystemTime, why: &str) {
        if { self.task.as_ref() }.is_some_and(|task| task.state == TaskState::Running) {
            // It can be another text, or say that the agent did not get this one.
            self.by_nook = None;
            self.tell();
        }
        let Some(task) = &mut self.task else {
            return;
        };
        let reason = if task.miss(kind, why.to_owned()) {
            // It may have been the end of the last run, and the start of the next one or of checks.
            (self.results, self.start) = (None, None);
            format!("the reason is not known: {why}")
        } else {
            match kind {
                "check_result" => self.results = None,
                "update_prepared" => self.is_update = true,
                "retry_taken_over" => self.take_over(at),
                _ => {}
            }
            format!("{kind}: {why}")
        };
        self.add(at, (What::Unreadable, None, Some(reason)));
    }

    /// The history, once every event was taken in.
    pub(crate) fn finish(mut self) -> Timeline {
        let stops = { self.entries.iter() }.filter(|entry| entry.what.is_stop());
        let stops = u32::try_from(stops.count()).unwrap_or(u32::MAX);
        let left_out = self.entries.len().saturating_sub(MOST);
        Timeline {
            stops,
            left_out,
            entries: self.entries.split_off(left_out),
        }
    }

    fn change_state(&mut self, waited: bool, after: &Task, change: &StateChanged, at: SystemTime) {
        if change.from == TaskState::Running {
            // Only its end says whether the agent got what it was told.
            self.tell();
        }
        let (is_update, taken) = (mem::take(&mut self.is_update), self.taken.take());
        if change.starts_run() {
            self.begin_run(change);
            let mut said = began(change, after, is_update, taken);
            if let Some(says) = self.by_lead.take() {
                said = (said.0, Some(By::Lead), Some(says));
            }
            self.add_start(at, said);
        } else if let Some(said) = self.came_to(waited, after, change) {
            self.add(at, said);
        }
        if change.to == TaskState::Verifying {
            self.results = Some(Vec::new());
        }
    }

    /// What `change`, which starts no run, says about the task.
    fn came_to(&self, waited: bool, after: &Task, change: &StateChanged) -> Option<Said> {
        let recorded = Some(change.reason.clone());
        if change.conversation_gone {
            return Some((What::Stopped, None, recorded));
        }
        if change.goes_back() {
            // The recorded reason is that of the earlier stop then, unless the agent did not start.
            let is_earlier =
                change.back_from.is_some() && change.unused != Some(Unused::NotStarted);
            let reason = if !is_earlier {
                recorded
            } else if change.from == TaskState::Running {
                Some("nothing changed".to_owned())
            } else {
                // The commits are on the card of the task.
                Some(GIVEN_BACK.to_owned())
            };
            return Some((What::AsBefore, None, reason));
        }
        Some(match change.to {
            TaskState::Waiting if change.from == TaskState::Preparing => {
                (What::Waits, None, recorded)
            }
            TaskState::Queued if waited => (What::WentOn, None, recorded),
            TaskState::Verifying if change.from == TaskState::Verifying => {
                (What::Rechecked, Some(By::Nook), recorded)
            }
            // Its checks run all the same, because something else needs a look.
            TaskState::Verifying if change.unused == Some(Unused::NotStarted) => {
                (What::NoStart, None, recorded)
            }
            // These are the steps of a run, or moves in the queue.
            TaskState::Waiting
            | TaskState::Queued
            | TaskState::Preparing
            | TaskState::Running
            | TaskState::Verifying => return None,
            TaskState::Merged => (What::Merged, None, recorded),
            TaskState::Dropped => (What::Dropped, None, recorded),
            TaskState::Cleaned => (What::Cleaned, None, recorded),
            TaskState::Passed | TaskState::Failed | TaskState::NeedsReview | TaskState::Error => {
                self.ended(after, change)
            }
        })
    }

    /// How a run ended with `change`, or what a person decided about the task.
    fn ended(&self, after: &Task, change: &StateChanged) -> Said {
        if let Some(decision) = &change.decision {
            return match &decision.verdict {
                Verdict::Approved { reason } => by_you(What::Approved, reason.clone()),
                Verdict::Rejected { reason } => by_you(What::Rejected, Some(reason.clone())),
            };
        }
        let results = self.results.as_deref();
        if change.to == TaskState::Error {
            // The next gate can still run when the user stops the task. Before the gates of a run,
            // the results are those of an earlier one.
            let is_stopped = change.interrupted && change.from == TaskState::Verifying;
            let failed = results.filter(|_| is_stopped).and_then(failed_gates);
            stopped(after, change, failed)
        } else if change.to == TaskState::Failed {
            stopped(after, change, results.and_then(failed_gates))
        } else if change.to == TaskState::Passed || results.is_some_and(all_passed) {
            (What::GatesPassed, None, None)
        } else {
            (What::ToReview, None, Some(change.reason.clone()))
        }
    }

    /// Notes what `change`, which starts a run, says about the text for its agent.
    fn begin_run(&mut self, change: &StateChanged) {
        (self.by_nook, self.anew_because) = (None, None);
        self.has_opening = change.is_by_nook() || change.starts_conversation();
        let comment = change.rule.as_ref().and_then(|rule| rule.comment.as_ref());
        self.comment = comment.and_then(|comment| comment.reason.clone());
        // A conversation has the last text again, without a word of the user. A start by Nook has none.
        let retry = { change.retry.as_ref() }.filter(|_| !change.starts_conversation());
        let asked = retry.and_then(|retry| retry.prompt.as_deref());
        self.has_first = asked == self.history.first_prompt();
    }

    /// Takes in how much of its text the agent of the last start got, as far as that is known now.
    fn tell(&mut self) {
        let told = self.told();
        if let Some(entry) = self.last_start() {
            entry.told = told;
        }
    }

    /// What the agent of the last start got that is new, or the first prompt again.
    fn told(&self) -> Option<String> {
        let (got, by_nook) = (self.history.undelivered.got()?, self.by_nook.as_ref()?);
        let failed = self.results.as_ref().map(|results| {
            let failed = results.iter();
            let failed = failed.filter(|result| result.outcome != CheckOutcome::Passed);
            failed.count()
        });
        let logs = match failed {
            // The heading is one of what the user wrote then.
            Some(0) => None,
            Some(1) => Some("the log of the gate".to_owned()),
            Some(count) => Some(format!("the logs of {count} gates")),
            // Not every result can be read.
            None => Some("the logs of the gates".to_owned()),
        };
        let logs = logs.filter(|_| by_nook.has_logs);
        let rejected = { by_nook.has_rejection }.then(|| "why you rejected it".to_owned());
        let first = self.history.first_prompt();
        let again = first.filter(|first| self.has_first && got.iter().all(|text| text != first));
        // Nook leaves out the end of the last line.
        let is_in = |text: &&str| {
            let of_fix = by_nook.of_fix.as_ref();
            of_fix.is_none_or(|all| all.contains(text.trim_end()))
        };
        let got = got.iter().map(String::as_str).filter(is_in);
        let texts = got.chain(again).map(|text| {
            if Some(text) == first {
                "the first prompt".to_owned()
            } else {
                text.to_owned()
            }
        });
        let parts: Vec<_> = { logs.into_iter() }
            .chain(rejected)
            .chain(self.comment.clone())
            .chain(texts)
            .collect();
        (!parts.is_empty()).then(|| short(&parts.join("; "), TOLD))
    }

    fn last_start(&mut self) -> Option<&mut Entry> {
        self.entries.get_mut(self.start?)
    }

    /// The run that Nook had planned is one of the user. It never came about as one of Nook.
    fn take_over(&mut self, at: SystemTime) {
        let what = if self.history.resumes() {
            What::WentOn
        } else {
            What::Retried
        };
        // It is where it belongs in time, also after an entry that came since.
        if let Some(planned) = self.start {
            self.entries.remove(planned);
            self.add_start(at, by_you(what, None));
        }
    }

    /// The run that waits can have another agent, which cannot go on in the conversation.
    fn change_agent(&mut self) {
        let goes_on = self.history.resumes();
        if let Some(entry) = self.last_start()
            && entry.what == What::WentOn
            && !goes_on
        {
            entry.what = What::Retried;
            if entry.by == Some(By::Nook) {
                entry.reason = Some(OVER_BUT_ANEW.to_owned());
            }
        }
    }

    fn add_start(&mut self, at: SystemTime, said: Said) {
        self.start = Some(self.entries.len());
        self.add(at, said);
    }

    fn add(&mut self, at: SystemTime, (what, by, reason): Said) {
        self.entries.push(Entry {
            at,
            run: self.run,
            what,
            by,
            reason: reason.map(|reason| short(&reason, REASON)),
            told: None,
        });
    }
}

/// `text` on one line without escape sequences, with `…` in place of what is after `most`
/// characters.
fn short(text: &str, most: usize) -> String {
    let words = plain(text);
    let mut line = words.split_whitespace().collect::<Vec<_>>().join(" ");
    cut(&mut line, most);
    line
}

/// That a lead made the task by itself, from the `issue`.
fn added(by_lead: &ByLead, issue: Option<&Issue>) -> Said {
    let from = issue.map_or_else(String::new, |it| format!(", from #{}", it.number));
    let why = by_lead.reason.as_ref();
    let why = why.map_or_else(String::new, |why| format!(": {why}"));
    (
        What::Added,
        Some(By::Lead),
        Some(format!("by the lead{from}{why}")),
    )
}

fn by_you(what: What, detail: Option<String>) -> Said {
    let reason = detail.map_or_else(|| "by you".to_owned(), |detail| format!("by you: {detail}"));
    (what, Some(By::User), Some(reason))
}

/// How `change` starts a run of the task, which is so `after` it, with the commits `taken` over.
fn began(change: &StateChanged, after: &Task, is_update: bool, taken: Option<String>) -> Said {
    let recorded = Some(change.reason.clone());
    if change.auto_retry {
        let mut reason = "by itself".to_owned();
        if let Some(report) = after.retries.report() {
            let all = report.had.saturating_add(report.left);
            reason = format!("{reason}, {} of {all}", report.had);
        }
        return (What::Retried, Some(By::Nook), Some(reason));
    }
    if change.asks_to_solve() {
        return (What::Fixing, Some(By::Nook), recorded);
    }
    let goes_on = if change.resumes {
        What::WentOn
    } else {
        What::Retried
    };
    if change.limit_step == Some(LimitStep::Over) {
        let reason = if change.resumes {
            "the limit is over"
        } else {
            OVER_BUT_ANEW
        };
        return (goes_on, Some(By::Nook), Some(reason.to_owned()));
    }
    if change.rule.is_some() {
        return (What::Retried, Some(By::Comment), recorded);
    }
    if is_update {
        // The reason says who wanted it.
        return (What::Updated, None, recorded);
    }
    if change.starts_conversation() {
        return by_you(What::Talked, None);
    }
    if change.to == TaskState::Verifying {
        let gates = change.more_time.iter();
        let gates = gates.map(|gate| format!("{} {}", gate.name, limit::show(gate.timeout)));
        let gates = joined(gates).map(|gates| format!("more time for {gates}"));
        return by_you(What::Rechecked, joined(taken.into_iter().chain(gates)));
    }
    let faults = change.retry.iter().flat_map(|retry| &retry.fix);
    match joined(faults.map(ToString::to_string)) {
        None => by_you(goes_on, None),
        faults => by_you(What::Fixing, faults),
    }
}

/// What came of it that Nook asked the agent of `task`, whose commit is recorded, to solve a conflict
/// with the base branch.
fn came_of_it(task: &Task) -> Said {
    match task.base_conflict() {
        None => (What::Solved, None, None),
        Some(conflict) => {
            // Until the gates end, the reason of the task is how its agent did.
            let reason = format!("{}: {}", task.reason, conflict.describe());
            (What::NotSolved, None, Some(reason))
        }
    }
}

/// How `change` ended a run without a verdict of a person, after which the task is as `after` says.
/// `gates` are those that failed it, if some did.
fn stopped(after: &Task, change: &StateChanged, gates: Option<String>) -> Said {
    let own_end = change.end_before_stop();
    if change.interrupted && own_end.is_none() {
        // What follows is worth a look, such as a process that could not be ended.
        let rest = change.reason.split_once(BY_USER).map(|(_, rest)| rest);
        if let Some(gates) = gates {
            let rest = rest.unwrap_or_default();
            return (
                What::Stopped,
                None,
                Some(format!("{gates}, and you stopped it{rest}")),
            );
        }
        let reason = match rest {
            Some(rest) => format!("by you{rest}"),
            None => format!("by you: {}", change.reason),
        };
        return (What::Paused, Some(By::User), Some(reason));
    }
    let and = own_end.as_ref().map_or("", |_| ", and you stopped it");
    let ended = own_end.as_deref().unwrap_or(&change.reason);
    let (what, ended) = if change.usage_limit.is_some() {
        // Without a step, Nook does not wait for the end of the limit, and the rest says why.
        let rest = { change.limit_step.is_none() }.then(|| match ended.strip_prefix(AT_LIMIT) {
            Some(rest) => rest.to_owned(),
            None => format!("; {ended}"),
        });
        let rest = rest.unwrap_or_default();
        (What::Paused, format!("limit of the plan{rest}"))
    } else {
        (What::Stopped, gates.unwrap_or_else(|| ended.to_owned()))
    };
    let never = after.no_resume();
    let never = never.map_or_else(String::new, |never| format!(", {never}"));
    (what, None, Some(format!("{ended}{and}{never}")))
}

/// Whether `task` waits because the changes that it needs conflict.
fn waits_for_conflict(task: &Task) -> bool {
    { task.turn.as_ref() }.is_some_and(|turn| turn.conflict.is_some())
}

/// Whether there was a gate, and each one passed.
fn all_passed(results: &[CheckResult]) -> bool {
    !results.is_empty() && { results.iter() }.all(|it| it.outcome == CheckOutcome::Passed)
}

/// The gates that failed the task, such as `test: exit code 101`, or `None` if no result says so.
fn failed_gates(results: &[CheckResult]) -> Option<String> {
    let failed = { results.iter() }
        .filter(|it| it.on_fail == OnFail::Fail && it.outcome != CheckOutcome::Passed);
    joined(failed.map(|it| {
        let exited = || match it.exit_code {
            Some(code) => format!("exit code {code}"),
            None => "ended by a signal".to_owned(),
        };
        let how = it.did_not_finish().unwrap_or_else(exited);
        format!("{}: {how}", it.name)
    }))
}

/// `parts` with a comma between them, or `None` if there are none.
fn joined(parts: impl Iterator<Item = String>) -> Option<String> {
    let parts: Vec<_> = parts.collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{By, Entry, Timeline, What};

    pub(crate) fn sample_timeline() -> Timeline {
        let at = |seconds: u64| UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds);
        Timeline {
            stops: 3,
            left_out: 2,
            entries: vec![
                Entry {
                    at: at(0),
                    run: 1,
                    what: What::Added,
                    by: Some(By::Lead),
                    reason: Some("by the lead, from #52: Nothing blocks it.".to_owned()),
                    told: None,
                },
                Entry {
                    at: at(0),
                    run: 1,
                    what: What::Stopped,
                    by: None,
                    reason: Some("test: exit code 101".to_owned()),
                    told: None,
                },
                Entry {
                    at: at(60),
                    run: 2,
                    what: What::Retried,
                    by: Some(By::Nook),
                    reason: Some("by itself, 1 of 2".to_owned()),
                    told: Some("the log of the gate".to_owned()),
                },
                Entry {
                    at: at(120),
                    run: 2,
                    what: What::GatesPassed,
                    by: None,
                    reason: None,
                    told: None,
                },
                Entry {
                    at: at(180),
                    run: 3,
                    what: What::Updated,
                    by: Some(By::Lead),
                    reason: Some("by the lead, 1 of 2: task 6 changed".to_owned()),
                    told: None,
                },
            ],
        }
    }
}

#[cfg(test)]
mod tests;
