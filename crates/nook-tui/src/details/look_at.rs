//! What there is to look at because the task needs a person: each cause that the
//! [core](nook_protocol::cause) gives, in its order, which of them were seen, and the next one.

use nook_client::text::one_line;
use nook_protocol::cause::{Cause, CauseKind, NeedsYou, Place};
use nook_protocol::event::Signal;
use nook_protocol::pull_request::{
    PullRequestCheck, PullRequestCheckOutcome, Review, ReviewVerdict,
};
use nook_protocol::status::{TaskDetails, TaskReport};
use nook_protocol::task::Task;

use super::changes::patch_of;
use super::gates::step_name;
use super::{
    Details, Item, ItemId, Looked, Section, Show, Told, Tone, pull_request, section, signal,
};
use crate::issues::GITHUB;
use crate::reader::{Results, Source};
use crate::text::sentence;
use crate::then;

/// The heading of the reasons.
pub(crate) const LOOK_AT: &str = "Look at";

/// Why the task needs a person, as it is remembered once it was seen.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reason {
    Signal(Signal),
    /// Another cause, with what was recorded about it, and which jobs or reviews on GitHub it is
    /// from: the next ones can fail or say the same again.
    Cause(CauseKind, Option<String>, Vec<String>),
}

/// How long what was recorded about a cause can be before it gets an item of its own. In 80 columns,
/// about as much fits above another text.
const SHORT: usize = 100;

/// Whether a person decides about the signals of the task because of the cause.
fn is_about_signals(kind: CauseKind) -> bool {
    matches!(
        kind,
        CauseKind::Review
            | CauseKind::NoteLeft
            | CauseKind::NothingChanged
            | CauseKind::ResultChanged
    )
}

/// Whether the signals are what there is to look at now.
pub(super) fn has_the_signals(needs_you: &NeedsYou) -> bool {
    { needs_you.causes.iter() }.any(|cause| is_about_signals(cause.kind))
}

/// One reason for each signal to decide about and for each other cause, with the places that the
/// reason itself does not show below it.
pub(super) fn reasons(results: &Results, needs_you: &NeedsYou, told: &Told) -> Section {
    let signals = &results.details.signals;
    let mut items: Vec<Item> = Vec::new();
    for (at, cause) in needs_you.causes.iter().enumerate() {
        let same = |other: &&Cause| other.kind == cause.kind;
        let nth = needs_you.causes[..at].iter().filter(same).count();
        let before = items.len();
        if is_about_signals(cause.kind) {
            items.extend(signals.iter().map(|found| signal(&results.details, found)));
        }
        let places = cause.look_at.iter();
        let mut places: Vec<_> = places
            .map(|place| (place, of_place(results, place, told)))
            .collect();
        // What the text can only name comes after what it shows.
        places.sort_by_key(|(_, (_, is_shown))| !is_shown);
        let mut places = places.into_iter();
        if items.len() == before {
            let first = places.next().map(|(_, (item, _))| item);
            let whole = first.as_ref().and_then(|_| whole(cause, nth));
            items.push(of_cause(results, cause, nth, first));
            items.extend(whole);
        }
        for (place, (item, _)) in places {
            // The list has the files that changed anyway.
            let is_below = matches!(place, Place::Diff | Place::File { .. });
            if !is_below && items.iter().all(|other| other.show != item.show) {
                items.push(item);
            }
        }
    }
    section(LOOK_AT, Tone::Waits, items)
}

/// All that was recorded about `cause`, if the lines above another text can have no room for it.
fn whole(cause: &Cause, nth: usize) -> Option<Item> {
    let detail = cause.detail.as_ref()?;
    let is_long = detail.trim().contains('\n') || cause.describe().chars().count() > SHORT;
    let id = ItemId::Whole(cause.kind, nth);
    is_long.then(|| {
        Item::new(
            id,
            "The whole reason",
            Show::Text(capital(cause.kind, detail)),
        )
    })
}

/// What the user does without a key, which can be too long for the rows of the buttons.
pub(super) fn yourself(task: &TaskReport) -> Option<Section> {
    let sentences = then::sentences(task).into_iter().enumerate();
    let items = sentences.map(|(at, does)| Item {
        title: "To do yourself".to_owned(),
        ..Item::new(ItemId::Yourself(at), does.clone(), Show::Text(does))
    });
    let items: Vec<Item> = items.collect();
    (!items.is_empty()).then(|| section("To do yourself", Tone::Waits, items))
}

