//! The state of the details of one task: the list of what there is to look at,
//! what is chosen in it, and the text of that.

use std::collections::BTreeSet;
use std::time::SystemTime;

use nook_client::clock::Now;
use nook_client::text::{
    MADE_ADVICE, NOT_FOUND, WAITS_FOR_YOU, left_command, made_rule, one_line, quiet,
};
use nook_core::cause::{CauseKind, Place};
use nook_core::commits::TaskCommit;
use nook_core::config::OnFail;
use nook_core::event::{
    AgentNote, ChangedRepository, CheckOutcome, DiffSummary, MadeEntry, PullRequest, RefChange,
    Risk, Signal, Subject, Verdict,
};
use nook_core::event::{NoteIssue, WaitsFor};
use nook_core::issue::Issue;
use nook_core::issue::known::IssueRef;
use nook_core::limit;
use nook_core::note::NOTE_LEFT;
use nook_core::project::ProjectName;
use nook_core::pull_request::{
    CiRerun, ClosedInQueue, Comment, DropRule, Mergeability, NotDropped, Problem, PullRequestCheck,
    PullRequestCheckOutcome, PullRequestState, PullRequestStatus, PullRequestUnreachable,
    Readiness, ReviewVerdict, cut_off, reviews_said,
};
use nook_core::status::{
    CheckReport, LeftRunning, StepLog, TaskDetails, UnfinishedCheck, UnfinishedState,
};
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::ui_settings::Keys;

use crate::asked;
use crate::by_hand::{NEXT, note};
use crate::card::{Standing, closed_in_queue, has_other_commits, reason, waits_on_pull_request};
use crate::dialog::silence;
use crate::doc::{Breaks, Doc, Kind, LineKind, Pager};
use crate::keys::fill;
use crate::machine::Machine;
use crate::motion::Mark;
use crate::number::Numbered;
use crate::patch::counts_of;
use crate::reader::{Piece, Reading, Results, Source, Wanted};
use crate::rerun_ci;
use crate::retry_stop::{HELD, WHAT_TO_DO, is_held};
use crate::text::{fit, fit_end, fold, width};
use crate::theme::Hue;
use crate::then::Then;

mod by_hand;
mod closing;
mod conflicts;
pub(crate) mod disk;
mod history;
mod look_at;
pub(crate) mod operations;
mod relations;

pub(crate) use look_at::{LOOK_AT, Reason};
pub(crate) use relations::LeadsTo;

/// What a thing means, which decides its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Waits,
    Bad,
    Good,
    Busy,
    Quiet,
}

impl Tone {
    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Waits => Hue::Yellow,
            Self::Bad => Hue::Red,
            Self::Good => Hue::Green,
            Self::Busy => Hue::Blue,
            Self::Quiet => Hue::Dim,
        }
    }
}

/// The reasons that the user has seen, each with the task, the run, and the
/// commit that it was found in.
pub(crate) type Looked = BTreeSet<LookedAt>;

type LookedAt = (TaskId, u32, Option<String>, Reason);

/// What the details say that is not in the results.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// Whether they say the account of each run, because there is more than one.
    pub(crate) names_accounts: bool,
    /// Where the task is, for its paths and commands.
    pub(crate) machine: Machine,
}

/// The section with the logs of the steps that are no gates.
const LOGS: &str = "logs";

/// What tells an item from the others, also after the results have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ItemId {
    Asked,
    WholeText,
    /// How the issue on GitHub differs from what the task got.
    IssueNow,
    /// Why the issue on GitHub does not have the state of the task.
    IssueNotWritten,
    Signal(Signal),
    /// Another cause of which the task needs the user, by its place among those of its kind.
    Cause(CauseKind, usize),
    /// All that was recorded about such a cause.
    Whole(CauseKind, usize),
    /// What the user does without a key, by its place among that.
    Yourself(usize),
    /// Where more can be seen about a cause.
    Place(Place),
    Reason,
    RiskRule(usize),
    PullRequest,
    Decision,
    Commit(String),
    /// A commit that no gate has seen, or one that the branch does not have anymore.
    NewCommit(String),
    /// What the worktree has besides its commits, by its place among that.
    WorktreeNow(usize),
    File(String),
    /// A step of a run, or a gate that has not started, which keeps its place when it
    /// does. A gate that kept its result has the step of an earlier run.
    Step(u32, String),
    /// What a step left running.
    Left(String),
    /// A branch that only moved forward to what the remote has.
    Pulled(RefChange),
    /// What the setup made and Git does not ignore.
    Made,
    /// The note of a run that is no signal, or not anymore.
    Note(u32),
    /// The last message of the agent of a run.
    Message(u32),
    /// An operation that Nook refused in a run, by its place among them.
    Refused(u32, usize),
    /// That Nook refused more in a run than are items.
    RefusedEarlier(u32),
    /// Every operation of the agent of a run.
    Operations(u32),
    /// What became of the gates before the agent of a run ended.
    GatesDuring(u32),
    /// Another task that this one depends on, or that needs it.
    Related(TaskId),
    /// An issue without a task that blocks that of the task.
    Blocker(IssueRef),
    /// What keeps the rules about a closed pull request from deciding now.
    RulePutOff,
    /// What a rule did about a closed pull request, by its place among them.
    Rule(usize),
    /// Where the branch of the task started.
    Start,
    /// What the task conflicts with.
    Conflicts,
    /// What the worktree takes on the disk.
    Disk,
    /// What Nook has moved out of the worktree and does not delete.
    KeptOutput,
    /// Every stop and start.
    History,
}

/// What is shown of a chosen item.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Show {
    Text(String),
    /// Lines that each have a kind, as the pull request has.
    Styled(Vec<(LineKind, String)>),
    Read(Source),
}

/// One thing to look at.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Item {
    id: ItemId,
    pub(crate) mark: Option<(Mark, Tone)>,
    pub(crate) text: String,
    /// What is said after the text, as far as there is room.
    pub(crate) beside: String,
    /// Why the task needs or needed the user, if it is about that.
    pub(crate) reason: Option<Reason>,
    /// Whether its text is dim, because it is a gate that has not run and does not wait.
    pub(crate) is_dim: bool,
    /// What is at the right end of the line.
    pub(crate) right: String,
    /// When it began, if it is a gate that runs. Then it shows there how long that is
    /// ago.
    pub(crate) runs_since: Option<SystemTime>,
    /// When it was found out, if it can be old. Then it shows there how long that is ago.
    pub(crate) found_at: Option<SystemTime>,
    /// What it is about, on a line of its own, such as a path.
    pub(crate) about: Option<String>,
    /// What is said above the text.
    pub(crate) note: Option<String>,
    /// The heading of the text.
    pub(crate) title: String,
    /// Why what the text says about GitHub is old, if it is.
    pub(crate) unreachable: Option<PullRequestUnreachable>,
    /// The pull request or the issue whose number it shows.
    pub(crate) number: Option<Numbered>,
    /// The page on GitHub that it opens, because it cannot be shown.
    page: Option<String>,
    show: Show,
    /// Whether the text is a log that still grows.
    grows: bool,
}

/// The text that `show` is, or `None` if it has to be read. What is read is a log or a
/// patch, where each column counts. Everything else was written in sentences, also the
/// code blocks and tables in what an agent said, so it is broken between words.
fn doc_of(show: &Show) -> Option<Doc> {
    match show {
        Show::Read(_) => None,
        Show::Text(text) => {
            let mut doc = Doc::new(Kind::Plain);
            doc.push(text.as_bytes());
            Some(doc.broken(Breaks::BetweenWords))
        }
        Show::Styled(lines) => Some(Doc::written(lines)),
    }
}

/// Whether the user has looked at `signal` of the task.
pub(crate) fn was_looked_at(details: &TaskDetails, signal: &Signal, looked: &Looked) -> bool {
    looked.contains(&looked_key(details, &Reason::Signal(signal.clone())))
}

fn looked_key(details: &TaskDetails, reason: &Reason) -> LookedAt {
    let commit = details.commit.clone();
    (details.task.id, details.runs, commit, reason.clone())
}

/// What a signal is about, in the fewest words.
fn about_of(signal: &Signal) -> Option<String> {
    let subject = signal.subject.as_ref()?;
    Some(match subject {
        // The detail names the run.
        Subject::Agent { .. } => return None,
        Subject::Check { name } => name.clone(),
        Subject::File { .. } | Subject::Ref { .. } | Subject::Repository(_) => subject.to_string(),
        Subject::MovedTests { .. } | Subject::Refs { .. } => signal.detail.clone(),
        Subject::Note { .. } => {
            let line = signal.detail.strip_prefix(NOTE_LEFT);
            line.unwrap_or(&signal.detail).to_owned()
        }
    })
}

