//! What there is to look at because the task needs a person: each cause that the
//! [core](nook_core::cause) gives, in its order, which of them were seen, and the next one.

use nook_client::text::one_line;
use nook_core::cause::{Cause, CauseKind, NeedsYou, Place};
use nook_core::event::Signal;
use nook_core::pull_request::{PullRequestCheck, Review, ReviewVerdict};
use nook_core::status::{TaskDetails, TaskReport};
use nook_core::task::Task;

use super::{
    Details, Item, ItemId, Looked, Section, Show, Told, Tone, fit_about, is_about_a_sentence,
    looked_key, patch_of, pull_request, section, signal, step_name,
};
use crate::issues::GITHUB;
use crate::reader::{Results, Source};
use crate::text::fit;
use crate::then;

/// The heading of the reasons.
pub(crate) const LOOK_AT: &str = "look at";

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
    is_long.then(|| Item::new(id, "the whole reason", Show::Text(detail.clone())))
}

/// What the user does without a key, which can be too long for the rows of the buttons.
pub(super) fn yourself(task: &TaskReport) -> Option<Section> {
    let sentences = then::sentences(task).into_iter().enumerate();
    let items = sentences.map(|(at, does)| Item {
        title: "to do yourself".to_owned(),
        ..Item::new(ItemId::Yourself(at), does.clone(), Show::Text(does))
    });
    let items: Vec<Item> = items.collect();
    (!items.is_empty()).then(|| section("to do yourself", Tone::Waits, items))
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
        CauseKind::CiFailed => jobs(|check| check.outcome.counts_as_failed()).collect(),
        CauseKind::CiCutOff => jobs(|check| check.times_cut_off() > 0).collect(),
        CauseKind::ChangesRequested => {
            let reviews = { status.clone() }.flat_map(|status| &status.reviews);
            let asks = |it: &&Review| it.verdict == ReviewVerdict::ChangesRequested;
            reviews.filter(asks).map(|it| it.id.clone()).collect()
        }
        _ => Vec::new(),
    }
}

/// The reason for `cause`, which shows its `first` place, or else what was recorded.
fn of_cause(results: &Results, cause: &Cause, nth: usize, first: Option<Item>) -> Item {
    let id = ItemId::Cause(cause.kind, nth);
    let mut item = if let Some(first) = first {
        Item {
            id,
            about: Some(first.title.clone()),
            note: Some(one_line(&cause.describe())),
            ..first
        }
    } else {
        let text = cause.detail.as_ref().unwrap_or(&cause.text);
        Item {
            title: cause.text.clone(),
            ..Item::new(id, "", Show::Text(text.clone()))
        }
    };
    item.text.clone_from(&cause.text);
    if cause.kind == CauseKind::ChangesRequested
        && let Some(open) = &results.details.pull_request
    {
        item.text = format!("the review on PR #{}", open.number);
        item.about = None;
    }
    let detail = cause.detail.clone();
    let said = detail.as_deref().map(one_line);
    // Without a place, there is a line of its own for it.
    match item.about {
        None if item.number.is_none() => item.about = said,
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
            let title = format!("log of {}", step_name(&one_line(name), run.unwrap_or(1)));
            let mut logs = details.logs.iter();
            if let Some(log) = logs.find(|log| files.first() == Some(&log.stdout)) {
                let step = log.step.clone();
                return (item(title, Show::Read(Source::Log { step })), true);
            }
            let files = files.iter().map(|file| one_line(&file.to_string_lossy()));
            let files = files.collect::<Vec<_>>().join("\n");
            let text = format!("The {title} is in this file{on}:\n\n{files}");
            says(title, text)
        }
        Place::File { path, .. } => (item(path.clone(), patch_of(details, path)), true),
        Place::Message { run } => {
            let mut runs = details.agent_runs.iter();
            let report = runs.find(|report| report.run == *run);
            let note = report.and_then(|it| it.note.as_ref());
            let message = report.and_then(|it| it.last_message.as_ref());
            let (name, text) = match (note, message) {
                (Some(note), _) => ("note of the agent", &note.text),
                (None, Some(message)) => ("last message", &message.text),
                (None, None) => {
                    let text = "The agent left no message.".to_owned();
                    return says(step_name("last message", *run), text);
                }
            };
            let title = step_name(name, *run);
            (item(title, Show::Text(text.clone())), true)
        }
        Place::Diff => {
            let title = "what the task changed".to_owned();
            says(title, "Each file is under changes in the list.".to_owned())
        }
        Place::Page { url } => {
            let open = details.pull_request.as_ref();
            if let Some(open) = open.filter(|open| open.url == *url) {
                let shown = pull_request(results, open).items.pop();
                if let Some(shown) = shown {
                    return (shown, true);
                }
            }
            let can_open = url.starts_with(GITHUB);
            let how = if can_open {
                // With the keys in the text, it goes to the next reason.
                "\n\nenter in the list opens it in the browser."
            } else {
                ""
            };
            let text = format!("It is on this page:\n\n{}{how}", one_line(url));
            let (item, is_shown) = says("page of the check".to_owned(), text);
            let page = can_open.then(|| url.clone());
            (Item { page, ..item }, is_shown)
        }
        Place::Worktree { path } => {
            let path = one_line(&path.to_string_lossy());
            let text = format!("The worktree is in this directory{on}:\n\n{path}");
            says("worktree".to_owned(), text)
        }
        // It comes after a log, which is not only the opinion of an agent.
        Place::FromLead { label, text } => {
            let title = format!("what the lead of {} found out", one_line(label));
            says(title, text.clone())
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

impl Item {
    /// What the reason is about in at most `room` columns: what its signal names, or what was
    /// recorded about another cause.
    pub(crate) fn about_within(&self, room: usize) -> String {
        if let Some(signal) = self.signal() {
            return fit_about(signal, room).unwrap_or_default();
        }
        let place = self.about.as_deref().unwrap_or_default();
        let said = Some(self.beside.as_str()).filter(|said| !said.is_empty());
        fit(said.unwrap_or(place), room)
    }

    /// Whether [`Self::about_within`] is a sentence, which goes on in a second row. The end of a
    /// path or a name matters most, so it has to be fitted to the row where it is.
    pub(crate) fn goes_on_in_a_second_row(&self) -> bool {
        self.signal().is_none_or(is_about_a_sentence)
    }
}

impl Results {
    /// The reasons that the details list for `needs_you`, each with whether the user has seen it.
    pub(crate) fn reasons(&self, needs_you: &NeedsYou, looked: &Looked) -> Vec<(Item, bool)> {
        let items = reasons(self, needs_you, &Told::default()).items;
        let seen = items.into_iter().filter_map(|item| {
            let key = looked_key(&self.details, item.reason.as_ref()?);
            Some((item, looked.contains(&key)))
        });
        seen.collect()
    }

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
