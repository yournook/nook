use nook_client::text::one_line;
use nook_protocol::cause::CauseKind;
use nook_protocol::config::OnFail;
use nook_protocol::event::{CheckOutcome, Verdict};
use nook_protocol::status::{TaskDetails, TaskReport};
use nook_protocol::task::{TaskId, TaskState};
use nook_words::{said_by_daemon, say};

use crate::doc::{Doc, Kind, Pager};
use crate::keys::fill;
use crate::machine::{Machine, ProjectKey};
use crate::motion::Mark;
use crate::reader::{Reading, Results, Wanted};
use crate::text::sentence;
use nook_client::ui_settings::Keys;
use std::fmt::Display;
use std::time::SystemTime;

mod asked;
mod beside;
mod by_hand;
mod changes;
mod gates;
mod history;
mod item;
mod kept_output;
mod look_at;
mod more;
mod notes;
pub(crate) mod operations;
mod pull_request;
mod relations;
mod signals;
mod status;
mod text;

use asked::{asked_items, issue_not_written, issue_now};
use beside::{beside_the_task, made_by_setup};
use changes::{changes, commit_items, commits, fixed};
use gates::{gates, step};
use item::{ItemId, Show};
use notes::{last_messages, other_notes};
use pull_request::pull_request;
use signals::{risk, signal};
use status::not_pushed;
use text::{Text, doc_of};