/// Whether [`about_of`] says it in a sentence, and not with a path or a name.
fn is_about_a_sentence(signal: &Signal) -> bool {
    matches!(
        signal.subject,
        Some(Subject::Note { .. } | Subject::MovedTests { .. } | Subject::Refs { .. })
    )
}

/// What [`about_of`] says in at most `room` columns. The end of a path matters most, and
/// the beginning of a sentence.
pub(crate) fn fit_about(signal: &Signal, room: usize) -> Option<String> {
    let about = about_of(signal)?;
    Some(match &signal.subject {
        _ if is_about_a_sentence(signal) => fit(&about, room),
        Some(Subject::Repository(repo)) => fit_repository(repo, room),
        _ => fit_end(&about, room),
    })
}

/// What changed in another repository, in at most `room` columns: the project, then as many names
/// as there is room for, and how many others there are. Only if there is none for the first name,
/// that is cut.
fn fit_repository(repo: &ChangedRepository, room: usize) -> String {
    // Beside a long name of the project, there is still room for what changed.
    let repo = ChangedRepository {
        label: fit(&repo.label, room / 2),
        ..repo.clone()
    };
    let fits = |text: &String| width(text) <= room;
    let named = (1..=repo.changed.len()).rev();
    if let Some(text) = named
        .map(|count| repo.naming(&repo.changed[..count]))
        .find(fits)
    {
        return text;
    }
    let Some(first) = repo.changed.first() else {
        return fit(&repo.naming(&[]), room);
    };
    let around = width(&repo.naming(&[String::new()]));
    let first = fit_end(first, room.saturating_sub(around));
    fit(&repo.naming(&[first]), room)
}

/// The name of the kind of a signal.
pub(crate) fn kind_of(signal: &Signal) -> String {
    signal.kind.as_str().replace('_', " ")
}

impl Item {
    fn new(id: ItemId, text: impl Into<String>, show: Show) -> Self {
        let text = text.into();
        Self {
            id,
            mark: None,
            beside: String::new(),
            reason: None,
            page: None,
            is_dim: false,
            right: String::new(),
            runs_since: None,
            found_at: None,
            about: None,
            note: None,
            unreachable: None,
            number: None,
            title: text.clone(),
            text,
            show,
            grows: false,
        }
    }

    pub(crate) fn signal(&self) -> Option<&Signal> {
        match &self.id {
            ItemId::Signal(signal) => Some(signal),
            _ => None,
        }
    }

    /// The line of the file that it is about, from 1.
    fn line(&self) -> Option<u32> {
        match &self.signal()?.subject {
            Some(Subject::File { line, .. }) => *line,
            _ => None,
        }
    }

    /// Whether it shows a log, which has two streams.
    pub(crate) fn is_log(&self) -> bool {
        matches!(self.show, Show::Read(Source::Log { .. }))
    }

    /// Whether its text is a path, whose end matters most.
    pub(crate) fn is_path(&self) -> bool {
        matches!(self.id, ItemId::File(_))
    }

    /// Whether it shows the operations of an agent.
    pub(crate) fn has_operations(&self) -> bool {
        matches!(self.show, Show::Read(Source::Operations { .. }))
    }

    /// Whether what it is about is a sentence, whose beginning matters most: why Nook refused an
    /// operation, or why the task needs the user.
    pub(crate) fn is_about_a_sentence(&self) -> bool {
        let is_text = matches!(self.show, Show::Text(_));
        matches!(self.id, ItemId::Refused(..)) || is_text && matches!(self.id, ItemId::Cause(..))
    }

    pub(crate) fn grows(&self) -> bool {
        self.grows
    }
}

/// Items with a heading.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Section {
    pub(crate) title: String,
    pub(crate) tone: Tone,
    pub(crate) items: Vec<Item>,
}

/// Which part of the details the keys move in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    List,
    Text,
}

/// How far the text of the chosen item is.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum TextState {
    Reading,
    Failed(String),
    /// The text, or the standard output and the standard error.
    Ready(Box<[Pager; 2]>),
}

/// The text of the chosen item.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
struct Text {
    /// The number that the reader answers with.
    id: u64,
    /// The item that it is the text of.
    item: ItemId,
    show: Show,
    state: TextState,
    /// What the text is made from, if it is that of the history.
    history: Option<history::History>,
    /// Whether the user asked for the standard error, or for the standard
    /// output. Without it, the standard output is shown unless it is empty.
    stderr: Option<bool>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Details {
    pub(crate) task: TaskId,
    pub(crate) reading: Reading,
    pub(crate) sections: Vec<Section>,
    /// What the user chose. Until then, the first thing to look at is chosen,
    /// which can be another one when the task goes on.
    chosen: Option<ItemId>,
    pub(crate) pane: Pane,
    text: Option<Text>,
    /// The first row of the list that is shown.
    pub(crate) scroll: usize,
    /// What was looked for in the text, in the form that [`fold`] gives.
    pub(crate) search: Option<String>,
    /// The details from which these were opened, to go back to.
    before: Option<Box<Details>>,
    told: Told,
}

impl Details {
    pub(crate) fn new(reading: Reading) -> Self {
        let told = Told::default();
        Self {
            task: reading.task,
            sections: reading
                .results
                .as_ref()
                .map_or_else(Vec::new, |it| sections(it, &told)),
            told,
            reading,
            chosen: None,
            pane: Pane::List,
            text: None,
            scroll: 0,
            search: None,
            before: None,
        }
    }

    /// What is said above the text of the chosen item: what it says itself, and that GitHub
    /// does not answer, or that the history is old.
    pub(crate) fn note(&self, now: SystemTime) -> String {
        let mut said = Vec::new();
        if let Some(item) = self.current() {
            let silent = item.unreachable.as_ref();
            said.extend(item.note.clone());
            said.extend(silent.map(|unreachable| silence(unreachable, now)));
        }
        if said.is_empty() {
            said.extend(self.is_old_history());
        }
        said.join(" · ")
    }

    /// The issue that the task is from, once the results were read.
    pub(crate) fn issue(&self) -> Option<Numbered> {
        let issue = self.reading.results.as_ref()?.details.issue.as_ref()?;
        Some(Numbered::Asked(self.task, issue.number))
    }

    pub(crate) fn wanted(&self, project: ProjectName) -> Wanted {
        let source = self.text.as_ref().and_then(|text| match &text.show {
            Show::Read(source) => Some(source.clone()),
            Show::Text(_) | Show::Styled(_) => None,
        });
        Wanted {
            project,
            task: self.task,
            revision: self.reading.revision,
            reading: self.text.as_ref().map_or(0, |text| text.id),
            grows: source.is_some() && self.current().is_some_and(Item::grows),
            source,
            counts: { self.reading.results.as_ref() }
                .and_then(|results| operations::growing(&results.details)),
        }
    }

    /// Takes in how many operations the agent of `run` has done now, and whether there were
    /// more.
    pub(crate) fn take_count(&mut self, run: u32, count: (usize, bool)) {
        if let Some(results) = &mut self.reading.results {
            operations::count(&mut results.details, run, count);
            self.sections = sections(results, &self.told);
        }
    }

    /// Takes in what is known besides the results.
    pub(crate) fn tell(&mut self, told: Told) {
        if self.told != told {
            self.told = told;
            if let Some(results) = &self.reading.results {
                self.sections = sections(results, &self.told);
            }
        }
    }

    /// Takes in what was read. If the chosen reason is gone, the next one after it is chosen, or
    /// else the pull request that it was about, in whose text the user stays where they were.
    pub(crate) fn take_results(&mut self, revision: u64, results: Result<Box<Results>, String>) {
        if let Ok(results) = &results {
            let after = self.reasons_after();
            let before = self
                .current()
                .map(|item| (item.id.clone(), item.number.clone()));
            self.sections = sections(results, &self.told);
            let is_here = |id: &ItemId| self.items().any(|item| item.id == *id);
            if let Some((gone, number)) = before.filter(|(id, _)| !is_here(id)) {
                let next = after.into_iter().find(is_here);
                let is_same = |item: &&Item| number.is_some() && item.number == number;
                let same = self.items().find(is_same).map(|item| item.id.clone());
                if let (Some(same), Some(text)) = (&same, &mut self.text)
                    && text.item == gone
                {
                    text.item = same.clone();
                }
                // Without a choice of the user, the first thing to look at stays chosen.
                if self.chosen.is_some() {
                    self.chosen = next.or(same).or(self.chosen.take());
                }
            }
        }
        self.reading.take(revision, results);
    }