/// Which jobs or reviews on GitHub a cause of this `kind` is from.
fn on_github(details: &TaskDetails, kind: CauseKind) -> Vec<String> {
    let status = details.pull_request_status.iter();
    let jobs = |is: fn(&PullRequestCheck) -> bool| {
        let checks = { status.clone() }.flat_map(|status| &status.checks);
        let failed = checks.filter(move |check| is(check));
        failed.map(|check| format!("{:?} {:?}", check.job, check.url))
    };
    match kind {
        CauseKind::CiFailed => {
            jobs(|check| check.outcome == PullRequestCheckOutcome::Failed).collect()
        }
        CauseKind::ChangesRequested => {
            let reviews = { status.clone() }.flat_map(|status| &status.reviews);
            let asks = |it: &&Review| it.verdict == ReviewVerdict::ChangesRequested;
            reviews.filter(asks).map(|it| it.id.clone()).collect()
        }
        _ => Vec::new(),
    }
}

/// A `text` about a cause of this `kind`, which can begin with the name of a check or a person.
fn capital(kind: CauseKind, text: &str) -> String {
    match kind {
        CauseKind::CiFailed | CauseKind::ChangesRequested => text.to_owned(),
        _ => sentence(text),
    }
}

/// The reason for `cause`, which shows its `first` place, or else what was recorded.
fn of_cause(results: &Results, cause: &Cause, nth: usize, first: Option<Item>) -> Item {
    let id = ItemId::Cause(cause.kind, nth);
    let mut item = if let Some(first) = first {
        Item {
            id,
            about: Some(first.title.clone()),
            note: Some(sentence(&one_line(&cause.describe()))),
            ..first
        }
    } else {
        let text = cause.detail.as_ref().unwrap_or(&cause.text);
        Item {
            title: sentence(&cause.text),
            ..Item::new(id, "", Show::Text(capital(cause.kind, text)))
        }
    };
    item.text = sentence(&cause.text);
    if cause.kind == CauseKind::ChangesRequested
        && let Some(open) = &results.details.pull_request
    {
        item.text = format!("The review on PR #{}", open.number);
        item.about = None;
    }
    let detail = cause.detail.clone();
    let said = detail.as_deref().map(one_line);
    // Without a place, there is a line of its own for it.
    match item.about {
        None if !item.is_pull_request => item.about = said.map(|it| capital(cause.kind, &it)),
        _ => item.beside = said.unwrap_or_default(),
    }
    let from = on_github(&results.details, cause.kind);
    item.reason = Some(Reason::Cause(cause.kind, detail, from));
    item
}

/// The item of a place, and whether the text shows what is there. Otherwise it says where that is.
fn of_place(results: &Results, place: &Place, told: &Told) -> (Item, bool) {
    let details = &results.details;
    let on = { told.machine.name() }.map_or_else(String::new, |name| format!(" on {name}"));
    let id = ItemId::Place(place.clone());
    let item = |title: String, show| Item::new(id.clone(), title, show);
    let says = |title: String, text: String| (item(title, Show::Text(text)), false);
    match place {
        Place::Log { name, run, files } => {
            let log = format!("log of {}", step_name(&one_line(name), run.unwrap_or(1)));
            let title = sentence(&log);
            let mut logs = details.logs.iter();
            if let Some(log) = logs.find(|log| files.first() == Some(&log.stdout)) {
                let step = log.step.clone();
                return (item(title, Show::Read(Source::Log { step })), true);
            }
            let files = files.iter().map(|file| one_line(&file.to_string_lossy()));
            let files = files.collect::<Vec<_>>().join("\n");
            let text = format!("The {log} is in this file{on}:\n\n{files}");
            says(title, text)
        }
        Place::File { path, .. } => (item(path.clone(), patch_of(details, path)), true),
        Place::Message { run } => {
            let mut runs = details.agent_runs.iter();
            let report = runs.find(|report| report.run == *run);
            let note = report.and_then(|it| it.note.as_ref());
            let message = report.and_then(|it| it.last_message.as_ref());
            let (name, text) = match (note, message) {
                (Some(note), _) => ("Note of the agent", &note.text),
                (None, Some(message)) => ("Last message", &message.text),
                (None, None) => {
                    let text = "The agent left no message.".to_owned();
                    return says(step_name("Last message", *run), text);
                }
            };
            let title = step_name(name, *run);
            (item(title, Show::Text(text.clone())), true)
        }
        Place::Diff => {
            let title = "What the task changed".to_owned();
            says(title, "Each file is under Changes in the list.".to_owned())
        }
        Place::Page { url } => {
            let open = details.pull_request.as_ref();
            if let Some(open) = open.filter(|open| open.url == *url) {
                let shown = pull_request(results, open).items.pop();
                if let Some(shown) = shown {
                    return (shown, true);
                }
            }
            let text = format!("It is on this page:\n\n{}", one_line(url));
            let (item, is_shown) = says("Page of the check".to_owned(), text);
            // How to open it is said where the keys in use are known.
            let page = url.starts_with(GITHUB).then(|| url.clone());
            (Item { page, ..item }, is_shown)
        }
        Place::Worktree { path } => {
            let path = one_line(&path.to_string_lossy());
            let text = format!("The worktree is in this directory{on}:\n\n{path}");
            says("Worktree".to_owned(), text)
        }
    }
}

