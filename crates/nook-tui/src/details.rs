//! The state of the details of one task: the list of what there is to look at,
//! what is chosen in it, and the text of that.

use std::collections::BTreeSet;
use std::time::SystemTime;

use nook_client::clock::Now;
use nook_client::text::{MADE_ADVICE, NOT_FOUND, WAITS_FOR_YOU, made_rule, one_line, quiet};
use nook_core::commits::TaskCommit;
use nook_core::config::OnFail;
use nook_core::event::{
    AgentNote, CheckOutcome, DiffSummary, MadeEntry, PullRequest, RefChange, Risk, Signal, Subject,
    Verdict,
};
use nook_core::event::{NoteIssue, WaitsFor};
use nook_core::issue::Issue;
use nook_core::issue::known::IssueRef;
use nook_core::limit;
use nook_core::note::NOTE_LEFT;
use nook_core::project::ProjectName;
use nook_core::pull_request::{
    CiRerun, Comment, DropRule, Mergeability, NotDropped, Problem, PullRequestCheck,
    PullRequestCheckOutcome, PullRequestState, PullRequestStatus, PullRequestUnreachable,
    Readiness, ReviewVerdict, cut_off, reviews_said,
};
use nook_core::status::{
    CheckReport, LeftRunning, StepLog, TaskDetails, UnfinishedCheck, UnfinishedState,
};
use nook_core::task::{Task, TaskId, TaskState};

use crate::asked;
use crate::card::{Standing, has_other_commits, reason, waits_on_pull_request};
use crate::dialog::silence;
use crate::doc::{Breaks, Doc, Kind, LineKind, Pager};
use crate::motion::Mark;
use crate::number::Numbered;
use crate::patch::counts_of;
use crate::reader::{Piece, Reading, Results, Source, Wanted};
use crate::rerun_ci;
use crate::talk::can_start;
use crate::text::{fit, fit_end, fold};
use crate::theme::Hue;

mod closing;
pub(crate) mod operations;
mod relations;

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

/// The signals that the user has looked at, each with the task, the run, and the
/// commit that it was found in.
pub(crate) type Looked = BTreeSet<LookedAt>;

type LookedAt = (TaskId, u32, Option<String>, Signal);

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
    Reason,
    RiskRule(usize),
    PullRequest,
    Decision,
    Commit(String),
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
pub(crate) struct Item {
    id: ItemId,
    pub(crate) mark: Option<(Mark, Tone)>,
    pub(crate) text: String,
    /// Whether its text is dim, because it is a gate that has not run and does not wait.
    pub(crate) is_dim: bool,
    /// What is at the right end of the line.
    pub(crate) right: String,
    /// When it began, if it is a gate that runs. Then it shows there how long that is
    /// ago.
    pub(crate) runs_since: Option<SystemTime>,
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
    looked.contains(&looked_key(details, signal))
}

fn looked_key(details: &TaskDetails, signal: &Signal) -> LookedAt {
    let commit = details.commit.clone();
    (details.task.id, details.runs, commit, signal.clone())
}

/// What a signal is about, in the fewest words.
fn about_of(signal: &Signal) -> Option<String> {
    signal.subject.as_ref().map(|subject| match subject {
        Subject::Check { name } => name.clone(),
        Subject::File { .. } | Subject::Ref { .. } => subject.to_string(),
        Subject::MovedTests { .. } | Subject::Refs { .. } => signal.detail.clone(),
        Subject::Note { .. } => {
            let line = signal.detail.strip_prefix(NOTE_LEFT);
            line.unwrap_or(&signal.detail).to_owned()
        }
    })
}

/// What [`about_of`] says in at most `room` columns. The end of a path matters most, and
/// the beginning of a sentence.
pub(crate) fn fit_about(signal: &Signal, room: usize) -> Option<String> {
    let about = about_of(signal)?;
    Some(match signal.subject {
        Some(Subject::Note { .. } | Subject::MovedTests { .. } | Subject::Refs { .. }) => {
            fit(&about, room)
        }
        _ => fit_end(&about, room),
    })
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
            is_dim: false,
            right: String::new(),
            runs_since: None,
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

    /// Whether it is an operation that Nook refused, and is about the reason.
    pub(crate) fn is_refused(&self) -> bool {
        matches!(self.id, ItemId::Refused(..))
    }

    pub(crate) fn grows(&self) -> bool {
        self.grows
    }
}

/// Items with a heading.
#[derive(Debug)]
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
pub(crate) enum TextState {
    Reading,
    Failed(String),
    /// The text, or the standard output and the standard error.
    Ready(Box<[Pager; 2]>),
}

/// The text of the chosen item.
#[derive(Debug)]
struct Text {
    /// The number that the reader answers with.
    id: u64,
    /// The item that it is the text of.
    item: ItemId,
    show: Show,
    state: TextState,
    /// Whether the user asked for the standard error, or for the standard
    /// output. Without it, the standard output is shown unless it is empty.
    stderr: Option<bool>,
}

#[derive(Debug)]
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
    /// Whether they say the account of each run, because there is more than one.
    names_accounts: bool,
}

impl Details {
    pub(crate) fn new(reading: Reading) -> Self {
        Self {
            task: reading.task,
            sections: reading
                .results
                .as_ref()
                .map_or_else(Vec::new, |it| sections(it, false)),
            names_accounts: false,
            reading,
            chosen: None,
            pane: Pane::List,
            text: None,
            scroll: 0,
            search: None,
            before: None,
        }
    }