    pub(crate) fn take_text(&mut self, reading: u64, pieces: Result<[Piece; 2], String>) {
        let about = self.current().and_then(Item::line);
        let grows = self.current().is_some_and(Item::grows);
        let Some(text) = self.text.as_mut().filter(|text| text.id == reading) else {
            return;
        };
        let pieces = match pieces {
            Ok(pieces) => pieces,
            Err(error) => {
                text.state = TextState::Failed(error);
                return;
            }
        };
        let (kind, breaks, at_the_end) = match text.show {
            Show::Read(Source::Log { .. }) => (Kind::Log, Breaks::Anywhere, true),
            Show::Read(Source::Operations { .. }) => (Kind::Operations, Breaks::Never, grows),
            _ => (Kind::Patch, Breaks::Anywhere, false),
        };
        let empty = || Pager::new(Doc::new(kind).broken(breaks), at_the_end);
        if !matches!(text.state, TextState::Ready(_)) {
            text.state = TextState::Ready(Box::new([empty(), empty()]));
        }
        if let TextState::Ready(pagers) = &mut text.state {
            for (pager, piece) in pagers.iter_mut().zip(pieces) {
                if piece.restarts {
                    *pager = empty();
                }
                pager.doc.push(&piece.bytes);
            }
            if let Some(line) = about {
                pagers[0].lead_to(line);
            }
        }
    }

    /// Makes the text that of the chosen item. `number` was not used
    /// before.
    pub(crate) fn settle(&mut self, number: u64, keys: &Keys) {
        let Some(item) = self.current() else {
            self.text = None;
            return;
        };
        let (id, mut show) = (item.id.clone(), item.show.clone());
        if let (Some(_), Show::Text(text)) = (&item.page, &mut show) {
            // With the keys in the text, it goes to the next reason.
            let opens = fill(keys, "\n\n<open> in the list opens it in the browser.");
            text.push_str(&opens);
        }
        if let Some(text) = &mut self.text
            && text.item == id
        {
            if text.show == show {
                return;
            }
            // What is said about the same thing changed, so the user stays where
            // they were in it.
            if let (TextState::Ready(pagers), false) =
                (&mut text.state, matches!(show, Show::Read(_)))
                && let Some(doc) = doc_of(&show)
            {
                pagers[0].replace(doc);
                text.show = show;
                return;
            }
        }
        let state = match doc_of(&show) {
            None => TextState::Reading,
            Some(doc) => {
                let none = Pager::new(Doc::new(Kind::Plain), false);
                TextState::Ready(Box::new([Pager::new(doc, false), none]))
            }
        };
        self.text = Some(Text {
            id: number,
            item: id,
            show,
            state,
            history: None,
            stderr: None,
        });
    }

    fn items(&self) -> impl Iterator<Item = &Item> {
        self.sections.iter().flat_map(|section| &section.items)
    }

    /// The place of the chosen item among all of them.
    pub(crate) fn at(&self) -> Option<usize> {
        self.chosen
            .as_ref()
            .and_then(|id| self.items().position(|item| item.id == *id))
            .or_else(|| self.first())
    }

    pub(crate) fn current(&self) -> Option<&Item> {
        self.items().nth(self.at()?)
    }

    /// The run whose note is chosen, if one is.
    pub(crate) fn chosen_note(&self) -> Option<u32> {
        match &self.current()?.id {
            ItemId::Note(run) => Some(*run),
            ItemId::Signal(signal) => match signal.subject {
                Some(Subject::Note { run }) => Some(run),
                _ => None,
            },
            _ => None,
        }
    }

    /// What to look at first.
    fn first(&self) -> Option<usize> {
        let details = &self.reading.results.as_ref()?.details;
        let failed_the_task = |step: &str| {
            let mut checks = details.checks.iter();
            checks.any(|check| {
                check.step == step
                    && check.run == details.checked_run()
                    && check.result.outcome != CheckOutcome::Passed
                    && check.result.on_fail == OnFail::Fail
            })
        };
        let fixed = fixed(self.reading.results.as_ref()?);
        let is_of_fix = |hash: &str| fixed.iter().any(|commit| commit.hash == hash);
        let is_first = |item: &Item| match (details.task.state, &item.id) {
            (TaskState::Passed, ItemId::Commit(hash)) => is_of_fix(hash),
            (TaskState::Passed, ItemId::PullRequest) | (TaskState::Error, ItemId::Reason) => true,
            (TaskState::Failed, ItemId::Step(_, step)) => failed_the_task(step),
            // What the agent prints says more than what it did.
            (_, ItemId::Operations(_)) => false,
            (
                TaskState::Waiting
                | TaskState::Queued
                | TaskState::Preparing
                | TaskState::Running
                | TaskState::Verifying,
                _,
            ) => item.grows,
            _ => false,
        };
        let found = self.first_reason();
        let found = found.or_else(|| self.items().position(is_first));
        found.or_else(|| (!self.sections.is_empty()).then_some(0))
    }

    /// Chooses the item at `at`, or the last one.
    pub(crate) fn choose(&mut self, at: usize) {
        let last = self.items().count().saturating_sub(1);
        let chosen = self.items().nth(at.min(last)).map(|item| item.id.clone());
        self.chosen = chosen;
    }

    /// Chooses what was asked, also before it was read.
    pub(crate) fn choose_asked(&mut self) {
        self.chosen = Some(ItemId::Asked);
    }

    pub(crate) fn shows_asked(&self) -> bool {
        self.current().is_some_and(|item| item.id == ItemId::Asked)
    }

    /// Whether something else than what was asked is chosen.
    pub(crate) fn shows_another(&self) -> bool {
        self.current().is_some_and(|item| item.id != ItemId::Asked)
    }

    /// Moves the choice by `steps` items. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        if let Some(at) = self.at() {
            self.choose(at.saturating_add_signed(steps));
        }
    }

    /// Moves in the part that has the keys: by items, or by rows of the text.
    pub(crate) fn move_by(&mut self, steps: isize) {
        match self.pane {
            Pane::List => self.step(steps),
            Pane::Text => {
                if let Some(pager) = self.pager() {
                    pager.scroll(steps);
                }
            }
        }
    }

    /// Moves to the last item or row, or else to the first.
    pub(crate) fn move_to_end(&mut self, last: bool) {
        match self.pane {
            Pane::List => self.choose(if last { usize::MAX } else { 0 }),
            Pane::Text => {
                if let Some(pager) = self.pager() {
                    if last {
                        pager.go_to_end();
                    } else {
                        pager.go_to_start();
                    }
                }
            }
        }
    }

    pub(crate) fn text(&self) -> Option<&TextState> {
        self.text.as_ref().map(|text| &text.state)
    }

    /// Whether the standard error is shown.
    pub(crate) fn shows_stderr(&self) -> bool {
        let Some(text) = &self.text else {
            return false;
        };
        text.stderr.unwrap_or_else(|| match &text.state {
            TextState::Ready(pagers) => pagers[0].doc.is_empty() && !pagers[1].doc.is_empty(),
            TextState::Reading | TextState::Failed(_) => false,
        })
    }

    /// Whether the one of the standard output and the standard error that is not
    /// shown has something in it.
    pub(crate) fn has_other_stream(&self) -> bool {
        let other = usize::from(!self.shows_stderr());
        self.current().is_some_and(Item::is_log)
            && matches!(self.text(), Some(TextState::Ready(pagers)) if !pagers[other].doc.is_empty())
    }

    /// Shows the other one of the standard output and the standard error.
    pub(crate) fn switch_stream(&mut self) {
        let stderr = self.shows_stderr();
        if self.current().is_some_and(Item::is_log)
            && let Some(text) = &mut self.text
        {
            text.stderr = Some(!stderr);
        }
    }

    /// The text in view, once it was read.
    pub(crate) fn pager(&mut self) -> Option<&mut Pager> {
        let at = usize::from(self.shows_stderr());
        match &mut self.text.as_mut()?.state {
            TextState::Ready(pagers) => Some(&mut pagers[at]),
            TextState::Reading | TextState::Failed(_) => None,
        }
    }

    /// Looks for `text` in the text from the beginning of what is in view on.
    /// Returns whether it is there.
    pub(crate) fn find(&mut self, text: &str) -> bool {
        self.search = Some(fold(text));
        if let Some(pager) = self.pager() {
            pager.forget_found();
        }
        self.find_again(true)
    }

    /// Goes to the next or the previous line that has what was looked for.
    pub(crate) fn find_again(&mut self, forward: bool) -> bool {
        let Some(needle) = self.search.clone() else {
            return true;
        };
        self.pager()
            .is_some_and(|pager| pager.find(&needle, forward))
    }

    /// What is remembered of `item` once the user has seen it, if it is a reason.
    fn seen_as(&self, item: &Item) -> Option<LookedAt> {
        let results = self.reading.results.as_ref()?;
        Some(looked_key(&results.details, item.reason.as_ref()?))
    }

    /// Notes that the chosen reason was seen, if what it is about is shown.
    pub(crate) fn note_looked(&self, looked: &mut Looked) {
        if matches!(self.text(), Some(TextState::Ready(_))) {
            looked.extend(self.current().and_then(|item| self.seen_as(item)));
        }
    }

    pub(crate) fn was_looked_at(&self, item: &Item, looked: &Looked) -> bool {
        self.seen_as(item).is_some_and(|key| looked.contains(&key))
    }

    /// How many reasons there are, and how many the user has not seen.
    pub(crate) fn signals(&self, looked: &Looked) -> (usize, usize) {
        let seen = self.seen(looked);
        (seen.len(), seen.iter().filter(|seen| !**seen).count())
    }

    /// How many reasons an approval is about. Another cause stays after it.
    pub(crate) fn to_approve(&self) -> usize {
        let results = self.reading.results.as_ref();
        results.map_or(0, |results| results.details.signals.len())
    }

    /// What the user decided, if it is known and still counts.
    fn verdict(&self) -> Option<&Verdict> {
        let results = self.reading.results.as_ref()?;
        let decision = results.details.decision.as_ref()?;
        Some(&decision.verdict)
    }

    /// `approved by you`, with the reason if one was given.
    fn approval(&self) -> String {
        match self.verdict() {
            Some(Verdict::Approved {
                reason: Some(reason),
            }) => format!("approved by you: {reason}"),
            _ => "approved by you".to_owned(),
        }
    }
}