impl Details {
    /// The reasons, each with its place in the list.
    fn reasons(&self) -> impl Iterator<Item = (usize, &Item)> {
        let items = { self.sections.iter() }.flat_map(|section| {
            let is_here = section.title == LOOK_AT;
            section.items.iter().map(move |item| (is_here, item))
        });
        let items = items.enumerate();
        items.filter_map(|(at, (is_here, item))| {
            (is_here && item.reason.is_some()).then_some((at, item))
        })
    }

    /// The place of the first reason.
    pub(super) fn first_reason(&self) -> Option<usize> {
        self.reasons().next().map(|(at, _)| at)
    }

    pub(crate) fn has_reasons(&self) -> bool {
        self.first_reason().is_some()
    }

    /// For each reason whether the user has seen it.
    pub(crate) fn seen(&self, looked: &Looked) -> Vec<bool> {
        let reasons = self.reasons();
        reasons
            .map(|(_, item)| self.was_looked_at(item, looked))
            .collect()
    }

    /// The next reason that the user has not seen, with its place. After the last one, the first
    /// one is next.
    pub(crate) fn next_reason(&self, looked: &Looked) -> Option<(usize, &Item)> {
        let at = self.at()?;
        let is_left = |(of, item): &(usize, &Item)| *of != at && !self.was_looked_at(item, looked);
        // From the chosen one on, and around the end.
        let left = self.reasons().filter(is_left);
        left.min_by_key(|(of, _)| of.wrapping_sub(at))
    }

    /// The reasons after the chosen one, if a reason is chosen.
    pub(super) fn reasons_after(&self) -> Vec<ItemId> {
        let chosen = self.chosen.as_ref();
        let ids = self.reasons().map(|(_, item)| &item.id);
        let after = ids.skip_while(|id| Some(*id) != chosen);
        after.skip(1).cloned().collect()
    }

    /// The same as [`Results::needs_you`], once they were read.
    pub(crate) fn needs_you(&self, overview: &Task) -> Option<&NeedsYou> {
        self.reading.results.as_ref()?.needs_you(overview)
    }
}

impl Results {
    /// Why `overview` needs the user and what helps, if that was read of the task as it is now.
    pub(crate) fn needs_you(&self, overview: &Task) -> Option<&NeedsYou> {
        let details = &self.details;
        let is_now = (details.task.id, details.task.state, details.runs)
            == (overview.id, overview.state, overview.runs);
        let needs_you = details.task.needs_you.as_deref().filter(|_| is_now)?;
        let (now, read) = (overview.causes(), &needs_you.causes);
        let is_same = |(now, read): (&Cause, &Cause)| {
            // Only the details know more than that the task needs a review, or that a gate failed.
            let known = match read.kind {
                kind if is_about_signals(kind) => CauseKind::Review,
                CauseKind::GateTimedOut => CauseKind::GateFailed,
                kind => kind,
            };
            // Another check can have failed since, for example.
            now.kind == known && now.detail == read.detail
        };
        let are_same = now.len() == read.len() && now.iter().zip(read).all(is_same);
        are_same.then_some(needs_you)
    }
}

#[cfg(test)]
mod tests;