    /// What is said above the text of the chosen item: what it says itself, or that GitHub
    /// does not answer.
    pub(crate) fn note(&self, now: SystemTime) -> String {
        let item = self.current();
        let note = item.and_then(|item| {
            let silent = item.unreachable.as_ref();
            let silent = silent.map(|unreachable| silence(unreachable, now));
            item.note.clone().or(silent)
        });
        note.unwrap_or_default()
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
            self.sections = sections(results, self.names_accounts);
        }
    }

    /// Says the account of each run or not, from now on.
    pub(crate) fn name_accounts(&mut self, are_named: bool) {
        if self.names_accounts != are_named {
            self.names_accounts = are_named;
            if let Some(results) = &self.reading.results {
                self.sections = sections(results, are_named);
            }
        }
    }

    pub(crate) fn take_results(&mut self, revision: u64, results: Result<Box<Results>, String>) {
        if let Ok(results) = &results {
            self.sections = sections(results, self.names_accounts);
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
    pub(crate) fn settle(&mut self, number: u64) {
        let Some(item) = self.current() else {
            self.text = None;
            return;
        };
        let (id, show) = (item.id.clone(), item.show.clone());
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
        let needs_nothing = details.pull_request_problems().is_empty();
        let fixed = fixed(self.reading.results.as_ref()?);
        let is_of_fix = |hash: &str| fixed.iter().any(|commit| commit.hash == hash);
        let is_first = |item: &Item| match (details.task.state, &item.id) {
            (TaskState::Passed, ItemId::Commit(hash)) => needs_nothing && is_of_fix(hash),
            (TaskState::NeedsReview, ItemId::Signal(_))
            | (TaskState::Passed, ItemId::PullRequest)
            | (TaskState::Failed, ItemId::Decision)
            | (TaskState::Passed | TaskState::Error, ItemId::Reason) => true,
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
        let found = self.items().position(is_first);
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

    /// Notes that the chosen signal was looked at, if what it is about is shown.
    pub(crate) fn note_looked(&self, looked: &mut Looked) {
        if matches!(self.text(), Some(TextState::Ready(_)))
            && let Some(signal) = self.current().and_then(Item::signal)
        {
            looked.extend(
                self.reading
                    .results
                    .as_ref()
                    .map(|results| looked_key(&results.details, signal)),
            );
        }
    }

    pub(crate) fn was_looked_at(&self, signal: &Signal, looked: &Looked) -> bool {
        self.reading
            .results
            .as_ref()
            .is_some_and(|results| was_looked_at(&results.details, signal, looked))
    }

    /// How many signals there are, and how many the user has not looked at.
    pub(crate) fn signals(&self, looked: &Looked) -> (usize, usize) {
        let signals = || self.items().filter_map(Item::signal);
        let left = signals().filter(|signal| !self.was_looked_at(signal, looked));
        (signals().count(), left.count())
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
    pub(crate) fn of(overview: &Task, details: &Details, looked: &Looked, now: Now<'_>) -> Self {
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
        let more = Some(more).filter(|more| !more.is_empty());
        let results = details.reading.results.iter();
        let by_itself = results.flat_map(|results| results.details.began_again.clone());
        let said = { more.into_iter().chain(about) }.chain(retries(overview));
        let said: Vec<String> = said.chain(by_itself).collect();
        let (name, next) = name_and_next(overview);
        Self {
            mark: Standing::of(overview).mark,
            name,
            more: said.join(" · "),
            next,
        }
    }
}

/// How many automatic retries a task that has stopped had, and why no more come, once there is
/// something to say about them.
fn retries(overview: &Task) -> Option<String> {
    let has_stopped = matches!(overview.state, TaskState::Failed | TaskState::Error);
    let report = overview.retries.report().filter(|_| has_stopped)?;
    let is_new = report.had == 0 && report.same_gate.is_none();
    (!is_new).then(|| format!("retries: {}", report.describe()))
}

/// How it is called where a task stands, and what comes next, in a few words.
fn name_and_next(overview: &Task) -> (&'static str, String) {
    let is_planned = overview.next_start().is_some();
    let again = if is_planned {
        "next: the agent, by itself"
    } else if can_start(overview) {
        "resume, retry, and talk go back"
    } else {
        "retry runs the agent"
    };
    let (name, next) = match overview.state {
        TaskState::Waiting if overview.waits_for_not_planned() => {
            ("stuck", "drop it, or unblock its issue on GitHub")
        }
        TaskState::Waiting if !overview.stuck_behind().is_empty() => {
            ("stuck", "C frees it, D gives it up too")
        }
        TaskState::Waiting if overview.open_conflict().is_some() => {
            ("stuck", "correct one of them, or free it with C")
        }
        TaskState::Waiting => ("waiting", "next: the agent, once they are done"),
        TaskState::Queued if overview.is_left_in_the_queue() => ("stuck", "D drops it"),
        TaskState::Queued if overview.waits_for_a_rule() => {
            ("queued", "next: the agent, or a rule drops it")
        }
        TaskState::Queued => ("queued", "next: the agent"),
        TaskState::Running if overview.waits_for_user() => (WAITS_FOR_YOU, "i goes on talking"),
        TaskState::Running if overview.interactive => ("talking with you", "next: the gates"),
        TaskState::Preparing | TaskState::Running => ("working", "next: the gates"),
        TaskState::Verifying if overview.waiting_check.is_some() => {
            ("the gates wait", "next: you, if anything is found")
        }
        TaskState::Verifying => ("the gates run", "next: you, if anything is found"),
        TaskState::NeedsReview => ("undecided", "approve goes on, talk goes back"),
        TaskState::Passed if waits_on_pull_request(overview) => {
            return ("undecided", next_for_pull_request(overview));
        }
        TaskState::Passed => return ("ready", next_for_pull_request(overview)),
        TaskState::Failed if overview.can_be_fixed() && !is_planned => {
            ("failed", "fix and talk go back")
        }
        TaskState::Failed if overview.rejection().is_some() => ("rejected by you", again),
        TaskState::Failed => ("failed", again),
        TaskState::Error => ("stopped", again),
        TaskState::Cleaned => ("cleaned", ""),
        TaskState::Dropped => ("dropped", "resume and retry use its branch"),
        TaskState::Merged => ("merged", ""),
    };
    (name, next.to_owned())
}

fn next_for_pull_request(overview: &Task) -> String {
    if overview.update_conflict.is_some() {
        return "fix lets the agent merge the new changes".to_owned();
    }
    if overview.needs_update() {
        return "U brings the new changes in".to_owned();
    }
    if overview.about_earlier().is_some() {
        return "next: a pull request, after the merge".to_owned();
    }
    let problems = overview.pull_request_problems();
    let can_push = overview.commit_to_push().is_ok();
    match problems.first() {
        Some(Problem::ChangesRequested(_)) => "fix gives the review to the agent".to_owned(),
        Some(Problem::ChecksFailed(_)) => "fix gives the log to the agent".to_owned(),
        Some(Problem::ChecksCutOff(..)) => rerun_ci::next(overview).to_owned(),
        Some(Problem::Conflict(base)) => format!("fix lets the agent merge {base}"),
        // Another pull request can take the place of one that is closed. After a
        // merge, the task may have more to push.
        Some(Problem::Closed) => "fix does it another way, D drops it".to_owned(),
        Some(Problem::Merged) if can_push => "p opens another pull request, D drops it".to_owned(),
        Some(Problem::Merged) => "D drops it".to_owned(),
        None => match overview.pull_request {
            _ if overview.push_failed.is_some() => "p tries again".to_owned(),
            Some(_) if can_push => "next: a push to the pull request".to_owned(),
            None if can_push => "next: a pull request".to_owned(),
            Some(_) if overview.pull_request_to_merge().is_ok() => "m merges it".to_owned(),
            Some(_) if has_other_commits(overview) => {
                "O opens GitHub, to merge it there".to_owned()
            }
            Some(_) => "it cannot be merged yet".to_owned(),
            None => String::new(),
        },
    }
}

/// Everything there is to look at, in the order in which a person needs it.
fn sections(results: &Results, names_accounts: bool) -> Vec<Section> {
    let details = &results.details;
    let state = details.task.state;
    let mut all = vec![section(
        if details.issue.is_some() {
            "asked  from GitHub"
        } else {
            "asked"
        },
        Tone::Busy,
        asked_items(details, names_accounts),
    )];
    all.extend(details.about_issue().as_deref().map(issue_now));
    all.extend({ details.issue_write_failed.as_deref() }.map(issue_not_written));

    if !details.signals.is_empty() {
        let title = if state == TaskState::NeedsReview {
            "why it needs you"
        } else {
            "why it needed you"
        };
        let items = details.signals.iter().map(|found| signal(details, found));
        all.push(section(title, Tone::Waits, items.collect()));
    }
    // A rejection is shown as the decision. It holds also if a resume could not go on after it,
    // and then the reason is another one.
    let is_decision = details.decision.as_ref().is_some_and(|decision| {
        matches!(&decision.verdict, Verdict::Rejected { reason } if *reason == details.task.reason)
    });
    let ended = match state {
        TaskState::Failed | TaskState::Error if !is_decision => Some(("why it stopped", Tone::Bad)),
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
    all.extend(details.push_failed.as_ref().map(|failed| {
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
        section(title, Tone::Waits, vec![item])
    }));
    all.extend(closing::rules(details));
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
    all.extend(
        details
            .pull_request
            .as_ref()
            .map(|open| pull_request(results, open)),
    );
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
    let before = details.logs.iter().filter(|log| !log.is_gate());
    let before: Vec<Item> = before.map(step).collect();
    if !before.is_empty() {
        all.push(section("logs", Tone::Busy, before));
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
    let checks: Vec<String> = status.checks.iter().map(check_text).collect();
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
    for check in status
        .checks
        .iter()
        .filter(|check| check.outcome.counts_as_failed() || was_cut_off(check))
    {
        if let Some(log) = &check.log {
            let name = one_line(&check.name);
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
        let base = one_line(&status.base);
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
fn check_text(check: &PullRequestCheck) -> String {
    let name = one_line(&check.name);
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
        Some(Subject::File { .. } | Subject::Check { .. } | Subject::Note { .. }) | None => {
            let text = Show::Text(signal.detail.clone());
            (kind_of(signal), text)
        }
    };
    let about = about_of(signal);
    Item {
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
                format!("{}  {}\n", process.pid, one_line(&process.command))
            });
            let plural = if count == 1 { "" } else { "es" };
            (format!("{count} process{plural}"), lines.collect())
        }
    };
    let why = "Nook did not stop this, because build tools leave some processes on purpose. It \
               can have ended since. If you do not need it, stop it yourself.";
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
mod tests {
    use std::time::Duration;

    use nook_core::activity::Activity;
    use nook_core::config::OnFail;
    use nook_core::dependency::{Blocker, BlockerStatus};
    use nook_core::event::{
        AgentNote, Decider, Decision, IssueChange, PushFailed, SignalKind, Subject, Verdict,
    };
    use nook_core::issue::Issue;
    use nook_core::issue::known::IssueRef;
    use nook_core::limit::GateLimit;
    use nook_core::note::{LastMessage, NOTE_LEFT};
    use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState, ReviewVerdict};
    use nook_core::status::{AgentReport, CheckReport, StepLog, TaskDetails, UnfinishedState};
    use nook_core::task::{Task, TaskId, TaskState};
    use ratatui::crossterm::event::{Event, KeyCode, MouseEventKind};

    use super::{ItemId, Pane, Show};
    use crate::app::App;
    use crate::fixtures::*;
    use crate::reader::{Piece, Read, Results, Source};
    use crate::select::Place;
    use crate::theme::Scheme;

    const SIZE: (u16, u16) = (132, 40);

    fn screen(app: &mut App) -> String {
        text(&render(app, SIZE.0, SIZE.1))
    }

    /// Opens the only task.
    fn opened(overview: Task, results: Results, read: &dyn Fn(&Source) -> [String; 2]) -> App {
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app);
        open(&mut app, results, read);
        app
    }

    /// Presses a key, and reads what is chosen then.
    fn press_and_read(app: &mut App, code: KeyCode) -> String {
        press(app, code);
        answer(app, &named);
        screen(app)
    }

    /// The column and the row of `what` on the screen.
    fn place(screen: &str, what: &str) -> (u16, u16) {
        let found = screen.lines().zip(0..).find_map(|(line, row)| {
            let (before, _) = line.split_once(what)?;
            Some((u16::try_from(crate::text::width(before)).unwrap(), row))
        });
        found.unwrap_or_else(|| panic!("no {what:?} on:\n{screen}"))
    }

    #[test]
    fn the_signal_of_a_file_shows_its_diff_and_that_of_a_gate_its_log() {
        let (overview, results) = several_signals();
        let mut app = opened(overview, results, &named);

        let first = screen(&mut app);
        assert!(first.contains("file tests/login.rs"), "{first}");
        assert!(first.contains("+the new line"), "{first}");

        press_and_read(&mut app, KeyCode::Char('j'));
        let gate = press_and_read(&mut app, KeyCode::Char('j'));
        assert!(gate.contains("log of lint, standard output"), "{gate}");
        assert!(
            gate.contains("the output in /logs/check-2.stdout"),
            "{gate}"
        );
        let errors = press_and_read(&mut app, KeyCode::Char('e'));
        assert!(
            errors.contains("the output in /logs/check-2.stderr"),
            "{errors}"
        );
    }

    /// A run of the agent that said `message` and left `note`, if there are any.
    fn said(run: u32, message: Option<&str>, left: Option<AgentNote>) -> AgentReport {
        AgentReport {
            last_message: message.map(|text| LastMessage {
                text: text.to_owned(),
                is_cut: false,
            }),
            note: left,
            ..agent_run(run, "claude", "Fix it", "Fix it")
        }
    }

    #[test]
    fn the_note_is_the_first_choice_and_shows_all_of_it() {
        let (overview, results) = with_a_note();
        let mut app = opened(overview, results, &named);

        let shown = screen(&mut app);
        assert!(shown.contains("▸ note left"), "{shown}");
        assert!(shown.contains("╭─ note of the agent ─"), "{shown}");
        assert!(shown.contains("It needs an issue of its own."), "{shown}");
        assert!(shown.contains("and it can be wrong."), "{shown}");
        assert!(shown.contains("1 reason, all looked at"), "{shown}");
        // It is there once, as a reason to look.
        assert!(!shown.contains("the agent left a note "), "{shown}");
    }

    #[test]
    fn a_long_note_keeps_its_beginning_and_a_long_path_its_end() {
        let about = |subject, detail: &str| {
            let signal = nook_core::event::Signal {
                kind: SignalKind::NoteLeft,
                subject: Some(subject),
                detail: detail.to_owned(),
            };
            super::fit_about(&signal, 8).expect("a subject")
        };

        let noted = about(
            Subject::Note { run: 1 },
            &format!("{NOTE_LEFT}abcdefghijkl"),
        );
        assert_eq!(noted, "abcdefg…");
        let path = Subject::File {
            path: "abcdefghijkl".to_owned(),
            line: None,
        };
        assert_eq!(about(path, ""), "…fghijkl");
    }

    #[test]
    fn tests_that_moved_are_one_reason_that_shows_each_of_them() {
        let (overview, mut results) = several_signals();
        results.details.signals = vec![moved_tests()];
        let mut app = opened(overview, results, &named);

        let shown = screen(&mut app);
        for says in [
            "▸ test weakened",
            "╭─ moved tests ─",
            "adds from src/store.rs:12 to src/add.rs:8",
            "reads from src/store.rs:20 to src/read.rs:8",
        ] {
            assert!(shown.contains(says), "no {says:?} on:\n{shown}");
        }
        // The row of the kind does not repeat the line below it.
        let row = shown.lines().find(|line| line.contains("▸ test weakened"));
        assert!(!row.unwrap().contains("2 tests"), "{shown}");
        let below = shown
            .lines()
            .any(|line| line.contains("   2 tests moved to"));
        assert!(below, "{shown}");

        press(&mut app, KeyCode::Char('a'));
        let shown = screen(&mut app);
        assert!(shown.contains("test weakened  2 tests moved to"), "{shown}");
    }

    #[test]
    fn branches_that_changed_are_one_reason_that_shows_each_of_them() {
        let (overview, mut results) = several_signals();
        results.details.signals = vec![changed_refs()];
        let mut app = opened(overview, results, &named);

        let shown = screen(&mut app);
        for says in [
            "▸ ref changed",
            "╭─ changed branches and tags ─",
            "refs/heads/a was created at c0ffee",
            "refs/heads/b was deleted at ba5e",
        ] {
            assert!(shown.contains(says), "no {says:?} on:\n{shown}");
        }
        // The row of the kind does not repeat the line below it.
        let row = shown.lines().find(|line| line.contains("▸ ref changed"));
        assert!(!row.unwrap().contains("2 branches"), "{shown}");
        let below = { shown.lines() }.any(|line| line.contains("   2 branches or tags"));
        assert!(below, "{shown}");

        press(&mut app, KeyCode::Char('a'));
        let shown = screen(&mut app);
        assert!(shown.contains("ref changed  2 branches or tags"), "{shown}");
    }

    #[test]
    fn a_focused_test_is_on_the_card_and_in_the_details() {
        let (overview, results) = with_a_focused_test();
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app);
        give_results(&mut app, results.clone());
        let shown = screen(&mut app);
        for says in [
            "every check passed, but only foc…",
            "● test focused cart/cart_test.go:33",
        ] {
            assert!(shown.contains(says), "no {says:?} on:\n{shown}");
        }

        open(&mut app, results, &named);
        let shown = screen(&mut app);
        for says in ["▸ test focused", "only focused tests run, because \"Cart::"] {
            assert!(shown.contains(says), "no {says:?} on:\n{shown}");
        }
    }

    #[test]
    fn approving_a_note_says_that_it_was_read() {
        let (overview, results) = with_a_note();
        let mut app = opened(overview, results.clone(), &named);
        press(&mut app, KeyCode::Char('a'));
        let read = "This says that you have read the note of the agent.";
        let shown = screen(&mut app);
        assert!(shown.contains(read), "{shown}");
        assert!(
            shown.contains("note left  A retry can hang in the mailer"),
            "{shown}"
        );

        let (other, results) = several_signals();
        let mut app = opened(other, results, &named);
        press(&mut app, KeyCode::Char('a'));
        let shown = screen(&mut app);
        assert!(shown.contains("Approve task 18"), "{shown}");
        assert!(!shown.contains(read), "{shown}");
    }

    #[test]
    fn the_last_message_of_every_run_can_be_read_the_last_one_first() {
        let overview = task(1, TaskState::Passed, "every check passed", 60);
        let runs = vec![
            said(1, Some("It said one."), None),
            // It printed nothing, or its log was deleted.
            said(2, None, None),
            said(3, Some("It said three."), None),
        ];
        let results = asked_in(results(&overview), runs);
        let mut app = opened(overview.clone(), results, &named);
        let shown = screen(&mut app);
        let (_, last) = place(&shown, "last message  run 3");
        let first = place(&shown, "last message  run 1");
        assert!(last < first.1, "{shown}");
        assert!(!shown.contains("last message  run 2"), "{shown}");
        assert!(!shown.contains("the agent left a note"), "{shown}");

        click(&mut app, first);
        let shown = screen(&mut app);
        assert!(shown.contains("It said one."), "{shown}");
        assert!(!shown.contains("printed more"), "{shown}");

        // The only run needs no number, and a message can be the end of more.
        let mut only = said(1, Some("The end."), None);
        only.last_message.as_mut().unwrap().is_cut = true;
        let results = asked_in(crate::fixtures::results(&overview), vec![only]);
        let mut app = opened(overview, results, &named);
        let shown = screen(&mut app);
        assert!(!shown.contains("last message  run"), "{shown}");
        click(&mut app, place(&shown, "last message"));
        let shown = screen(&mut app);
        assert!(shown.contains("The agent printed more before"), "{shown}");
    }

    #[test]
    fn a_gate_with_a_limit_of_the_user_says_so_whether_it_finished_or_not() {
        let limit = Duration::from_mins(90);
        let (overview, _) = did_not_finish();
        let mut finished = checked(results(&overview), "mutants", 0, OnFail::Fail);
        finished.details.checks[0].result.timeout = limit;
        let stopped = timed_out(results(&overview), "slow", limit);
        for (name, mut results, row) in [
            ("mutants", finished, "mutants  with your limit 90m"),
            ("slow", stopped, "slow  did not finish in 90m, your limit"),
        ] {
            results.details.limits = vec![GateLimit {
                name: name.to_owned(),
                timeout: limit,
            }];
            let mut app = opened(overview.clone(), results, &named);
            // The list has the whole width here, and so room for the whole row.
            let shown = text(&render(&mut app, 80, 40));
            assert!(shown.contains(row), "no {row:?} on:\n{shown}");
        }
    }

    #[test]
    fn the_issue_from_a_note_that_is_a_signal_is_beside_it() {
        let (overview, mut results) = with_a_note();
        results.details.agent_runs[0].issue = Some(nook_core::event::NoteIssue {
            number: 61,
            url: "https://github.com/yournook/app/issues/61".to_owned(),
        });
        let mut app = opened(overview, results, &named);
        let shown = screen(&mut app);
        let row = shown.lines().find(|row| row.contains("note left")).unwrap();
        assert!(row.contains("issue #61"), "{shown}");
    }

    #[test]
    fn a_note_that_is_no_signal_is_shown_too_and_says_what_is_wrong_with_it() {
        let overview = Task {
            note: Some("look".to_owned()),
            ..task(1, TaskState::Failed, "test: exit code 1", 60)
        };
        let cut = AgentNote {
            is_cut: true,
            is_complete: false,
            ..note("look here\nand there")
        };
        let runs = vec![
            said(1, None, Some(note("the old one"))),
            said(2, None, Some(cut)),
        ];
        let results = asked_in(results(&overview), runs);
        let mut app = opened(overview, results, &named);

        let shown = screen(&mut app);
        assert!(shown.contains("✗ failed  note · test"), "{shown}");
        let (_, heading) = place(&shown, "the agent left a note");
        let last = place(&shown, "look here");
        let (_, first) = place(&shown, "the old one");
        assert!(heading < last.1 && last.1 < first, "{shown}");
        for (text, run) in [("look here", "run 2"), ("the old one", "run 1")] {
            let row = shown.lines().find(|row| row.contains(text)).unwrap();
            assert!(row.contains(run), "{row}");
        }
        click(&mut app, last);
        let shown = screen(&mut app);
        assert!(shown.contains("note of the agent  run 2"), "{shown}");
        for text in ["and there", "its beginning or end", "cut here"] {
            assert!(shown.contains(text), "{text:?} is not on\n{shown}");
        }
    }

    #[test]
    fn what_an_agent_says_cannot_change_the_screen() {
        let evil = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{9b}31m";
        let (mut overview, mut results) = with_a_note();
        overview.note = Some(evil.to_owned());
        overview.reason = format!("every check passed, but {NOTE_LEFT}{evil}");
        results.details.task = overview.clone().into();
        results.details.agent_runs = vec![said(1, Some(evil), Some(note(evil)))];
        results.details.signals[0].detail = format!("{NOTE_LEFT}{evil}");
        for size in [(132, 40), (80, 24), (60, 20)] {
            let mut app = app(Scheme::Plain, vec![overview.clone()]);
            let check = |app: &mut App| {
                let buffer = render(app, size.0, size.1);
                for cell in &buffer.content {
                    let symbol = cell.symbol();
                    assert!(!symbol.chars().any(controls), "{symbol:?}");
                }
                let shown = text(&buffer);
                assert!(shown.contains("evil\\u{1b}[2J"), "{shown}");
            };
            check(&mut app);
            open(&mut app, results.clone(), &named);
            check(&mut app);
            press_keys(&mut app, "a");
            check(&mut app);
            press(&mut app, KeyCode::Esc);
            press_keys(&mut app, "j");
            check(&mut app);
        }
    }

    #[test]
    fn what_was_written_in_sentences_is_broken_between_words_in_120_and_80_columns() {
        const SAID: &str = "If the server closes the connection while send() waits, the loop \
                            in src/mailer.rs never ends. I did not change it, because the task \
                            is about the logger, and a retry needs an issue of its own.";
        let (mut overview, mut results) = with_a_note();
        overview.pull_request = Some(crate::fixtures::pull_request(11));
        let status = with_comment(github(), "mika", Some(("src/mailer.rs", 12)), SAID);
        overview.pull_request_status = Some(status.clone());
        let details = &mut results.details;
        details.pull_request.clone_from(&overview.pull_request);
        details.pull_request_status = Some(status);
        details.prompt = Some(SAID.to_owned());
        details.agent_runs[0].prompt = Some(SAID.to_owned());
        details.issue = Some(Issue {
            body: SAID.to_owned(),
            ..crate::fixtures::issue(52)
        });
        details.decision = Some(Decision {
            by: Decider::User,
            commit: "c0de".to_owned(),
            verdict: Verdict::Rejected {
                reason: SAID.to_owned(),
            },
        });
        details.agent_runs[0].last_message = Some(LastMessage {
            text: format!("Done.\n\n{SAID}"),
            is_cut: false,
        });
        for (columns, rows) in [(120, 34), (80, 24)] {
            let mut app = opened(overview.clone(), results.clone(), &named);
            let mut broken = Vec::new();
            let count = app.details.as_ref().unwrap().items().count();
            for at in 0..count {
                app.details.as_mut().unwrap().choose(at);
                app.settle_details();
                render(&mut app, columns, rows);
                let item = app.details.as_ref().unwrap().current().unwrap();
                if matches!(item.show, Show::Read(_)) {
                    continue;
                }
                let id = item.id.clone();
                let body = app.hits.text(Place::Text).unwrap();
                let width = usize::from(body.width);
                let pager = app.details.as_mut().unwrap().pager().unwrap();
                pager.go_to_start();
                let shown = pager.view(width, 10_000, None);
                for line in 0..pager.doc.len() {
                    let rows: Vec<_> = shown.iter().filter(|row| row.line == line).collect();
                    let cells = pager.doc.cells(line);
                    let mut ends: Vec<usize> = rows.iter().skip(1).map(|row| row.from).collect();
                    ends.push(cells.len());
                    let whole: Vec<String> = { rows.iter().zip(ends) }
                        .map(|(row, end)| cells[row.from..end].concat())
                        .collect();
                    for (row, whole) in rows.iter().zip(&whole) {
                        assert_eq!(row.text, crate::text::fit_row(whole, width), "{id:?}");
                    }
                    crate::fixtures::assert_between_words(&whole, width);
                    if whole.len() > 1 {
                        broken.push(id.clone());
                    }
                }
            }
            let note = |id: &ItemId| matches!(id, ItemId::Signal(_));
            assert!(broken.iter().any(note), "in {columns}: {broken:?}");
            for id in [
                ItemId::Asked,
                ItemId::PullRequest,
                ItemId::Decision,
                ItemId::Message(1),
            ] {
                assert!(broken.contains(&id), "{id:?} in {columns}: {broken:?}");
            }
        }
    }

    #[test]
    fn a_note_in_any_language_keeps_its_width() {
        for (language, line) in LANGUAGES {
            let (mut overview, mut results) = with_a_note();
            overview.note = Some(line.to_owned());
            results.details.agent_runs = vec![said(1, Some(line), Some(note(line)))];
            results.details.signals[0].detail = format!("{NOTE_LEFT}{line}");
            let mut app = opened(overview, results, &named);
            for size in [(80, 24), SIZE] {
                let shown = text(&render(&mut app, size.0, size.1));
                // The right edge of the frame is in the same column in every row.
                let edges: Vec<usize> = shown
                    .lines()
                    .filter(|line| line.contains('┃'))
                    .map(|line| crate::text::width(&line[..line.rfind('┃').unwrap()]))
                    .collect();
                assert!(edges.len() > 5, "{shown}");
                assert!(
                    edges.iter().all(|edge| *edge == edges[0]),
                    "{language}:\n{shown}"
                );
            }
        }
    }

    #[test]
    fn looking_at_every_signal_leaves_none_that_was_not_looked_at() {
        let (overview, results) = several_signals();
        let mut app = opened(overview, results.clone(), &named);
        let mut seen = vec![screen(&mut app)];
        for _ in 0..3 {
            seen.push(press_and_read(&mut app, KeyCode::Char('j')));
        }
        for (screen, left) in seen.iter().zip(["3 not", "2 not", "1 not", "all"]) {
            let expected = format!("4 reasons, {left} looked at");
            assert!(screen.contains(&expected), "{screen}");
        }

        // Closing it forgets nothing.
        press(&mut app, KeyCode::Char('q'));
        open(&mut app, results.clone(), &named);
        assert!(screen(&mut app).contains("all looked at"));

        // Another commit has to be looked at again.
        let mut again = results;
        again.details.commit = Some("another".to_owned());
        give_results(&mut app, again);
        answer(&mut app, &named);
        assert!(screen(&mut app).contains("4 reasons, 3 not looked at"));
    }

    #[test]
    fn a_signal_whose_evidence_is_not_shown_was_not_looked_at() {
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app);
        app.open_details();
        app.settle_details();
        give_results(&mut app, results);
        assert!(screen(&mut app).contains("4 reasons, 4 not looked at"));

        let reading = app.wanted().unwrap().reading;
        app.read(Read::Text {
            reading,
            text: Err("git has ended".to_owned()),
        });

        let screen = screen(&mut app);
        assert!(
            screen.contains("Could not read it: git has ended"),
            "{screen}"
        );
        assert!(screen.contains("4 reasons, 4 not looked at"), "{screen}");
    }

    #[test]
    fn a_text_that_arrives_after_another_was_chosen_is_not_shown() {
        let (overview, results) = several_signals();
        let mut app = opened(overview, results, &named);
        let old = app.wanted().unwrap().reading;
        press(&mut app, KeyCode::Char('j'));

        app.read(Read::Text {
            reading: old,
            text: Ok([
                Piece {
                    restarts: false,
                    bytes: b"the late text".to_vec(),
                },
                Piece::default(),
            ]),
        });

        let screen = screen(&mut app);
        assert!(screen.contains("Reading…"), "{screen}");
        assert!(!screen.contains("the late text"), "{screen}");
    }

    #[test]
    fn a_commit_shows_only_what_it_changed() {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let messages = ["Add a", "Change b", "Drop c"];
        let results = changed(results(&overview), &messages, &[("a", Some((1, 0)))]);
        let mut app = opened(overview, results.clone(), &named);
        for message in messages {
            let at = place(&screen(&mut app), message);
            click(&mut app, at);
            answer(&mut app, &named);
            let shown = screen(&mut app);
            for other in messages {
                // In the list, and in the text if it is the chosen one.
                let times = 1 + usize::from(other == message);
                assert_eq!(shown.matches(other).count(), times, "{message}: {shown}");
            }
        }
    }

    #[test]
    fn drawing_a_long_diff_or_log_reads_no_more_than_the_screen_shows() {
        let long = |source: &Source| match source {
            Source::File { .. } => ["+a line of the diff\n".repeat(100_000), String::new()],
            _ => ["a line of the log\n".repeat(100_000), String::new()],
        };
        let (overview, results) = several_signals();
        let mut app = opened(overview, results, &long);
        // Two screens of lines for each drawing and each key.
        let limit = 2 * 2 * 40 * 20;
        for of in ["diff", "log"] {
            app.details
                .as_mut()
                .unwrap()
                .pager()
                .unwrap()
                .doc
                .take_formatted();
            for code in ['l', 'G', 'k', 'g', 'j', 'h'] {
                press(&mut app, KeyCode::Char(code));
                let screen = screen(&mut app);
                assert!(screen.contains(&format!("a line of the {of}")), "{screen}");
                assert!(screen.contains(" of 100000"), "{screen}");
                let pager = app.details.as_mut().unwrap().pager().unwrap();
                let formatted = pager.doc.take_formatted();
                assert!(formatted <= limit, "{of}, {code}: {formatted} bytes");
            }
            press(&mut app, KeyCode::Char('j'));
            press(&mut app, KeyCode::Char('j'));
            answer(&mut app, &long);
        }
    }

    #[test]
    fn escape_sequences_and_bytes_that_are_no_text_leave_the_screen_intact() {
        let overview = Task {
            prompt: Some("\u{1b}[2Jclear \u{202e}it".to_owned()),
            ..task(1, TaskState::Failed, "\u{1b}]0;title\u{7}", 60)
        };
        let results = crate::fixtures::checked(
            results(&overview),
            "test",
            1,
            nook_core::config::OnFail::Fail,
        );
        let mut app = opened(overview, results, &|_| [String::new(), String::new()]);
        let before = screen(&mut app);
        let reading = app.wanted().unwrap().reading;
        let bytes = b"\x1b[31mred\x1b[0m\x1b[2J\x1b[1;1H\r\xff\xfe\x00\tafter\x07\n".to_vec();
        app.read(Read::Text {
            reading,
            text: Ok([
                Piece {
                    restarts: false,
                    bytes,
                },
                Piece::default(),
            ]),
        });

        let after = screen(&mut app);
        assert!(after.contains("red"), "{after}");
        assert!(after.contains("after"), "{after}");
        assert!(!after.chars().any(|char| char.is_control() && char != '\n'));
        // Only the rows of the text are others than before.
        let others = before.lines().zip(after.lines()).filter(|(a, b)| a != b);
        assert!(others.count() <= 2, "{after}");
    }

    #[test]
    fn a_binary_file_a_deleted_file_and_no_change_at_all_are_said_in_words() {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let files = [("logo.png", None), ("old.rs", Some((0, 9)))];
        let with_files = changed(results(&overview), &["Change them"], &files);
        let read = |source: &Source| {
            let Source::File { path, .. } = source else {
                return named(source);
            };
            let what = match &**path {
                "logo.png" => "Binary files a/logo.png and b/logo.png differ",
                _ => "deleted file mode 100644\n@@ -1,9 +0,0 @@\n-fn old() {}",
            };
            [format!("file {path}\n{what}\n"), String::new()]
        };
        let mut app = opened(overview.clone(), with_files, &read);
        press(&mut app, KeyCode::Char('G'));
        for (name, count, text) in [
            ("logo.png", "binary", "Binary files"),
            ("old.rs", "+0 -9", "deleted file mode"),
        ] {
            let at = place(&screen(&mut app), name);
            click(&mut app, at);
            answer(&mut app, &read);
            let screen = screen(&mut app);
            assert!(screen.contains(count), "{screen}");
            assert!(screen.contains(text), "{screen}");
        }

        let nothing = changed(results(&overview), &[], &[]);
        let mut app = opened(overview, nothing, &named);
        let screen = screen(&mut app);
        assert!(screen.contains("changes  none"), "{screen}");
        assert!(screen.contains("commits  none"), "{screen}");
    }

    #[test]
    fn a_signal_without_evidence_shows_what_it_says() {
        let overview = task(1, TaskState::NeedsReview, "nothing changed", 60);
        let mut results = results(&overview);
        let gone = Subject::Check {
            name: "gone".to_owned(),
        };
        results.details.signals = vec![
            signal(SignalKind::NothingChanged, None, "The task changed nothing"),
            signal(SignalKind::GateNotPassed, Some(gone), "gone: exit code 1"),
        ];
        let mut app = opened(overview, results, &named);

        assert!(screen(&mut app).contains("The task changed nothing"));
        press(&mut app, KeyCode::Char('j'));
        assert!(screen(&mut app).contains("gone: exit code 1"));
    }

    #[test]
    fn a_conversation_goes_on_with_the_gates_until_it_waits_for_the_user() {
        let mut overview = waits_for_the_user(1);
        overview.activity = None;
        let mut app = opened(overview.clone(), results(&overview), &named);
        let talks = screen(&mut app);
        assert!(talks.contains("talking with you"), "{talks}");
        assert!(talks.contains("next: the gates"), "{talks}");

        act(&mut app, 1, 240, true);
        let waits = screen(&mut app);
        assert!(waits.contains("waits for you  quiet 4m"), "{waits}");
        assert!(waits.contains("i goes on talking"), "{waits}");
    }

    #[test]
    fn a_log_is_followed_while_its_step_runs_until_the_user_scrolls_up() {
        let overview = task(1, TaskState::Running, "setup finished", 60);
        let running = |ended| {
            let mut results = results(&overview);
            results.details.logs = vec![log("setup", "setup", true), log("agent", "agent", ended)];
            results
        };
        let lines = |from: u32, to: u32| {
            let lines = (from..to).map(|number| format!("line {number}.\n"));
            [lines.collect::<String>(), String::new()]
        };
        let mut app = opened(overview.clone(), running(false), &|_| lines(0, 100));
        assert!(app.wanted().unwrap().grows);
        assert!(screen(&mut app).contains("line 99."));

        answer(&mut app, &|_| lines(100, 200));
        assert!(screen(&mut app).contains("line 199."));

        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Char('k'));
        let before = screen(&mut app);
        answer(&mut app, &|_| lines(200, 300));
        let after = screen(&mut app);
        assert!(before.contains("line 198.") && !before.contains("line 199."));
        assert!(after.contains("line 198.") && !after.contains("line 199."));

        // The end of the step changes what is wanted, but not the place.
        let reading = app.wanted().unwrap().reading;
        let ended: TaskDetails = running(true).details;
        give_results(
            &mut app,
            Results {
                details: ended,
                commits: Ok(Vec::new()),
                running_gate: None,
            },
        );
        press(&mut app, KeyCode::Char('h'));
        let wanted = app.wanted().unwrap();
        assert!(!wanted.grows || wanted.reading != reading);
    }

    #[test]
    fn after_a_retry_the_logs_of_the_agent_say_which_run_they_are_of() {
        let (overview, mut results) = several_signals();
        results.details.runs = 2;
        results.details.logs.push(StepLog {
            run: 2,
            ..log("run-2/agent", "agent", true)
        });

        let mut app = opened(overview, results, &named);

        assert!(screen(&mut app).contains("agent  run 2"));
    }

    #[test]
    fn the_teardown_is_among_the_logs_and_is_no_gate() {
        let overview = task(1, TaskState::Error, "the agent did not start", 60);
        let mut results = results(&overview);
        results.details.checks.clear();
        results.details.logs = vec![log("teardown", "teardown", false)];

        let shown = screen(&mut opened(overview, results, &named));

        let (_, logs) = place(&shown, "logs");
        let (_, teardown) = place(&shown, "teardown");
        assert!(logs < teardown, "{shown}");
        assert_eq!(shown.matches("teardown").count(), 1, "{shown}");
    }

    #[test]
    fn the_log_of_a_step_has_its_name_as_heading_and_a_mark_until_the_step_ended() {
        let overview = task(1, TaskState::Running, "setup finished", 60);
        let mut results = results(&overview);
        results.details.runs = 2;
        results.details.logs = vec![
            log("agent", "agent", true),
            StepLog {
                run: 2,
                ..log("run-2/setup", "setup", true)
            },
            StepLog {
                run: 2,
                ..log("run-2/agent", "agent", false)
            },
        ];
        let mut app = opened(overview, results, &named);

        // The `▸` of a row says that it is chosen, the mark after it that the step runs.
        let running = screen(&mut app);
        assert!(running.contains("▸ ⠋ agent  run 2 "), "{running}");
        assert!(running.contains(" log of agent  run 2, "), "{running}");

        let ended = press_and_read(&mut app, KeyCode::Char('k'));
        assert!(ended.contains("▸ setup  run 2 "), "{ended}");
        assert!(!ended.contains("▸ ⠋"), "{ended}");
        assert!(ended.contains("  ⠋ agent  run 2 "), "{ended}");
        assert!(ended.contains(" log of setup  run 2, "), "{ended}");

        let first = press_and_read(&mut app, KeyCode::Char('k'));
        assert!(first.contains("▸ agent   "), "{first}");
        assert!(!first.contains("▸ ⠋"), "{first}");
        assert!(first.contains(" log of agent, "), "{first}");
    }

    #[test]
    fn after_a_recheck_the_signal_shows_the_log_of_the_last_run() {
        let (overview, first) = several_signals();
        let mut again = first.clone();
        again.details.runs = 2;
        for check in first.details.checks {
            let step = format!("run-2/{}", check.step);
            again.details.logs.push(StepLog {
                run: 2,
                ..log(&step, &check.result.name, true)
            });
            again.details.checks.push(CheckReport {
                step,
                run: 2,
                ..check
            });
        }
        let lint = Subject::Check {
            name: "lint".to_owned(),
        };
        again.details.signals = vec![signal(
            SignalKind::ResultChanged,
            Some(lint),
            "lint: passed before, exit code 1 now",
        )];
        let mut app = opened(overview, again, &named);

        let shown = screen(&mut app);
        assert!(shown.contains("/logs/run-2/check-2.stdout"), "{shown}");
        let (_, last) = place(&shown, "gates  run 2 of 2");
        let (_, earlier) = place(&shown, "gates  run 1 of 2");
        assert!(last < earlier, "{shown}");
    }

    /// The marks and the names of the gates in the list, from the top to the bottom.
    fn listed<'a>(shown: &str, gates: &[&'a str]) -> Vec<&'a str> {
        let mut found: Vec<_> = { gates.iter() }
            .filter(|gate| shown.contains(**gate))
            .map(|gate| (place(shown, gate).1, *gate))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, gate)| gate).collect()
    }

    #[test]
    fn a_gate_that_has_not_run_yet_is_listed_and_keeps_the_choice_when_it_starts() {
        let (overview, results) = third_gate_runs();
        let mut app = opened(overview, results.clone(), &named);
        let shown = screen(&mut app);
        let gates = ["✓ format", "✓ lint", "⠋ test", "· mutants"];
        assert_eq!(listed(&shown, &gates), gates, "{shown}");
        assert!(!shown.contains("did not run"), "{shown}");

        press(&mut app, KeyCode::Char('j'));
        let shown = screen(&mut app);
        assert!(shown.contains("▸ · mutants"), "{shown}");
        assert!(shown.contains("It has not run yet."), "{shown}");

        // Now it runs, and its log is shown.
        put(&mut app, verifying(19, (4, 4, "mutants"), 1));
        let mut results = checked(results, "test", 0, OnFail::Fail);
        results.details.logs.retain(|log| log.step != "check-3");
        results.details.logs.push(log("check-3", "test", true));
        results.details.logs.push(log("check-4", "mutants", false));
        let results = unfinished(results, &[("mutants", UnfinishedState::Running)]);
        give_results(&mut app, results);
        answer(&mut app, &named);
        let shown = screen(&mut app);
        assert!(shown.contains("/logs/check-4.stdout"), "{shown}");
        assert!(!shown.contains("It has not run yet."), "{shown}");
        assert!(!shown.contains("· mutants"), "{shown}");
    }

    #[test]
    fn a_gate_that_did_not_run_says_so_in_the_list_and_when_it_is_chosen() {
        let (overview, results) = second_gate_failed();
        let mut app = opened(overview, results, &named);
        let shown = screen(&mut app);
        let gates = ["✓ format", "✗ lint", "- mutants", "- coverage"];
        assert_eq!(listed(&shown, &gates), gates, "{shown}");
        for gate in ["- mutants", "- coverage"] {
            let row = shown.lines().find(|row| row.contains(gate)).unwrap();
            assert!(row.contains("  did not run"), "{row}");
        }

        click(&mut app, place(&shown, "- mutants"));
        let shown = screen(&mut app);
        assert!(shown.contains("It did not run."), "{shown}");
        assert!(!shown.contains("It has not run yet."), "{shown}");
    }

    #[test]
    fn the_gates_that_have_not_run_are_listed_with_those_of_their_run() {
        let (mut overview, mut results) = second_gate_failed();
        overview.state = TaskState::Verifying;
        results.details.task.state = TaskState::Verifying;
        let old = results.details.unfinished_checks.clone();
        results.details.runs = 2;
        let mut results = unfinished(results, &[("fresh", UnfinishedState::ToCome)]);
        results.details.unfinished_checks.extend(old);
        let mut app = opened(overview, results, &named);

        let shown = screen(&mut app);

        let rows = [
            "gates  run 2 of 2",
            "· fresh",
            "gates  run 1 of 2",
            "✗ lint",
            "- mutants",
        ];
        assert_eq!(listed(&shown, &rows), rows, "{shown}");
        assert_eq!(shown.matches("- mutants").count(), 1, "{shown}");
        assert_eq!(shown.matches("· fresh").count(), 1, "{shown}");
    }

    #[test]
    fn the_signals_of_another_run_have_to_be_looked_at_again() {
        let (overview, mut results) = several_signals();
        let mut app = opened(overview, results.clone(), &named);
        press_and_read(&mut app, KeyCode::Char('j'));
        assert!(screen(&mut app).contains("2 not looked at"));

        results.details.runs = 2;
        give_results(&mut app, results);

        assert!(screen(&mut app).contains("3 not looked at"));
    }

    #[test]
    fn q_goes_one_step_back_and_the_cross_and_a_click_outside_close() {
        let (overview, results) = several_signals();
        let mut app = opened(overview, results.clone(), &named);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.details.as_ref().unwrap().pane, Pane::Text);
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.details.as_ref().unwrap().pane, Pane::List);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.details.is_none());
        assert_eq!(app.bottom, crate::app::Bottom::Keys);

        for size in [(80, 24), SIZE] {
            for at in [None, Some((0, 5))] {
                open(&mut app, results.clone(), &named);
                let shown = text(&render(&mut app, size.0, size.1));
                click(&mut app, at.unwrap_or_else(|| place(&shown, "✕")));
                assert!(app.details.is_none(), "{size:?} {at:?}");
            }
        }
    }

    #[test]
    fn a_click_on_the_chosen_card_opens_it_and_the_wheel_moves_what_it_is_over() {
        let (overview, results) = several_signals();
        let long = |_: &Source| ["a line\n".repeat(500), String::new()];
        let mut app = app(Scheme::Plain, vec![overview]);
        let at = place(&screen(&mut app), "? 18");
        click(&mut app, at);
        assert!(app.details.is_some());
        give_results(&mut app, results);
        answer(&mut app, &long);

        let shown = screen(&mut app);
        mouse(
            &mut app,
            MouseEventKind::ScrollDown,
            place(&shown, "a line"),
        );
        let scrolled = screen(&mut app);
        assert!(scrolled.contains(" 4-"), "{scrolled}");
        mouse(
            &mut app,
            MouseEventKind::ScrollDown,
            place(&shown, "why it needs you"),
        );
        answer(&mut app, &long);
        assert!(screen(&mut app).contains("2 not looked at"));
    }

    #[test]
    fn tab_opens_the_next_task_that_needs_the_user() {
        let (overview, results) = several_signals();
        let other = task(3, TaskState::Failed, "test: exit code 1", 60);
        let mut app = app(Scheme::Plain, vec![overview.clone(), other.clone()]);
        screen(&mut app);
        app.spaces.shown_mut().select(overview.id);
        open(&mut app, results, &named);

        press(&mut app, KeyCode::Tab);

        assert_eq!(app.details.as_ref().unwrap().task, other.id);
        assert_eq!(app.wanted().unwrap().task, other.id);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.wanted().unwrap().task, overview.id);
    }

    #[test]
    fn the_end_of_a_long_file_name_can_be_read_on_a_small_screen() {
        let path = format!("{}the_name_at_the_end.rs", "a_long_directory/".repeat(8));
        let overview = task(1, TaskState::NeedsReview, "protected", 60);
        let mut results = changed(results(&overview), &["One"], &[(&path, Some((1, 1)))]);
        let subject = Some(crate::fixtures::file(&path));
        results.details.signals = vec![signal(
            SignalKind::ProtectedFileChanged,
            subject,
            "Protected",
        )];
        let mut app = opened(overview, results, &named);

        for at_the_end in [false, true] {
            if at_the_end {
                press(&mut app, KeyCode::Char('G'));
                press(&mut app, KeyCode::Char('k'));
                press(&mut app, KeyCode::Char('k'));
                answer(&mut app, &named);
            }
            let screen = text(&render(&mut app, 80, 24));
            let times = screen.matches("the_name_at_the_end.rs").count();
            assert!(times >= 2, "in the list and over the text:\n{screen}");
        }
        press(&mut app, KeyCode::Char('a'));
        let screen = text(&render(&mut app, 80, 24));
        assert!(screen.contains("the_name_at_the_end.rs"), "{screen}");
        assert!(screen.contains("Approve task 1?"), "{screen}");
    }

    #[test]
    fn a_long_note_fills_its_row_in_the_list_and_does_not_leave_it() {
        let (overview, mut results) = with_a_note();
        results.details.signals[0].detail = format!("{NOTE_LEFT}{}", "x".repeat(200));
        let mut app = opened(overview, results, &named);
        for (width, height) in [(120, 34), (80, 24)] {
            let screen = text(&render(&mut app, width, height));
            assert!(screen.contains("xxx… │"), "{screen}");
        }
    }

    /// The line on which the task stands has no room for what the user can do.
    #[test]
    fn a_decision_hides_why_a_task_stopped_only_if_that_is_the_decision() {
        for (reason, is_shown) in [("too slow", false), ("remove the variable", true)] {
            let overview = task(1, TaskState::Failed, reason, 60);
            let mut results = results(&overview);
            results.details.decision = Some(Decision {
                by: Decider::User,
                commit: "c0de".to_owned(),
                verdict: Verdict::Rejected {
                    reason: "too slow".to_owned(),
                },
            });
            let app = opened(overview.clone(), results, &named);
            let details = app.details.as_ref().unwrap();
            let mut texts = details.items().filter_map(|item| match &item.show {
                Show::Text(text) if item.id == ItemId::Reason => Some(text),
                _ => None,
            });
            let reason = is_shown.then_some(&overview.reason);
            assert_eq!(texts.next(), reason);
        }
    }

    #[test]
    fn a_long_reason_of_a_decision_shows_its_end_in_the_list() {
        let overview = task(1, TaskState::Failed, "rejected by you", 60);
        let mut results = results(&overview);
        results.details.decision = Some(Decision {
            by: Decider::User,
            commit: "c0de".to_owned(),
            verdict: Verdict::Rejected {
                reason: format!("{}the end of the reason", "a word ".repeat(40)),
            },
        });
        let mut app = opened(overview, results, &named);
        for (width, height) in [(120, 34), (80, 24)] {
            let screen = text(&render(&mut app, width, height));
            assert!(screen.contains("the end of the reason │"), "{screen}");
        }
    }

    #[test]
    fn a_file_whose_patch_is_empty_says_that_git_shows_no_difference() {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let results = changed(results(&overview), &[], &[("a.rs", Some((0, 0)))]);
        let mut app = opened(overview, results, &named);
        let at = place(&screen(&mut app), "a.rs");
        click(&mut app, at);
        answer(&mut app, &|_| [String::new(), String::new()]);

        let shown = screen(&mut app);

        assert!(shown.contains("Git shows no difference."), "{shown}");
    }

    #[test]
    fn a_long_name_of_an_agent_leaves_room_for_what_was_asked() {
        let overview = Task {
            prompt: Some("Make the login work again after the session has ended".to_owned()),
            ..task(1, TaskState::Running, "setup finished", 60)
        };
        let mut results = results(&overview);
        results.details.agent = Some("claude-with-the-long-name".to_owned());
        let mut app = opened(overview, results, &named);

        for (columns, rows) in [(120, 40), (80, 24)] {
            let shown = text(&render(&mut app, columns, rows));
            let mut parts = shown.split(['│', '\n']);
            let row = parts.find_map(|part| part.trim().strip_prefix("▸ "));
            let row = row.unwrap_or_else(|| panic!("nothing is chosen on:\n{shown}"));
            let (asked, agent) = row
                .split_once("…  ")
                .unwrap_or_else(|| panic!("what was asked is not cut in {row:?}:\n{shown}"));

            assert!(asked.starts_with("Make the login work"), "{shown}");
            assert!(agent.starts_with("claude-with-"), "{shown}");
            assert!(agent.ends_with('…'), "{shown}");
            let (used, room) = (crate::text::width(agent), crate::text::width(row));
            assert!(used <= room / 3, "{used} of {room} columns:\n{shown}");
        }
    }

    #[test]
    fn slash_finds_in_the_text_and_n_and_shift_n_go_on_from_either_part() {
        let overview = task(1, TaskState::Running, "setup finished", 60);
        let mut running = results(&overview);
        running.details.logs = vec![log("agent", "agent", false)];
        let read = |_: &Source| {
            let lines = (0..200).map(|line| format!("line {line}.\n"));
            [lines.collect::<String>(), String::new()]
        };
        for pane in ['h', 'l'] {
            let mut app = opened(overview.clone(), running.clone(), &read);
            press(&mut app, KeyCode::Char(pane));
            let before = screen(&mut app);
            press(&mut app, KeyCode::Char('N'));
            assert_eq!(screen(&mut app), before, "nothing was looked for yet");

            let find = |app: &mut App, text: &str| {
                press(app, KeyCode::Char('/'));
                app.event(Event::Paste(text.to_owned()));
                press(app, KeyCode::Enter);
                screen(app)
            };
            // The end of the log is in view, so the search goes round.
            let mut shown = find(&mut app, "LINE 15");
            for (key, line) in [
                ('n', 15),
                ('n', 150),
                ('n', 151),
                ('N', 152),
                ('N', 151),
                ('N', 150),
                ('N', 15),
                ('n', 159),
                ('n', 15),
            ] {
                assert!(shown.contains(&format!("▸line {line}.")), "{line}: {shown}");
                press(&mut app, KeyCode::Char(key));
                shown = screen(&mut app);
            }

            let nothing = find(&mut app, "not there");
            assert!(nothing.contains("This text does not have it."), "{nothing}");
        }
    }

    #[test]
    fn the_new_keys_do_nothing_in_the_details_before_anything_was_read() {
        let overview = task(1, TaskState::Running, "setup finished", 60);
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app);
        press(&mut app, KeyCode::Enter);

        for key in ['g', 'G', 'N'] {
            press(&mut app, KeyCode::Char(key));
            assert!(screen(&mut app).contains("Reading the results"));
        }
        press(&mut app, KeyCode::Char('/'));
        app.event(Event::Paste("a".to_owned()));
        press(&mut app, KeyCode::Enter);
        assert!(screen(&mut app).contains("Reading the results"));
    }

    /// The details of the only task, which passed and has the pull request 40.
    fn of_pull_request(overview: Task) -> App {
        let files = [("src/mailer.rs", Some((12, 5)))];
        let results = changed(results(&overview), &["Use the new logger"], &files);
        opened(overview, results, &named)
    }

    /// The row with the steps and the one with the state, without the frame.
    fn header(app: &mut App) -> [String; 2] {
        let screen = screen(app);
        let top = usize::from(app.hits.window().0.y);
        let row = |at: usize| {
            let line = screen.lines().nth(top + at).unwrap();
            line.split('┃').nth(1).unwrap().trim().to_owned()
        };
        [row(1), row(2)]
    }

    #[test]
    fn the_details_of_a_failed_task_say_what_became_of_its_retries() {
        let status = |overview: Task| {
            let mut app = of_pull_request(overview.clone());
            screen(&mut app);
            let details = app.details.as_ref().unwrap();
            let looked = &app.spaces.shown().looked;
            let status = super::Status::of(&overview, details, looked, here());
            (status.more, status.next)
        };
        let by_itself = "next: the agent, by itself";
        let failed = "test: exit code 1";
        let (more, next) = status(failed_with_retries(0, None));
        assert_eq!(more, format!("{failed} · retry in 40s"));
        assert_eq!(next, by_itself);
        let (more, next) = status(failed_with_retries(1, None));
        assert_eq!(more, format!("{failed} · retry in 1m · retries: 1 of 2"));
        assert_eq!(next, by_itself);
        let (more, next) = status(failed_with_retries(0, Some("test")));
        let why = "0 of 2, no more because \"test\" failed twice in a row";
        assert_eq!(more, format!("{failed} · retries: {why}"));
        assert_ne!(next, by_itself);
        let (more, _) = status(Task {
            state: TaskState::Error,
            ..failed_with_retries(2, None)
        });
        assert_eq!(more, format!("{failed} · retries: 2 of 2"));
        let (more, _) = status(Task {
            state: TaskState::Queued,
            ..failed_with_retries(2, None)
        });
        assert_eq!(more, failed);
    }

    #[test]
    fn of_a_conversation_and_of_an_agent_that_waits_only_how_long_it_is_quiet_is_said() {
        for (interactive, waits_for_user, more) in [
            (true, false, "quiet 4m"),
            (false, true, "quiet 4m"),
            (false, false, "the agent works · quiet 4m"),
        ] {
            let mut overview = task(1, TaskState::Running, "ready", 600);
            overview.interactive = interactive;
            overview.activity = Some(Activity {
                last_output: Some(now() - Duration::from_mins(4)),
                last_operation: None,
                waits_for_user,
            });
            let mut app = of_pull_request(overview.clone());
            screen(&mut app);
            let details = app.details.as_ref().unwrap();
            let looked = &app.spaces.shown().looked;
            let status = super::Status::of(&overview, details, looked, here());
            assert_eq!(status.more, more, "{interactive} {waits_for_user}");
        }
    }

    #[test]
    fn the_details_say_why_nook_began_a_run_or_its_checks_by_itself() {
        let overview = failed_with_retries(0, None);
        let mut results = changed(results(&overview), &[], &[]);
        results.details.began_again = vec!["resumed".to_owned(), "checked again".to_owned()];
        let mut app = opened(overview, results, &named);
        let [_, state] = header(&mut app);
        assert!(state.contains(" · resumed · checked again"), "{state}");
    }

    #[test]
    fn the_state_line_of_a_pull_request_that_needs_the_user_says_what_comes_next() {
        use PullRequestCheckOutcome::{CutOff, Failed, Running};
        use ReviewVerdict::ChangesRequested;
        let waits = "✓ agent ─ ✓ gates ─ - you ─ ? PR";
        let merged_but_open = in_state(github(), PullRequestState::Merged);
        let ahead = |status| Task {
            commit: Some("1a7e".to_owned()),
            ..with_status(1, status, 60)
        };
        let cases = [
            (
                with_status(
                    1,
                    with_review(github(), "mika", ChangesRequested, false),
                    60,
                ),
                "? undecided  PR #40 changes requested",
                "fix gives the review to the agent",
            ),
            (
                with_status(1, with_check(github(), "test", Failed), 60),
                "? undecided  PR #40 CI failed: test",
                "fix gives the log to the agent",
            ),
            (
                // It is of another app.
                with_status(1, with_check(github(), "test", CutOff), 60),
                "? undecided  PR #40 CI cut off, no result: test",
                "O opens GitHub, to run it again",
            ),
            (
                with_status(1, cut_off_on_github(1), 60),
                "? undecided  PR #40 CI cut off, no result: Try mutants (9)",
                "c runs the checks again",
            ),
            (
                with_status(1, cut_off_on_github(2), 60),
                "? undecided  PR #40 CI cut off 2 times, maybe by the code: Try mutants (9)",
                "fix gives the log to the agent",
            ),
            (
                with_status(1, conflicting(github(), None), 60),
                "? undecided  PR #40 conflicts with main",
                "fix lets the agent merge main",
            ),
            (
                with_status(1, in_state(github(), PullRequestState::Closed), 60),
                "? undecided  PR #40 was closed without a merge",
                "fix does it another way, D drops it",
            ),
            (
                with_status(1, merged_but_open.clone(), 60),
                "? undecided  PR #40 was merged, but the task is open",
                "D drops it",
            ),
            (
                ahead(merged_but_open),
                "? undecided  PR #40 was merged, but the task is open",
                "p opens another pull request, D drops it",
            ),
        ];
        for (overview, state, next) in cases {
            let mut app = of_pull_request(overview);

            let [steps, status] = header(&mut app);

            assert!(status.starts_with(state), "{status:?} is not {state:?}");
            assert!(
                steps.ends_with(next),
                "{steps:?} does not end with {next:?}"
            );
            let steps = steps.split("  ").next().unwrap();
            if state.starts_with('?') {
                assert_eq!(steps, waits);
            }
        }
        let mut app = of_pull_request(with_status(1, with_check(github(), "lint", Running), 60));
        let [steps, status] = header(&mut app);
        assert!(
            status.starts_with("✓ ready  PR #40 ▸ checks run"),
            "{status}"
        );
        assert!(
            steps.starts_with("✓ agent ─ ✓ gates ─ - you ─ ▸ PR "),
            "{steps}"
        );
        assert!(steps.ends_with("  it cannot be merged yet"), "{steps}");

        let mut app = of_pull_request(with_status(1, github(), 60));
        let [steps, status] = header(&mut app);
        assert!(
            status.starts_with("✓ ready  PR #40 ✓ ready to merge"),
            "{status}"
        );
        assert!(steps.ends_with("  m merges it"), "{steps}");

        let mut app = of_pull_request(with_status(1, other_commits(), 60));
        let [steps, status] = header(&mut app);
        let state = "✓ ready  PR #40 has other commits, ✓ checks passed";
        assert!(status.starts_with(state), "{status}");
        let next = "  O opens GitHub, to merge it there";
        assert!(steps.ends_with(next), "{steps}");
    }

    #[test]
    fn the_text_of_a_pull_request_with_other_commits_says_what_to_do_and_what_github_says() {
        let mut app = of_pull_request(with_status(1, other_commits(), 60));
        let shown = screen(&mut app);
        for text in [
            "other commits     no gate checked them, so merge it on GitHub",
            "checks on GitHub  ✓ test",
            "review            approved by mika",
        ] {
            assert!(shown.contains(text), "{text:?} is not on\n{shown}");
        }

        let failed = with_check(other_commits(), "lint", PullRequestCheckOutcome::Failed);
        let mut app = of_pull_request(with_status(1, failed, 60));
        let shown = screen(&mut app);
        let row = |line: &&str| line.contains("other commits     no gate checked them");
        let row = shown.lines().find(row).expect(&shown);
        assert!(!row.contains("merge it"), "{row}");
    }

    #[test]
    fn the_state_line_of_a_merged_task_says_merged() {
        let overview = Task {
            previous_state: Some(TaskState::Passed),
            pull_request: Some(crate::fixtures::pull_request(9)),
            ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
        };
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut app);
        press(&mut app, KeyCode::Char('v'));
        press(&mut app, KeyCode::Enter);
        give_results(&mut app, results(&overview));

        let [steps, status] = header(&mut app);

        assert!(
            steps.starts_with("✓ agent ─ ✓ gates ─ - you ─ ✓ PR"),
            "{steps}"
        );
        assert!(status.starts_with("✓ merged  PR #38"), "{status}");
    }

    #[test]
    fn the_pull_request_is_the_first_choice_and_says_its_problem_in_the_heading() {
        for (status, heading) in [
            (mika_asks_for_changes(), "pull request  changes requested"),
            (test_fails_on_github(), "pull request  check failed"),
            (conflicting(github(), None), "pull request  conflict"),
            (
                in_state(github(), PullRequestState::Closed),
                "pull request  closed",
            ),
            (
                in_state(github(), PullRequestState::Merged),
                "pull request  merged",
            ),
            (github(), "pull request"),
        ] {
            let mut app = of_pull_request(with_status(1, status, 60));

            let screen = screen(&mut app);

            let line = screen.lines().find(|line| line.contains(heading));
            assert!(
                line.is_some_and(|line| !line.contains("pull request  ") || heading.contains("  ")),
                "{screen}"
            );
            assert!(screen.contains("▸ #40 Task number 1"), "{screen}");
            assert!(screen.contains("╭─ pull request #40 ─"), "{screen}");
        }
    }

    #[test]
    fn why_a_task_was_not_pushed_is_the_first_choice() {
        for (overview, heading) in [
            (
                task(1, TaskState::Passed, "recorded", 60),
                "no pull request",
            ),
            (with_status(1, github(), 60), "not pushed"),
        ] {
            let overview = Task {
                commit: Some("1a7e".to_owned()),
                push_failed: Some(PushFailed {
                    commit: "1a7e".to_owned(),
                    detail: "the remote said no".to_owned(),
                    in_update: false,
                }),
                ..overview
            };
            let mut app = of_pull_request(overview);

            let [steps, _] = header(&mut app);
            let screen = screen(&mut app);

            assert!(steps.ends_with("p tries again"), "{steps}");
            assert!(screen.contains("▸ the remote said no"), "{screen}");
            assert!(screen.contains(&format!("╭─ {heading} ─")), "{screen}");
        }
    }

    #[test]
    fn an_issue_that_changed_is_shown() {
        for lost_label in [true, false] {
            let overview = Task {
                issue: Some(crate::fixtures::issue(47)),
                issue_change: IssueChange {
                    lost_label,
                    ..IssueChange::default()
                },
                ..task(1, TaskState::Passed, "recorded", 60)
            };
            let mut app = of_pull_request(overview);
            let shown = screen(&mut app);
            for text in ["the issue changed", "it lost the label"] {
                assert_eq!(shown.contains(text), lost_label, "{text:?}\n{shown}");
            }

            // It comes after what was asked, and its text is beside the list.
            press(&mut app, KeyCode::Char('g'));
            press(&mut app, KeyCode::Char('j'));
            let chosen = screen(&mut app);
            let is_beside = chosen.contains("╭─ the issue changed ─");
            assert_eq!(is_beside, lost_label, "{chosen}");
        }
    }

    #[test]
    fn an_issue_that_could_not_be_written_to_is_shown() {
        for has_failed in [true, false] {
            let overview = Task {
                issue: Some(crate::fixtures::issue(47)),
                ..task(1, TaskState::Passed, "recorded", 60)
            };
            let mut results = results(&overview);
            results.details.issue_write_failed = has_failed.then(|| "it is locked".to_owned());
            let mut app = opened(overview, results, &named);

            press(&mut app, KeyCode::Char('g'));
            press(&mut app, KeyCode::Char('j'));
            let shown = screen(&mut app);

            for text in ["▸ it is locked", "╭─ the issue does not have this state ─"] {
                assert_eq!(shown.contains(text), has_failed, "{text:?}\n{shown}");
            }
        }
    }

    #[test]
    fn a_check_that_was_cut_off_is_told_from_a_failed_one() {
        let status = with_check(github(), "macos", PullRequestCheckOutcome::CutOff);
        let mut app = of_pull_request(with_status(1, status, 60));
        let shown = screen(&mut app);

        for text in [
            "check cut off, nook/1 into main",
            "checks on GitHub  ○ macos cut off, no result",
        ] {
            assert!(shown.contains(text), "{text:?} is not on\n{shown}");
        }
    }

    #[test]
    fn the_text_of_a_pull_request_has_the_state_the_checks_the_review_and_every_comment() {
        use PullRequestCheckOutcome::{Failed, Passed, Running, RunningAgain};
        use ReviewVerdict::{Approved, ChangesRequested};
        let status = with_check(github(), "build", Passed);
        let status = with_check(with_check(status, "test", Failed), "lint", Running);
        let status = with_check(status, "docs", RunningAgain);
        let mut overview = with_status(1, with_log(status, "test"), 60);
        overview.issue = Some(crate::fixtures::issue(47));
        let mut app = of_pull_request(overview);
        let shown = screen(&mut app);

        for text in [
            "Task number 1",
            "check failed, nook/1 into main, 1 commit",
            "closes issue #47",
            "checks on GitHub  ✓ build  ✗ test  ▸ lint  ▸ docs runs again",
            "log of test  /logs/pull-request/test.log",
            "review            none yet",
        ] {
            assert!(shown.contains(text), "{text:?} is not on\n{shown}");
        }

        let status = with_review(github(), "mika", ChangesRequested, true);
        let status = with_review(status, "lee", Approved, false);
        let status = with_comment(status, "lee", None, "Looks right.\n\nShip it.");
        let status = with_comment(status, "mika", Some(("src/a.rs", 3)), "A line.");
        let status = with_comment(status, "mika", Some(("src/b.rs", 4)), "Another.");
        let mut status = conflicting(status, Some(&["src/a.rs"]));
        status.has_more = true;
        let mut app = of_pull_request(with_status(1, status, 60));
        let shown = text(&render(&mut app, 200, 40));

        for text in [
            "conflict, nook/1 into main",
            "checks on GitHub  none",
            "review            changes requested by mika, before the last push; approved by lee",
            "conflicts with main in",
            "  src/a.rs",
            "lee\n",
            "  Looks right.",
            "  Ship it.",
            "mika  src/a.rs:3",
            "  A line.",
            "mika  src/b.rs:4",
            "GitHub has more checks, reviews, or comments than are shown here.",
        ] {
            assert!(
                shown
                    .lines()
                    .any(|line| line.contains(text.trim_end_matches('\n'))),
                "{text:?} is not on\n{shown}"
            );
        }
        let unknown = conflicting(github(), None);
        let mut app = of_pull_request(with_status(1, unknown, 60));
        let shown = screen(&mut app);
        assert!(
            shown.contains("conflicts with main, but Nook could not find the files"),
            "{shown}"
        );
    }

    #[test]
    fn a_pull_request_that_github_was_not_asked_about_says_so() {
        let overview = Task {
            pull_request: Some(crate::fixtures::pull_request(1)),
            ..task(1, TaskState::Passed, "every check passed", 60)
        };
        let mut app = of_pull_request(overview);

        let shown = screen(&mut app);

        assert!(shown.contains("GitHub was not asked yet"), "{shown}");
        assert!(shown.contains("✓ ready  PR #40"), "{shown}");
    }

    #[test]
    fn when_github_does_not_answer_the_details_say_since_when() {
        let overview = with_status(1, mika_asks_for_changes(), 60);
        let mut app = of_pull_request(overview);
        lose_github(&mut app, 1, 12 * 60 + 5);
        let fresh = results(
            app.spaces
                .shown()
                .live
                .task(TaskId::new(1).unwrap())
                .unwrap(),
        );
        give_results(&mut app, fresh);

        let shown = screen(&mut app);

        assert!(
            shown.contains("GitHub does not answer since 12m: gh: could not resolve host"),
            "{shown}"
        );
        assert!(
            shown.contains("PR #40 changes requested, as of 12m ago"),
            "{shown}"
        );
    }

    #[test]
    fn text_from_github_cannot_change_the_screen() {
        let evil =
            "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{7f}\u{9b}31m";
        let status = with_check(github(), evil, PullRequestCheckOutcome::Failed);
        let status = with_log(status, evil);
        let status = with_review(status, evil, ReviewVerdict::ChangesRequested, false);
        let status = with_comment(status, evil, Some((evil, 1)), evil);
        let mut status = conflicting(status, Some(&[evil]));
        status.base = evil.to_owned();
        let mut overview = with_status(1, status, 60);
        overview.pull_request.as_mut().unwrap().title = evil.to_owned();
        overview.issue = Some(crate::fixtures::issue(47));
        for size in [(132, 40), (80, 24), (60, 20)] {
            let mut app = of_pull_request(overview.clone());
            lose_github(&mut app, 1, 90);
            let results = results(
                app.spaces
                    .shown()
                    .live
                    .task(TaskId::new(1).unwrap())
                    .unwrap(),
            );
            give_results(&mut app, results);
            for key in [None, Some('l'), Some('o')] {
                if let Some(key) = key {
                    press(&mut app, KeyCode::Char(key));
                }
                let buffer = render(&mut app, size.0, size.1);
                for cell in &buffer.content {
                    let symbol = cell.symbol();
                    assert!(!symbol.chars().any(controls), "{symbol:?}");
                }
            }
        }
        let shown = {
            let mut app = of_pull_request(overview);
            screen(&mut app)
        };
        // The text is there, escaped.
        assert!(shown.contains("evil\\u{1b}[2J"), "{shown}");
        assert!(shown.contains("\\u{202e}reversed"), "{shown}");
    }

    #[test]
    fn a_new_status_reaches_the_open_details_and_the_choice_and_the_place_stay() {
        let comments = (1..=30).fold(
            with_check(github(), "test", PullRequestCheckOutcome::Passed),
            |status, line| with_comment(status, "mika", None, &format!("Remark {line:02}.")),
        );
        let asks = with_review(
            comments.clone(),
            "mika",
            ReviewVerdict::ChangesRequested,
            false,
        );
        let overview = with_status(1, asks, 60);
        let mut app = of_pull_request(overview);
        // Every key is drawn, as it is in the program.
        let press_drawn = |app: &mut App, key| {
            press(app, KeyCode::Char(key));
            render(app, 100, 30);
        };
        render(&mut app, 100, 30);
        // Something else is chosen and then the pull request again, and then the text
        // is read down.
        press_drawn(&mut app, 'j');
        press_drawn(&mut app, 'k');
        press_drawn(&mut app, 'l');
        for _ in 0..40 {
            press_drawn(&mut app, 'j');
        }
        let before = text(&render(&mut app, 100, 30));
        assert!(before.contains("Remark 12."), "{before}");
        assert!(!before.contains("Remark 01."), "{before}");
        let revision = app.wanted().unwrap().revision;

        // The pull request is approved. The state of the task does not change.
        let approved = with_review(comments, "lee", ReviewVerdict::Approved, false);
        observe(&mut app, 1, approved);

        assert_ne!(app.wanted().unwrap().revision, revision, "it is read again");
        let overview = app
            .spaces
            .shown()
            .live
            .task(TaskId::new(1).unwrap())
            .unwrap();
        assert_eq!(overview.state, TaskState::Passed);
        let fresh = results(overview);
        give_results(&mut app, fresh);

        let after = text(&render(&mut app, 100, 30));
        assert!(
            after.contains("✓ ready  PR #40 ✓ ready to merge"),
            "{after}"
        );
        assert!(after.contains("Remark 12."), "{after}");
        assert!(!after.contains("Remark 01."), "{after}");
        assert!(
            after.contains("▸ #40 Task number 1"),
            "the choice stays\n{after}"
        );
        // The rows below the review are the same, and the text pane has the keys.
        let in_view = |screen: &str| {
            let rows = screen.lines().filter(|line| line.contains("Remark"));
            rows.map(|line| line.split('│').nth(2).unwrap().trim().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(in_view(&before), in_view(&after));
        // The new state is in the text, above the place.
        press_drawn(&mut app, 'g');
        let top = text(&render(&mut app, 100, 30));
        assert!(top.contains("approved by lee"), "{top}");
    }

    #[test]
    fn a_closed_pull_request_offers_another_one_and_an_open_one_a_push() {
        let ahead = |status| Task {
            commit: Some("1a7e".to_owned()),
            ..with_status(1, status, 60)
        };
        let closed = in_state(github(), PullRequestState::Closed);
        for (overview, button) in [
            (with_status(1, closed, 60), "p Open a pull request"),
            (ahead(github()), "p Push to the pull request"),
        ] {
            let mut app = of_pull_request(overview);

            let shown = screen(&mut app);

            assert!(shown.contains(button), "{button:?} is not on\n{shown}");
        }
    }

    #[test]
    fn a_task_behind_a_dropped_one_says_how_to_free_it_and_another_one_what_comes_next() {
        let behind = stuck(2, (1, TaskState::Dropped));
        let waits = Task {
            turn: None,
            ..stuck(2, (1, TaskState::Running))
        };
        let free = "C frees it, D gives it up too";
        let next = "next: the agent, once they are done";
        let correct = "correct one of them, or free it with C";
        let issue = IssueRef {
            repository: None,
            number: 4,
        };
        let status = BlockerStatus::NotPlanned;
        let not_planned = Task {
            blocked_by: vec![Blocker { issue, status }],
            ..waits.clone()
        };
        let unblock = "drop it, or unblock its issue on GitHub";
        for (overview, says, not) in [
            (behind, free, next),
            (not_planned, unblock, next),
            (conflicted(4), correct, next),
            (waits, next, free),
        ] {
            let results = results(&overview);
            let shown = screen(&mut opened(overview, results, &named));
            assert!(shown.contains(says), "no {says:?} on:\n{shown}");
            assert!(!shown.contains(not), "{not:?} is on:\n{shown}");
        }
    }

    #[test]
    fn the_buttons_for_a_pull_request_that_needs_the_user_are_large() {
        let waits = with_status(1, mika_asks_for_changes(), 60);
        let fine = with_status(1, github(), 60);
        for (overview, large) in [(waits, true), (fine, false)] {
            let mut tall = of_pull_request(overview.clone());
            let shown = screen(&mut tall);
            assert_eq!(shown.contains("O Open on GitHub"), large, "{shown}");
            assert!(shown.contains("i Talk to the agent"), "{shown}");
            assert!(shown.contains("O GitHub") != large, "{shown}");

            // With too few rows, they are small.
            let mut short = of_pull_request(overview);
            let shown = text(&render(&mut short, 132, 22));
            assert!(!shown.contains("O Open on GitHub"), "{shown}");
            assert!(shown.contains("O GitHub"), "{shown}");
        }
    }
}