/// Where a task stands, on one line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) mark: Mark,
    pub(crate) name: &'static str,
    pub(crate) more: String,
    /// What comes next. It can have text from GitHub in it.
    pub(crate) next: String,
}

impl Status {
    pub(crate) fn of(
        overview: &Task,
        details: &Details,
        looked: &Looked,
        now: Now<'_>,
        keys: &Keys,
    ) -> Self {
        let approved = || {
            overview.previous_state == Some(TaskState::NeedsReview)
                // A conversation that changed nothing leaves the approval as it was.
                || matches!(details.verdict(), Some(Verdict::Approved { .. }))
        };
        let more = match overview.state {
            TaskState::Running if overview.interactive || overview.waits_for_user() => {
                quiet(overview.activity, now.at).unwrap_or_default()
            }
            TaskState::NeedsReview => {
                let (total, left) = details.signals(looked);
                let plural = if total == 1 { "" } else { "s" };
                match (total, left) {
                    // The results were not read yet.
                    (0, _) => String::new(),
                    (_, 0) => format!("{total} reason{plural}, all looked at"),
                    _ => format!("{total} reason{plural}, {left} not looked at"),
                }
            }
            TaskState::Passed
                if overview.pull_request.is_none()
                    && overview.push_failed.is_none()
                    && approved() =>
            {
                details.approval()
            }
            _ => reason(overview, now),
        };
        // It can have changed after the results were read, and is said here for every state.
        let about = { overview.about_earlier() }.filter(|about| !more.contains(about));
        let found = note(overview);
        let new = found.clone().filter(|new| !more.contains(new));
        let more = Some(more).filter(|more| !more.is_empty());
        let results = details.reading.results.iter();
        let by_itself = results.flat_map(|results| results.details.began_again.clone());
        let said = { new.into_iter().chain(more).chain(about) }.chain(held_as_well(overview));
        let said: Vec<String> = said.chain(retries(overview)).chain(by_itself).collect();
        let (name, next) = name_and_next(overview);
        let is_put_off = found.filter(|_| overview.next_start().is_none());
        let next = match Then::of(details, overview, looked, false, keys) {
            Some(then) => then.next(),
            None => fill(keys, is_put_off.map_or(next, |_| NEXT)),
        };
        Self {
            mark: Standing::of(overview).mark,
            name,
            more: said.join(" · "),
            next,
        }
    }
}

/// How many automatic retries a task had that has stopped or whose next one is held back, and why
/// no more come, once there is something to say about them.
fn retries(overview: &Task) -> Option<String> {
    let has_stopped = matches!(overview.state, TaskState::Failed | TaskState::Error);
    let report = { overview.retries.report() }.filter(|_| has_stopped || is_held(overview))?;
    let is_new = report.had == 0 && report.same_gate.is_none();
    (!is_new).then(|| format!("retries: {}", report.describe()))
}

/// That the retry of a task is held back, where its reason is about the tasks that it waits for.
fn held_as_well(overview: &Task) -> Option<String> {
    let is_so = overview.state == TaskState::Waiting && is_held(overview);
    is_so.then(|| HELD.to_owned())
}

/// How it is called where a task stands, and what comes next, in a few words. What comes next for a
/// task that needs the user is what [`Then`] says. The text is for [`fill`].
fn name_and_next(overview: &Task) -> (&'static str, &'static str) {
    let again = if is_held(overview) {
        WHAT_TO_DO
    } else if overview.next_start().is_some() {
        "next: the agent, by itself"
    } else {
        ""
    };
    let closed = closed_in_queue(overview);
    match overview.state {
        _ if closed == Some(ClosedInQueue::Refused) => ("stuck", ""),
        TaskState::Waiting if closed.is_some() => {
            ("waiting", "next: the agent, or a rule drops it")
        }
        TaskState::Queued if closed.is_some() => ("queued", "next: the agent, or a rule drops it"),
        TaskState::Waiting if overview.needs_person() => ("stuck", ""),
        TaskState::Waiting if is_held(overview) => ("waiting", WHAT_TO_DO),
        TaskState::Queued if is_held(overview) => ("queued", WHAT_TO_DO),
        TaskState::Waiting => ("waiting", "next: the agent, once they are done"),
        TaskState::Queued => ("queued", "next: the agent"),
        TaskState::Running if overview.waits_for_user() => (WAITS_FOR_YOU, ""),
        TaskState::Running if overview.interactive => ("talking with you", "next: the gates"),
        TaskState::Preparing | TaskState::Running => ("working", "next: the gates"),
        TaskState::Verifying if overview.waiting_check.is_some() => {
            ("the gates wait", "next: you, if anything is found")
        }
        TaskState::Verifying => ("the gates run", "next: you, if anything is found"),
        TaskState::NeedsReview => ("undecided", ""),
        TaskState::Passed if waits_on_pull_request(overview) => ("undecided", ""),
        TaskState::Passed => ("ready", next_of_ready(overview)),
        TaskState::Failed if overview.rejection().is_some() => ("rejected by you", again),
        TaskState::Failed => ("failed", again),
        TaskState::Error => ("stopped", again),
        TaskState::Cleaned => ("cleaned", ""),
        TaskState::Dropped => ("dropped", "resume and retry use its branch"),
        TaskState::Merged => ("merged", ""),
    }
}

/// What comes next for a task that is ready and does not need the user.
fn next_of_ready(overview: &Task) -> &'static str {
    // It was merged, and closing the task failed once.
    if overview.not_closed.is_some() {
        return "next: Nook tries again to close it";
    }
    if overview.about_earlier().is_some() {
        return "next: a pull request, after the merge";
    }
    let can_push = overview.commit_to_push().is_ok();
    match overview.pull_request {
        Some(_) if can_push => "next: a push to the pull request",
        None if can_push => "next: a pull request",
        Some(_) if overview.pull_request_to_merge().is_ok() => "<merge> merges it",
        Some(_) if has_other_commits(overview) => "<page> opens GitHub, to merge it there",
        Some(_) => "it cannot be merged yet",
        None => "",
    }
}

/// Why Nook could not push the task or open its pull request, if that happened.
fn not_pushed(details: &TaskDetails) -> Option<Section> {
    let failed = details.push_failed.as_ref()?;
    let title = if details.pull_request.is_some() {
        "not pushed"
    } else {
        "no pull request"
    };
    let item = Item {
        title: title.to_owned(),
        ..Item::new(
            ItemId::Reason,
            &failed.detail,
            Show::Text(failed.detail.clone()),
        )
    };
    Some(section(title, Tone::Waits, vec![item]))
}