pub(crate) use item::{Item, Tone};
pub(crate) use look_at::{Reason, heading as look_at_heading};
pub(crate) use relations::LeadsTo;
pub(crate) use signals::{Looked, fit_about, kind_of, was_looked_at};
pub(crate) use status::Status;
pub(crate) use text::TextState;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Told {
    /// Set if there is more than one account.
    pub(crate) names_accounts: bool,
    pub(crate) machine: Machine,
    /// What keeps its pull request up to date, which grows older while the user looks at it.
    pub(crate) up_to_date: Option<String>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Section {
    pub(crate) title: String,
    pub(crate) tone: Tone,
    pub(crate) items: Vec<Item>,
    /// Whether it is [behind `more`](Details::shown) until the user opens that.
    is_seldom: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pane {
    List,
    Text,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Details {
    pub(crate) project: ProjectKey,
    pub(crate) task: TaskId,
    pub(crate) reading: Reading,
    pub(crate) sections: Vec<Section>,
    more: Option<Section>,
    shows_more: bool,
    /// Until the user chooses, it is the first thing to look at, which can be another one when the
    /// task goes on.
    chosen: Option<ItemId>,
    pub(crate) pane: Pane,
    text: Option<Text>,
    pub(crate) scroll: usize,
    /// In the form that `fold` gives.
    pub(crate) search: Option<String>,
    /// These were opened from there, to go back to.
    before: Option<Box<Details>>,
    told: Told,
    /// Only until the user does something after they have closed that dialog.
    pub(crate) sent: Option<Sent>,
}

/// What a dialog over the details has asked the daemon for last.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Sent {
    pub(crate) form: u64,
    /// Of the task among those that need the user.
    pub(crate) place: usize,
}

impl Details {
    pub(crate) fn new(project: ProjectKey, reading: Reading) -> Self {
        let told = Told::default();
        let sections = { reading.results.as_ref() }.map(|it| sections(it, &told));
        let mut new = Self {
            project,
            task: reading.task,
            sections: sections.unwrap_or_default(),
            more: None,
            shows_more: false,
            told,
            reading,
            chosen: None,
            pane: Pane::List,
            text: None,
            scroll: 0,
            search: None,
            before: None,
            sent: None,
        };
        new.fold();
        new
    }

    pub(crate) fn wanted(&self) -> Wanted {
        let source = self.text.as_ref().and_then(|text| match &text.show {
            Show::Read(source) => Some(source.clone()),
            Show::Text(_) | Show::Styled(_) => None,
        });
        Wanted {
            project: self.project.clone(),
            task: self.task,
            revision: self.reading.revision,
            reading: self.text.as_ref().map_or(0, |text| text.id),
            grows: source.is_some() && self.current().is_some_and(Item::grows),
            source,
            counts: { self.reading.results.as_ref() }
                .and_then(|results| operations::growing(&results.details)),
        }
    }

    pub(crate) fn take_count(&mut self, run: u32, count: (usize, bool)) {
        if let Some(results) = &mut self.reading.results {
            operations::count(&mut results.details, run, count);
            self.sections = sections(results, &self.told);
            self.fold();
        }
    }

    pub(crate) fn up_to_date(&self, now: SystemTime) -> Option<String> {
        let results = self.reading.results.as_ref()?;
        Some(results.details.up_to_date.as_ref()?.describe(now))
    }

    pub(crate) fn tell(&mut self, told: Told) {
        if self.told != told {
            self.told = told;
            if let Some(results) = &self.reading.results {
                self.sections = sections(results, &self.told);
                self.fold();
            }
        }
    }

    /// If the chosen reason is gone, the next one after it is chosen, or else the pull request that
    /// it was about, in whose text the user stays where they were.
    pub(crate) fn take_results(&mut self, revision: u64, results: Result<Box<Results>, String>) {
        if let Ok(results) = &results {
            let after = self.reasons_after();
            let before = self
                .current()
                .map(|item| (item.id.clone(), item.is_pull_request));
            self.sections = sections(results, &self.told);
            self.fold();
            let is_here = |id: &ItemId| self.items().any(|item| item.id == *id);
            if let Some((gone, was_pull_request)) = before.filter(|(id, _)| !is_here(id)) {
                let next = after.into_iter().find(is_here);
                let is_same = |item: &&Item| was_pull_request && item.is_pull_request;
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

    /// `number` was not used before.
    pub(crate) fn settle(&mut self, number: u64, keys: &Keys) {
        let Some(item) = self.current() else {
            self.text = None;
            return;
        };
        let (id, mut show) = (item.id.clone(), item.show.clone());
        // With the keys in the text, it goes to the next reason.
        let opens = match (&item.page, &item.id) {
            (Some(_), _) => format!(
                "\n\n{}",
                say!("<open> in the list opens it in the browser.")
            ),
            (None, ItemId::More) => {
                format!("\n{}", say!("<open> in the list shows all of this there."))
            }
            _ => String::new(),
        };
        if let Show::Text(text) = &mut show {
            text.push_str(&fill(keys, &opens));
        }
        if let Some(text) = &mut self.text
            && text.item == id
        {
            if text.show == show {
                return;
            }
            // The same thing has a new text, so the user stays where they were in it.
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
        self.shown().flat_map(|section| &section.items)
    }

    pub(crate) fn at(&self) -> Option<usize> {
        self.chosen
            .as_ref()
            .and_then(|id| self.items().position(|item| item.id == *id))
            .or_else(|| self.first())
    }

    pub(crate) fn current(&self) -> Option<&Item> {
        self.items().nth(self.at()?)
    }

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

    pub(crate) fn choose(&mut self, at: usize) {
        let last = self.items().count().saturating_sub(1);
        let chosen = self.items().nth(at.min(last)).map(|item| item.id.clone());
        self.chosen = chosen;
    }

    pub(crate) fn choose_asked(&mut self) {
        self.chosen = Some(ItemId::Asked);
    }

    pub(crate) fn shows_asked(&self) -> bool {
        self.current().is_some_and(|item| item.id == ItemId::Asked)
    }

    pub(crate) fn shows_another(&self) -> bool {
        self.current().is_some_and(|item| item.id != ItemId::Asked)
    }

    pub(crate) fn step(&mut self, steps: isize) {
        if let Some(at) = self.at() {
            self.choose(at.saturating_add_signed(steps));
        }
    }
}

/// In the order in which a person needs it.
fn sections(results: &Results, told: &Told) -> Vec<Section> {
    let details = &results.details;
    let needs_you = details.task.needs_you.as_deref();
    let look_at = needs_you.map(|needs_you| look_at::reasons(results, needs_you, told));
    let is_a_cause = |kinds: &[CauseKind]| {
        let mut causes = needs_you.iter().flat_map(|it| &it.causes);
        causes.any(|cause| kinds.contains(&cause.kind))
    };
    let has_the_push = is_a_cause(&[
        CauseKind::PushFailed,
        CauseKind::UpdateFailed,
        CauseKind::BaseFailed,
        CauseKind::BaseMoves,
    ]);
    let has_the_signals = needs_you.is_some_and(look_at::has_the_signals);
    let mut all = vec![section(
        &heading(
            say!("Asked"),
            details.issue.as_ref().map(|_| say!("from GitHub")),
        ),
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
        all.push(section(
            say!("Why it needed you"),
            Tone::Waits,
            items.collect(),
        ));
    }
    all.extend(why_it_ended(&details.task));
    let notes = other_notes(details);
    all.extend(section_of_any(
        say!("The agent left a note"),
        Tone::Waits,
        notes,
    ));
    all.extend(not_pushed(details).filter(|_| !has_the_push));
    all.extend(kept_output::kept(&details.kept_output));
    let fixed = fixed(results);
    if !fixed.is_empty() {
        let run = details.agent_runs.last();
        let what: Vec<String> = run
            .into_iter()
            .flat_map(|run| &run.fix)
            .map(|fault| one_line(&fault.to_string()))
            .collect();
        let title = heading(say!("What the fix changed"), Some(nook_words::list(what)));
        all.push(section(&title, Tone::Good, commit_items(fixed, details)));
    }
    let open = { details.pull_request.as_ref() }.map(|open| pull_request(results, open, told));
    let is_shown = |section: &Section| section.items.iter().any(|it| shown.contains(&it.show));
    all.extend(open.filter(|section| !is_shown(section)));
    all.extend(details.risk.as_ref().map(risk));
    let last = details.checked_run();
    all.extend(gates(results, last));
    if let Some(diff) = &details.diff {
        all.push(commits(results, details, fixed.len()));
        all.push(changes(details, diff));
    }
    let messages = last_messages(details);
    let mut seldom = Vec::new();
    seldom.extend(section_of_any(
        say!("What the agent said"),
        Tone::Busy,
        messages,
    ));
    seldom.extend(operations::operations(details));
    seldom.extend(decision(details));
    seldom.extend(history::section(details.stops));
    seldom.extend(relations::start(details));
    seldom.extend(beside_the_task(details));
    seldom.extend(made_by_setup(&details.made_by_setup));
    let before = details.logs.iter().filter(|log| !log.is_gate());
    let logs = section_of_any(say!("Logs"), Tone::Busy, before.map(step).collect());
    // One that is being written is what there is to see of a task that works.
    let is_written = logs.iter().flat_map(|it| &it.items).any(Item::grows);
    let (now, before) = if is_written {
        (logs, None)
    } else {
        (None, logs)
    };
    all.extend(now);
    seldom.extend(before);
    let earlier = (1..details.runs).rev().filter(|&run| run != last);
    seldom.extend(earlier.filter_map(|run| gates(results, run)));
    all.extend(seldom.into_iter().map(Section::seldom));
    all
}

fn why_it_ended(task: &TaskReport) -> Option<Section> {
    let (title, tone) = match task.state {
        // It goes on by itself. Otherwise, why it stopped is what there is to look at.
        TaskState::Failed | TaskState::Error if task.needs_you.is_none() => {
            (say!("Why it stopped"), Tone::Bad)
        }
        TaskState::Dropped => (say!("Why it was dropped"), Tone::Busy),
        _ => return None,
    };
    let reason = sentence(&said_by_daemon(&task.reason));
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::Reason, reason.clone(), Show::Text(reason))
    };
    Some(section(title, tone, vec![item]))
}

fn section_of_any(title: &str, tone: Tone, items: Vec<Item>) -> Option<Section> {
    (!items.is_empty()).then(|| section(title, tone, items))
}

fn section(title: &str, tone: Tone, items: Vec<Item>) -> Section {
    Section {
        title: title.to_owned(),
        tone,
        items,
        is_seldom: false,
    }
}

/// What follows the name counts something, and [`more`] leaves it out.
fn heading(name: &str, counts: Option<impl Display>) -> String {
    counts.map_or_else(|| name.to_owned(), |counts| format!("{name}  {counts}"))
}

fn of_run(details: &TaskDetails, name: &str, run: u32) -> String {
    if details.agent_runs.len() > 1 {
        format!("{name}  {}", say!("run {run}", run))
    } else {
        name.to_owned()
    }
}

fn decision(details: &TaskDetails) -> Option<Section> {
    let decision = details.decision.as_ref()?;
    let (mark, word, reason) = match &decision.verdict {
        Verdict::Approved { reason } => (
            ("✓", Tone::Good),
            say!("Approved by you"),
            reason.as_deref(),
        ),
        Verdict::Rejected { reason } => {
            (("✗", Tone::Bad), say!("Rejected by you"), Some(&**reason))
        }
    };
    let reason = reason.unwrap_or(say!("No reason was given."));
    let text = format!(
        "{word}\n\n{reason}\n\n{}\n",
        say!("Commit {hash}", hash = decision.commit)
    );
    let (mark, tone) = mark;
    let item = Item {
        mark: Some((Mark::Still(mark), tone)),
        about: Some(reason.to_owned()),
        title: say!("Decision").to_owned(),
        ..Item::new(ItemId::Decision, word, Show::Text(text))
    };
    Some(section(say!("Decision"), Tone::Busy, vec![item]))
}

#[cfg(test)]
mod tests;