/// Everything there is to look at, in the order in which a person needs it.
fn sections(results: &Results, told: &Told) -> Vec<Section> {
    let details = &results.details;
    let state = details.task.state;
    let needs_you = details.task.needs_you.as_deref();
    let look_at = needs_you.map(|needs_you| look_at::reasons(results, needs_you, told));
    let is_a_cause = |kinds: &[CauseKind]| {
        let mut causes = needs_you.iter().flat_map(|it| &it.causes);
        causes.any(|cause| kinds.contains(&cause.kind))
    };
    let has_the_push = is_a_cause(&[CauseKind::PushFailed, CauseKind::UpdateFailed]);
    let has_the_signals = needs_you.is_some_and(look_at::has_the_signals);
    let mut all = vec![section(
        if details.issue.is_some() {
            "asked  from GitHub"
        } else {
            "asked"
        },
        Tone::Busy,
        asked_items(details, told.names_accounts),
    )];
    all.extend(details.about_issue().as_deref().map(issue_now));
    all.extend({ details.issue_write_failed.as_deref() }.map(issue_not_written));
    // Everything below is about the commit from before.
    all.extend(by_hand::sections(details));

    let shown = { look_at.iter() }.flat_map(|section| section.items.iter());
    let shown: Vec<Show> = shown.map(|item| item.show.clone()).collect();
    all.extend(look_at);
    all.extend(look_at::yourself(&details.task));
    if !details.signals.is_empty() && !has_the_signals {
        let items = details.signals.iter().map(|found| signal(details, found));
        all.push(section("why it needed you", Tone::Waits, items.collect()));
    }
    let ended = match state {
        // It goes on by itself. Otherwise, why it stopped is what there is to look at.
        TaskState::Failed | TaskState::Error if needs_you.is_none() => {
            Some(("why it stopped", Tone::Bad))
        }
        TaskState::Dropped => Some(("why it was dropped", Tone::Busy)),
        _ => None,
    };
    if let Some((title, tone)) = ended {
        let reason = &details.task.reason;
        let item = Item {
            title: title.to_owned(),
            ..Item::new(ItemId::Reason, reason, Show::Text(reason.clone()))
        };
        all.push(section(title, tone, vec![item]));
    }
    let notes = other_notes(details);
    if !notes.is_empty() {
        all.push(section("the agent left a note", Tone::Waits, notes));
    }
    all.extend(not_pushed(details).filter(|_| !has_the_push));
    all.extend(closing::rules(details));
    all.extend(disk::kept(&details.kept_output));
    let fixed = fixed(results);
    if !fixed.is_empty() {
        let run = details.agent_runs.last();
        let what: Vec<String> = run
            .into_iter()
            .flat_map(|run| &run.fix)
            .map(|fault| one_line(&fault.to_string()))
            .collect();
        let title = format!("what the fix changed  {}", what.join(", "));
        all.push(section(&title, Tone::Good, commit_items(fixed, details)));
    }
    let open = { details.pull_request.as_ref() }.map(|open| pull_request(results, open));
    let is_shown = |section: &Section| section.items.iter().any(|it| shown.contains(&it.show));
    all.extend(open.filter(|section| !is_shown(section)));
    all.extend(details.risk.as_ref().map(risk));
    let last = details.checked_run();
    all.extend(gates(results, last));
    all.extend(beside_the_task(details));
    all.extend(made_by_setup(&details.made_by_setup));
    all.extend(decision(details));
    all.extend(operations::operations(details));
    let messages = last_messages(details);
    if !messages.is_empty() {
        all.push(section("what the agent said", Tone::Busy, messages));
    }
    if let Some(diff) = &details.diff {
        all.push(commits(results, details, fixed.len()));
        all.push(changes(details, diff));
    }
    all.extend(relations::start(details));
    all.extend(disk::disk(details.disk.as_ref()));
    let by_lead = details.by_lead.as_ref();
    let is_added = by_lead.is_some_and(|by_lead| by_lead.by_itself);
    all.extend(history::section(details.stops, is_added));
    let before = details.logs.iter().filter(|log| !log.is_gate());
    let before: Vec<Item> = before.map(step).collect();
    if !before.is_empty() {
        all.push(section(LOGS, Tone::Busy, before));
    }
    let earlier = (1..details.runs).rev().filter(|&run| run != last);
    all.extend(earlier.filter_map(|run| gates(results, run)));
    all
}

/// How the issue on GitHub differs from what the task got.
fn issue_now(now: &str) -> Section {
    let title = "the issue changed";
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::IssueNow, now, Show::Text(now.to_owned()))
    };
    section(title, Tone::Waits, vec![item])
}

/// Why the issue on GitHub does not have the state of the task.
fn issue_not_written(why: &str) -> Section {
    let title = "the issue does not have this state";
    let text = format!("{why}\n\nNook tries again.");
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::IssueNotWritten, why, Show::Text(text))
    };
    section(title, Tone::Waits, vec![item])
}

fn section(title: &str, tone: Tone, items: Vec<Item>) -> Section {
    Section {
        title: title.to_owned(),
        tone,
        items,
    }
}

/// `name`, with the number of the run if there are several.
fn of_run(details: &TaskDetails, name: &str, run: u32) -> String {
    if details.agent_runs.len() > 1 {
        format!("{name}  run {run}")
    } else {
        name.to_owned()
    }
}

/// What is said above a note, and the issue that was opened from it.
fn above_note(note: &AgentNote, issue: Option<&NoteIssue>) -> String {
    let caveat = note.caveat();
    let caveat = caveat.map_or_else(String::new, |caveat| format!(" ({caveat})"));
    let issue = issue.map_or_else(String::new, |issue| {
        format!(
            " Issue #{} was opened from it: {}",
            issue.number,
            one_line(&issue.url)
        )
    });
    format!("The agent wrote this, and it can be wrong.{caveat}{issue}")
}

/// What is at the right end of the line of a note.
fn beside_note(issue: Option<&NoteIssue>, run: &str) -> String {
    let issue = issue.map_or_else(String::new, |issue| format!("issue #{}", issue.number));
    format!("{issue}  {run}").trim().to_owned()
}

/// The issue that was opened from a note, whose number is beside the note.
fn number_of_note(details: &TaskDetails, issue: Option<&NoteIssue>) -> Option<Numbered> {
    issue.map(|issue| Numbered::FromNote(details.task.id, issue.clone()))
}

/// The notes that are not among the signals, because the task did not get that far or is
/// decided, the last one first.
fn other_notes(details: &TaskDetails) -> Vec<Item> {
    let is_signal = |run: u32| {
        let mut signals = details.signals.iter();
        signals.any(|signal| signal.subject == Some(Subject::Note { run }))
    };
    let runs = details.agent_runs.iter().rev();
    runs.filter(|report| !is_signal(report.run))
        .filter_map(|report| {
            let note = report.note.as_ref()?;
            Some(Item {
                title: of_run(details, "note of the agent", report.run),
                note: Some(above_note(note, report.issue.as_ref())),
                number: number_of_note(details, report.issue.as_ref()),
                right: beside_note(report.issue.as_ref(), &of_run(details, "", report.run)),
                ..Item::new(
                    ItemId::Note(report.run),
                    note.first_line(),
                    Show::Text(note.text.clone()),
                )
            })
        })
        .collect()
}

/// The last message of the agent of each run, the last one first.
fn last_messages(details: &TaskDetails) -> Vec<Item> {
    let runs = details.agent_runs.iter().rev();
    runs.filter_map(|report| {
        let message = report.last_message.as_ref()?;
        let more = "The agent printed more before this, which is in its log.";
        Some(Item {
            note: message.is_cut.then(|| more.to_owned()),
            ..Item::new(
                ItemId::Message(report.run),
                of_run(details, "last message", report.run),
                Show::Text(message.text.clone()),
            )
        })
    })
    .collect()
}

/// The gates of one run of the task, if any is known.
fn gates(results: &Results, run: u32) -> Option<Section> {
    let details = &results.details;
    let running = results.running_gate.as_ref();
    let checks = || details.checks.iter().filter(|check| check.run == run);
    let unfinished = details.logs.iter().filter(|log| {
        log.run == run && log.is_gate() && checks().all(|check| check.step != log.step)
    });
    let not_started = { details.unfinished_checks.iter() }
        .filter(|check| check.run == run)
        .filter_map(|check| gate_not_started(details, check));
    let items: Vec<Item> = checks()
        .map(|check| gate(details, check))
        .chain(unfinished.map(|log| {
            Item {
                runs_since: running
                    .filter(|gate| gate.step == log.step)
                    .map(|gate| gate.since),
                ..step(log)
            }
        }))
        .chain(not_started)
        .collect();
    let title = if details.runs == 1 {
        "gates".to_owned()
    } else {
        format!("gates  run {run} of {}", details.runs)
    };
    (!items.is_empty()).then(|| section(&title, Tone::Busy, items))
}

/// A problem of a pull request in a few words.
fn short(problem: &Problem<'_>) -> &'static str {
    match problem {
        Problem::Closed => "closed",
        Problem::Merged => "merged",
        Problem::Conflict(_) => "conflict",
        Problem::ChangesRequested(_) => "changes requested",
        Problem::ChecksFailed(_) => "check failed",
        Problem::ChecksCutOff(..) => "check cut off",
    }
}

fn pull_request(results: &Results, open: &PullRequest) -> Section {
    let details = &results.details;
    let problems = details.pull_request_problems();
    let heading = match problems.first() {
        Some(problem) => format!("pull request  {}", short(problem)),
        None => "pull request".to_owned(),
    };
    let name = format!("#{} {}", open.number, open.title);
    let mut lines = pull_request_text(&KnownPullRequest {
        open,
        status: details.pull_request_status.as_ref(),
        problems,
        readiness: details.pull_request_readiness(),
        other_commits: details.about_other_commits(),
        reruns: &details.ci_reruns,
        drop_rules: details.drop_rules.clone(),
        takes_a_comment: details.takes_a_comment,
        // These have a section of their own here.
        put_off: None,
        left: &[],
        issue: details.issue.as_ref(),
        branch: &details.task.branch,
        commits: results.commits.as_ref().map_or(0, Vec::len),
    });
    let quiet = |text| (LineKind::Quiet, text);
    lines.push(quiet(String::new()));
    lines.push(quiet(one_line(&open.url)));
    lines.push(quiet(format!("pushed  {}", one_line(&open.commit))));
    let item = Item {
        title: format!("pull request #{}", open.number),
        unreachable: details.pull_request_unreachable.clone(),
        number: Some(Numbered::PullRequest(details.task.id, open.number)),
        ..Item::new(ItemId::PullRequest, name, Show::Styled(lines))
    };
    section(&heading, Tone::Busy, vec![item])
}

/// What is known about the pull request of a task, for its text.
pub(crate) struct KnownPullRequest<'a> {
    pub(crate) open: &'a PullRequest,
    /// What GitHub said last, if it was asked.
    pub(crate) status: Option<&'a PullRequestStatus>,
    pub(crate) problems: Vec<Problem<'a>>,
    pub(crate) readiness: Readiness<'a>,
    /// What the user has to know about commits that Nook did not push.
    pub(crate) other_commits: Option<&'static str>,
    /// Each time that the user had its checks run again, if that was read.
    pub(crate) reruns: &'a [CiRerun],
    /// The rules that Nook looks for because it was closed.
    pub(crate) drop_rules: Vec<DropRule>,
    /// Whether a comment can have the task done again.
    pub(crate) takes_a_comment: bool,
    /// What keeps them from deciding now, unless that is shown elsewhere.
    pub(crate) put_off: Option<&'a str>,
    /// What the rules left to the user, unless that is shown elsewhere.
    pub(crate) left: &'a [NotDropped],
    /// The issue that it closes.
    pub(crate) issue: Option<&'a Issue>,
    pub(crate) branch: &'a str,
    /// How many commits the task has, or 0 if that is not known.
    pub(crate) commits: usize,
}

/// What the text of a pull request says. Much of it is from GitHub, and so from anyone
/// who can write to the pull request. Every line is one line, and is escaped when it is
/// drawn.
pub(crate) fn pull_request_text(known: &KnownPullRequest<'_>) -> Vec<(LineKind, String)> {
    use LineKind::{Plain, Quiet};
    let blank = || (Plain, String::new());
    let mut lines = vec![(Plain, one_line(&known.open.title))];
    let closes = known.issue.map(|issue| {
        let text = format!("closes issue #{}", issue.number);
        (LineKind::Issue, text)
    });
    if let Some(status) = known.status {
        lines.push(state_line(known, status));
        lines.extend(closes);
        lines.push(blank());
        if !known.drop_rules.is_empty() {
            let how = closing::how_to_drop(&known.drop_rules).into_iter();
            lines.extend(how.map(|line| (Plain, line)));
            if known.takes_a_comment {
                lines.extend(closing::how_to_do_again().map(|line| (Plain, line)));
            }
            lines.push(blank());
            let left = known.left.iter().map(ToString::to_string);
            for said in known.put_off.map(str::to_owned).into_iter().chain(left) {
                lines.push((LineKind::Waits, one_line(&said)));
                lines.push(blank());
            }
        }
        lines.extend(review_lines(status, known.other_commits, known.reruns));
        for comment in &status.comments {
            lines.push(blank());
            lines.extend(comment_lines(comment));
        }
        if status.has_more {
            lines.push(blank());
            let more = "GitHub has more checks, reviews, or comments than are shown here.";
            lines.push((Quiet, more.to_owned()));
        }
    } else {
        lines.extend(closes);
        lines.push(blank());
        lines.push((Quiet, "GitHub was not asked yet".to_owned()));
    }
    lines
}

/// How the pull request stands, and where it goes.
fn state_line(known: &KnownPullRequest<'_>, status: &PullRequestStatus) -> (LineKind, String) {
    let problems = &known.problems;
    let what = match (problems.first(), status.state, &known.readiness) {
        (Some(problem), _, _) => short(problem).to_owned(),
        (None, PullRequestState::Merged, _) => "merged".to_owned(),
        (None, PullRequestState::Closed, _) => "closed".to_owned(),
        (None, PullRequestState::Open, Readiness::Open(how)) => how.to_string(),
        (None, PullRequestState::Open, _) => "open".to_owned(),
    };
    let mut text = format!("{what}, {} into {}", known.branch, status.base);
    if known.commits > 0 {
        let plural = if known.commits == 1 { "" } else { "s" };
        text = format!("{text}, {} commit{plural}", known.commits);
    }
    let kind = if problems.is_empty() {
        LineKind::Plain
    } else {
        LineKind::Waits
    };
    (kind, one_line(&text))
}

/// What is said about `other_commits`, then the checks, the review, and the conflict of a
/// pull request.
fn review_lines(
    status: &PullRequestStatus,
    other_commits: Option<&str>,
    reruns: &[CiRerun],
) -> Vec<(LineKind, String)> {
    use LineKind::{Failure, Plain, Quiet, Waits};
    // The names are in a column of their own.
    let row = |name: &str, text: &str| format!("{name:<18}{text}");
    let shown = status.shown_checks();
    let checks = shown.iter().map(|&(name, check)| check_text(name, check));
    let checks: Vec<String> = checks.collect();
    let checks = if checks.is_empty() {
        "none".to_owned()
    } else {
        checks.join("  ")
    };
    let has_failed = status
        .checks
        .iter()
        .any(|check| check.outcome.counts_as_failed());
    let was_cut_off = |check: &PullRequestCheck| check.times_cut_off() > 0;
    let other = other_commits.map(|said| (Plain, row("other commits", said)));
    let mut lines: Vec<_> = other.into_iter().collect();
    lines.push((
        if has_failed {
            Failure
        } else if status.checks.iter().any(was_cut_off) {
            Waits
        } else {
            Plain
        },
        row("checks on GitHub", &checks),
    ));
    for (name, check) in shown
        .into_iter()
        .filter(|(_, check)| check.outcome.counts_as_failed() || was_cut_off(check))
    {
        if let Some(log) = &check.log {
            let name = one_line(name);
            lines.push((Quiet, format!("  log of {name}  {}", log.display())));
        }
    }
    let about = rerun_ci::about(status, reruns).into_iter();
    lines.extend(about.map(|line| (Plain, line)));
    let (review, is_waiting) = review_text(status);
    lines.push((
        if is_waiting { Waits } else { Plain },
        row("review", &review),
    ));
    if let Mergeability::Conflict(conflict) = &status.mergeability {
        let base = one_line(&status.base.to_string());
        match conflict.files.as_deref() {
            Some(files) if !files.is_empty() => {
                lines.push((Waits, format!("conflicts with {base} in")));
                let file = |file: &String| (Plain, format!("  {}", one_line(file)));
                lines.extend(files.iter().map(file));
            }
            _ => {
                let text = format!("conflicts with {base}, but Nook could not find the files");
                lines.push((Waits, text));
            }
        }
    }
    lines
}

/// A check with its mark.
fn check_text(name: &str, check: &PullRequestCheck) -> String {
    let name = one_line(name);
    match check.outcome {
        PullRequestCheckOutcome::Passed => format!("✓ {name}"),
        PullRequestCheckOutcome::Failed => format!("✗ {name}"),
        PullRequestCheckOutcome::Running => format!("▸ {name}"),
        PullRequestCheckOutcome::RunningAgain => format!("▸ {name} runs again"),
        PullRequestCheckOutcome::CutOff => {
            format!("○ {name} {}", cut_off(check.times_cut_off()))
        }
        PullRequestCheckOutcome::AskedAgain => format!("▸ {name} is to run again"),
    }
}

/// What the reviews say, and whether a request for changes waits for an answer.
fn review_text(status: &PullRequestStatus) -> (String, bool) {
    let is_waiting = status
        .reviews
        .iter()
        .any(|review| review.verdict == ReviewVerdict::ChangesRequested && !review.is_answered);
    (one_line(&reviews_said(&status.reviews)), is_waiting)
}

/// A comment: who wrote it, where, and its text indented.
fn comment_lines(comment: &Comment) -> Vec<(LineKind, String)> {
    let mut who = one_line(&comment.author);
    if let Some(path) = &comment.path {
        who = format!("{who}  {}", one_line(path));
        if let Some(line) = comment.line {
            who = format!("{who}:{line}");
        }
    }
    let mut lines = vec![(LineKind::Author, who)];
    for line in comment.body.lines() {
        let indented = if line.is_empty() {
            String::new()
        } else {
            format!("  {line}")
        };
        lines.push((LineKind::Plain, indented));
    }
    lines
}

fn risk(risk: &Risk) -> Section {
    let rules = risk.rules.iter().enumerate().map(|(at, rule)| {
        let level = rule.level.to_string();
        let files = rule.files.join("\n");
        let text = format!(
            "{level} risk: {}\n\nThese files changed:\n\n{files}\n",
            rule.reason
        );
        Item {
            title: format!("{level} risk"),
            right: level,
            ..Item::new(ItemId::RiskRule(at), &rule.reason, Show::Text(text))
        }
    });
    let title = if risk.rules.is_empty() {
        format!("risk  {}, no rule matches", risk.level)
    } else {
        format!("risk  {}", risk.level)
    };
    section(&title, Tone::Busy, rules.collect())
}

/// The commits of the last run, if the agent was to fix something in it and the gates
/// ran: those after the commit that was checked before.
fn fixed(results: &Results) -> &[TaskCommit] {
    let details = &results.details;
    let is_fix = { details.agent_runs.last() }
        .is_some_and(|run| !run.fix.is_empty() && run.run == details.checked_run());
    let run = details.checked_run();
    let mut earlier = details.checks.iter().rev().filter(|check| check.run < run);
    let (true, Some(before), Ok(commits)) = (is_fix, earlier.next(), &results.commits) else {
        return &[];
    };
    let at = commits
        .iter()
        .position(|commit| commit.hash == before.result.commit);
    at.map_or(&[], |at| &commits[at + 1..])
}

/// The commits without the last `fixed` ones, which have a section of their own.
fn commits(results: &Results, details: &TaskDetails, fixed: usize) -> Section {
    let commits = match &results.commits {
        Ok(commits) => &commits[..commits.len() - fixed],
        Err(error) => return section(&format!("commits  {error}"), Tone::Bad, Vec::new()),
    };
    let title = match commits.len() {
        0 => "commits  none".to_owned(),
        count => format!("commits  {count}"),
    };
    section(&title, Tone::Busy, commit_items(commits, details))
}

fn commit_items(commits: &[TaskCommit], details: &TaskDetails) -> Vec<Item> {
    let base = details.diff.as_ref().map_or("", |diff| &diff.base_commit);
    let items = commits.iter().map(|commit| {
        let short = commit.hash.get(..7).unwrap_or(&commit.hash);
        let subject = commit.message.lines().next().unwrap_or_default();
        let source = Source::Commit {
            base: base.to_owned(),
            commit: commit.clone(),
        };
        Item {
            right: by_hand::made_by(details, &commit.hash).to_owned(),
            title: format!("commit {short}"),
            ..Item::new(
                ItemId::Commit(commit.hash.clone()),
                format!("{short} {subject}"),
                Show::Read(source),
            )
        }
    });
    items.collect()
}

fn changes(details: &TaskDetails, diff: &DiffSummary) -> Section {
    let files = diff.files.iter().map(|file| Item {
        right: counts_of(file.added, file.deleted),
        ..Item::new(
            ItemId::File(file.path.clone()),
            &file.path,
            patch_of(details, &file.path),
        )
    });
    let title = match diff.files.len() {
        0 => "changes  none".to_owned(),
        1 => "changes  1 file".to_owned(),
        count => format!("changes  {count} files"),
    };
    section(&title, Tone::Busy, files.collect())
}

/// What was asked, and the whole text of the last run if Nook added something to it.
fn asked_items(details: &TaskDetails, names_accounts: bool) -> Vec<Item> {
    let (name, title) = match &details.issue {
        Some(issue) => (
            format!("#{} {}", issue.number, issue.title),
            format!("issue #{}", issue.number),
        ),
        None => (asked::name(details), "what was asked".to_owned()),
    };
    let issue = details.issue.as_ref();
    let mut items = vec![Item {
        title,
        number: issue.map(|issue| Numbered::Asked(details.task.id, issue.number)),
        right: details.agent.clone().unwrap_or_default(),
        ..Item::new(
            ItemId::Asked,
            name,
            Show::Styled(asked::lines(details, names_accounts)),
        )
    }];
    items.extend(asked::whole(details).map(|whole| {
        let show = Show::Text(whole.to_owned());
        Item::new(ItemId::WholeText, "the whole text for the agent", show)
    }));
    items
}

/// The item of a signal. It shows what the signal is about: the file in the
/// diff, the log of the check, or the whole note.
fn signal(details: &TaskDetails, signal: &Signal) -> Item {
    let left = |run: u32| {
        let mut runs = details.agent_runs.iter();
        let report = runs.find(|report| report.run == run)?;
        Some((report.note.as_ref()?, report.issue.as_ref()))
    };
    if let Some(Subject::Note { run }) = signal.subject
        && let Some((note, issue)) = left(run)
    {
        return Item {
            title: of_run(details, "note of the agent", run),
            about: about_of(signal),
            note: Some(above_note(note, issue)),
            number: number_of_note(details, issue),
            right: beside_note(issue, ""),
            reason: Some(Reason::Signal(signal.clone())),
            ..Item::new(
                ItemId::Signal(signal.clone()),
                kind_of(signal),
                Show::Text(note.text.clone()),
            )
        };
    }
    let changed = |path: &str| {
        let mut files = details.diff.iter().flat_map(|diff| &diff.files);
        files.any(|file| file.path == path)
    };
    let checked = |name: &str| {
        let mut checks = details.checks.iter();
        checks.rfind(|check| check.run == details.checked_run() && check.result.name == name)
    };
    let (title, show) = match &signal.subject {
        Some(Subject::File { path, .. }) if changed(path) => {
            (path.clone(), patch_of(details, path))
        }
        Some(Subject::Check { name }) if checked(name).is_some() => (
            format!("log of {name}"),
            checked(name).map_or(Show::Text(String::new()), |check| {
                log_of(details, &check.step)
            }),
        ),
        Some(Subject::Ref { name, old, new }) => {
            let held = |value: &Option<String>| value.clone().unwrap_or("nothing".to_owned());
            let text = format!("{name}\n\nbefore  {}\nafter   {}\n", held(old), held(new));
            (name.clone(), Show::Text(text))
        }
        Some(Subject::Refs { refs }) => {
            let lines: Vec<_> = refs.iter().map(ToString::to_string).collect();
            let title = "changed branches and tags".to_owned();
            (title, Show::Text(lines.join("\n\n")))
        }
        Some(Subject::MovedTests { tests }) => {
            let why = "Nook cannot tell whether the files that they are in now are compiled.";
            let tests = tests.iter().map(ToString::to_string);
            let lines: Vec<_> = [why.to_owned()].into_iter().chain(tests).collect();
            ("moved tests".to_owned(), Show::Text(lines.join("\n\n")))
        }
        Some(
            Subject::File { .. }
            | Subject::Check { .. }
            | Subject::Note { .. }
            | Subject::Agent { .. }
            | Subject::Repository(_),
        )
        | None => {
            let text = Show::Text(signal.detail.clone());
            (kind_of(signal), text)
        }
    };
    let about = about_of(signal);
    // What a note says is on the next line, and so is how many tests moved or refs changed, or what
    // did in another repository.
    let is_below = matches!(
        signal.subject,
        Some(
            Subject::Note { .. }
                | Subject::MovedTests { .. }
                | Subject::Refs { .. }
                | Subject::Repository(_)
        )
    );
    let beside = (!is_below).then_some(&signal.detail);
    Item {
        beside: beside.cloned().unwrap_or_default(),
        reason: Some(Reason::Signal(signal.clone())),
        note: (show != Show::Text(signal.detail.clone()))
            .then(|| format!("{}: {}", kind_of(signal), signal.detail)),
        title,
        about,
        ..Item::new(ItemId::Signal(signal.clone()), kind_of(signal), show)
    }
}

fn gate(details: &TaskDetails, check: &CheckReport) -> Item {
    let result = &check.result;
    let (mark, mut how) = match (result.outcome, result.exit_code) {
        (CheckOutcome::Passed, _) => (("✓", Tone::Good), String::new()),
        (CheckOutcome::Failed, Some(code)) => (("✗", Tone::Bad), format!("  exit code {code}")),
        (CheckOutcome::Failed, None) => (("✗", Tone::Bad), "  killed".to_owned()),
        (CheckOutcome::TimedOut, _) => {
            let why = result.did_not_finish().unwrap_or_default();
            (("✗", Tone::Bad), format!("  {why}"))
        }
    };
    match details.given_limit(result) {
        Some(_) if result.outcome == CheckOutcome::TimedOut => how.push_str(", your limit"),
        Some(given) => {
            how.push_str("  with your limit ");
            how.push_str(&limit::show(given));
        }
        None => {}
    }
    if let Some(run) = result.taken_from {
        how.push_str("  from run ");
        how.push_str(&run.to_string());
    }
    // A gate that did not finish took as long as its limit, which the row says already.
    let right = match result.did_not_finish() {
        Some(_) => String::new(),
        None => format!("{:.1}s", result.duration.as_secs_f64()),
    };
    let (mark, tone) = mark;
    Item {
        mark: Some((Mark::Still(mark), tone)),
        right,
        title: format!("log of {}", result.name),
        ..Item::new(
            ItemId::Step(check.run, check.step.clone()),
            format!("{}{how}", result.name),
            log_of(details, &check.step),
        )
    }
}

/// The item of a gate that has not started, and so has no log.
fn gate_not_started(details: &TaskDetails, check: &UnfinishedCheck) -> Option<Item> {
    let (mark, name, right, text) = match check.state {
        // These are known from their logs.
        UnfinishedState::Running | UnfinishedState::Stopped => return None,
        UnfinishedState::Waiting => {
            let waiting = details.task.waiting_check.as_ref()?;
            let why = match waiting.waits_for {
                WaitsFor::Task(_) => {
                    "Only one gate with exclusive = true runs at a time, over all projects."
                }
                WaitsFor::Memory { .. } => {
                    "Memory is short. The gate starts when there is enough again,\n\
                     or when nothing else of Nook works."
                }
            };
            let waiting = waiting.to_string();
            let text = format!("{waiting}\n\n{why}\nIts time limit counts from its start.\n");
            ("·", waiting, "", text)
        }
        UnfinishedState::ToCome => {
            let text = "It has not run yet.\n".to_owned();
            ("·", check.name.clone(), "", text)
        }
        UnfinishedState::DidNotRun => {
            let text = "It did not run.\n".to_owned();
            ("-", check.name.clone(), "did not run", text)
        }
    };
    Some(Item {
        mark: Some((Mark::Still(mark), Tone::Quiet)),
        is_dim: check.state != UnfinishedState::Waiting,
        right: right.to_owned(),
        ..Item::new(
            ItemId::Step(check.run, check.step.clone()),
            name,
            Show::Text(text),
        )
    })
}

/// The step `name`, with its run if that is a later one.
fn step_name(name: &str, run: u32) -> String {
    if run > 1 {
        format!("{name}  run {run}")
    } else {
        name.to_owned()
    }
}

/// What happened beside the work of the task and does not count for its state.
fn beside_the_task(details: &TaskDetails) -> Vec<Section> {
    let left = details.left_running.iter().rev().map(left_running);
    let pulled = details.pulled.iter().map(pulled);
    [
        section("still ran afterwards", Tone::Busy, left.collect()),
        section("pulled while it ran", Tone::Busy, pulled.collect()),
    ]
    .into_iter()
    .filter(|section| !section.items.is_empty())
    .collect()
}

/// The item of what a step left running.
fn left_running(left: &LeftRunning) -> Item {
    let name = step_name(&left.name, left.run);
    let (right, processes) = match left.processes.len() {
        0 => (String::new(), format!("{NOT_FOUND}\n")),
        count => {
            let lines = left.processes.iter().map(|process| {
                // A command can have several lines.
                format!("{}  {}\n", process.pid, left_command(process))
            });
            let plural = if count == 1 { "" } else { "es" };
            (format!("{count} process{plural}"), lines.collect())
        }
    };
    let is_known = left.processes.iter().all(|it| it.started.is_some());
    let why = if is_known {
        "Nook did not stop this, because build tools leave some processes on purpose. It can have \
         ended since. If you do not need it, stop it yourself."
    } else {
        "Nook cannot tell whether what may be another program is still of this step, so it does \
         not stop it. It can have ended since. Look what it is before you stop it yourself."
    };
    Item {
        right,
        title: format!("what {name} left running"),
        ..Item::new(
            ItemId::Left(left.step.clone()),
            name,
            Show::Text(format!("{processes}\n{why}\n")),
        )
    }
}

/// The item of a branch that only moved forward to what the remote has.
fn pulled(change: &RefChange) -> Item {
    let moved = one_line(&change.to_string());
    let name = change.name.strip_prefix("refs/heads/");
    let name = one_line(name.unwrap_or(&change.name));
    let why = "The remote has this commit on the same branch, so it is no reason to look at the \
               task.";
    Item {
        title: format!("{name} was pulled"),
        ..Item::new(
            ItemId::Pulled(change.clone()),
            &name,
            Show::Text(format!("{moved}\n\n{why}\n")),
        )
    }
}

/// What the setup made and Git does not ignore, if there is something.
fn made_by_setup(made: &[MadeEntry]) -> Option<Section> {
    if made.is_empty() {
        return None;
    }
    let lines = made.iter().map(|made| {
        let ignore = one_line(&made.ignore);
        format!("{ignore}\n  {}\n", made_rule(made))
    });
    let lines: String = lines.collect();
    let item = Item {
        right: made.len().to_string(),
        title: "what the setup made and Git does not ignore".to_owned(),
        ..Item::new(
            ItemId::Made,
            "left out of the change".to_owned(),
            Show::Text(format!("{lines}\n{MADE_ADVICE}\n")),
        )
    };
    Some(section("made by the setup", Tone::Busy, vec![item]))
}

/// The item of a step that has only a log.
fn step(log: &StepLog) -> Item {
    let name = step_name(&log.name, log.run);
    Item {
        mark: (!log.ended).then_some((Mark::Runs, Tone::Busy)),
        title: format!("log of {name}"),
        grows: !log.ended,
        ..Item::new(
            ItemId::Step(log.run, log.step.clone()),
            name,
            Show::Read(Source::Log {
                step: log.step.clone(),
            }),
        )
    }
}

fn decision(details: &TaskDetails) -> Option<Section> {
    let decision = details.decision.as_ref()?;
    let (mark, word, reason) = match &decision.verdict {
        Verdict::Approved { reason } => (("✓", Tone::Good), "approved by you", reason.as_deref()),
        Verdict::Rejected { reason } => (("✗", Tone::Bad), "rejected by you", Some(&**reason)),
    };
    let reason = reason.unwrap_or("No reason was given.");
    let text = format!("{word}\n\n{reason}\n\ncommit {}\n", decision.commit);
    let (mark, tone) = mark;
    let item = Item {
        mark: Some((Mark::Still(mark), tone)),
        about: Some(reason.to_owned()),
        title: "decision".to_owned(),
        ..Item::new(ItemId::Decision, word, Show::Text(text))
    };
    Some(section("decision", Tone::Busy, vec![item]))
}

fn patch_of(details: &TaskDetails, path: &str) -> Show {
    match (&details.diff, &details.commit) {
        (Some(diff), Some(commit)) => Show::Read(Source::File {
            base: diff.base_commit.clone(),
            commit: commit.clone(),
            path: path.to_owned(),
        }),
        _ => Show::Text("No commit was recorded.".to_owned()),
    }
}

fn log_of(details: &TaskDetails, step: &str) -> Show {
    match details.logs.iter().find(|log| log.step == step) {
        Some(log) => Show::Read(Source::Log {
            step: log.step.clone(),
        }),
        None => Show::Text("The log was deleted.".to_owned()),
    }
}

#[cfg(test)]
mod tests;
