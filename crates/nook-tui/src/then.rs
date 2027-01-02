//! What a person can do about a task that needs them. The [core](nook_protocol::cause) says what
//! helps, in which order, and what of it takes the task on. Here each gets its key, and what only
//! this program can do comes after it.

use std::collections::BTreeSet;
use std::time::Duration;

use nook_client::text::one_line;
use nook_protocol::cause::{self, ActionKind, NeedsYou};
use nook_protocol::reason::thing::things_to_approve;
use nook_protocol::status::TaskReport;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId};
use nook_words::{said_by_daemon, say};

use crate::action::Action;
use crate::app::App;
use crate::details::Details;
use crate::dialog::name_of;
use crate::parts::{Button, columns};
use crate::reader::{Reading, Results};
use crate::seen::Looked;
use crate::talk;
use crate::text::sentence;
use crate::theme::Hue;
use crate::ui::{Area, Ui};
use nook_client::ui_settings::{KeyAction, Keys};

use ratatui::layout::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Act(Action),
    Talk,
    NoMerge,
    Page,
    /// Nothing here: a person does it elsewhere.
    Hand,
}

impl By {
    pub(crate) fn of(kind: ActionKind) -> Self {
        match kind {
            ActionKind::Attach => Self::Talk,
            ActionKind::Approve => Self::Act(Action::Approve),
            ActionKind::Reject => Self::Act(Action::Reject),
            ActionKind::Fix => Self::Act(Action::Fix),
            ActionKind::Resume => Self::Act(Action::Resume),
            ActionKind::Retry => Self::Act(Action::Retry),
            ActionKind::Recheck | ActionKind::MoreTime => Self::Act(Action::Recheck),
            ActionKind::Update => Self::Act(Action::Update),
            ActionKind::OpenPullRequest => Self::Act(Action::PullRequest),
            ActionKind::Merge => Self::Act(Action::Merge),
            ActionKind::LetNookMerge => Self::Act(Action::LetNookMerge),
            ActionKind::Change => Self::Act(Action::Change),
            ActionKind::Drop => Self::Act(Action::Drop),
            ActionKind::CorrectOther
            | ActionKind::CorrectSettings
            | ActionKind::Wait
            | ActionKind::OnGitHub
            | ActionKind::Clean => Self::Hand,
        }
    }

    /// `None` if its key would refuse the task as it is now.
    pub(crate) fn now(self, overview: &Task) -> Option<Self> {
        match self {
            Self::Act(action) => action.is_possible(overview).then_some(self),
            Self::Talk => talk::is_possible(overview).then_some(self),
            Self::NoMerge | Self::Page | Self::Hand => Some(self),
        }
    }

    fn button(self, overview: &Task, reasons: usize, keys: &Keys) -> Option<(Button, Button, Hue)> {
        let both = |action, large: &'static str, small: &'static str| {
            let button = |name| Button::of(keys, action, name);
            (button(large), button(small))
        };
        let ((large, small), hue) = match self {
            Self::Act(action) => {
                let large = Button::of(keys, action.key(), name_of(action, overview, reasons));
                ((large, action.button(overview, keys)), action.hue())
            }
            Self::Talk if overview.has_open_talk() => (
                both(
                    KeyAction::Talk,
                    say!("Go on talking"),
                    say!("Go on talking"),
                ),
                Hue::Mauve,
            ),
            Self::Talk => (
                both(KeyAction::Talk, say!("Talk to the agent"), say!("Talk")),
                Hue::Mauve,
            ),
            Self::NoMerge => {
                let button = |is_small| Action::waiting_merge(overview, is_small, keys);
                ((button(false)?, button(true)?), Hue::Green)
            }
            Self::Page => (
                both(KeyAction::Page, say!("Open on GitHub"), "GitHub"),
                Hue::Blue,
            ),
            Self::Hand => return None,
        };
        Some((large, small, hue))
    }

    fn is_small(self, overview: &Task) -> bool {
        matches!(self, Self::Act(action) if action.is_small(overview))
    }
}

#[derive(Debug)]
struct Step {
    by: By,
    goes_on: bool,
    does: String,
}

pub(crate) struct Then<'a> {
    overview: &'a Task,
    steps: Vec<Step>,
    reasons: usize,
    left: usize,
    keys: &'a Keys,
}

/// What an action does that the core does not name, because it helps for no cause.
fn does(action: Action) -> &'static str {
    match action {
        Action::Stop => say!("stops the agent"),
        Action::Merge => say!("merges the pull request on GitHub"),
        Action::LetNookMerge => say!("lets nook merge it by itself, once it can"),
        _ => say!("opens a dialog that says what it does"),
    }
}

/// What the core knows and does not name in `needs_you` is left out, because it would be refused or
/// does not help. Only a change also sets the priority, which the core does not speak of. Without
/// any name, the core could not find out what helps, and that says nothing about an action.
pub(crate) fn offered(overview: &Task, needs_you: Option<&NeedsYou>) -> Vec<Action> {
    let mut all = Action::offered(overview);
    if let Some(needs_you) = needs_you.filter(|it| !it.actions.is_empty()) {
        let is_named = |action: Action| {
            let mut named = needs_you.actions.iter().map(|it| By::of(it.kind));
            named.any(|by| by == By::Act(action))
        };
        all.retain(|&action| {
            action.kind().is_none() || action == Action::Change || is_named(action)
        });
    }
    all
}

/// A conversation reads the settings as a resume does.
fn can_talk(needs_you: &NeedsYou) -> bool {
    let helps = |kind| needs_you.actions.iter().any(|it| it.kind == kind);
    !helps(ActionKind::CorrectSettings) || helps(ActionKind::Resume)
}

impl<'a> Then<'a> {
    pub(crate) fn of(
        details: &Details,
        overview: &'a Task,
        looked: &Looked,
        has_page: bool,
        keys: &'a Keys,
    ) -> Option<Self> {
        let results = details.reading.results.as_ref()?;
        let left = details.signals(looked).1;
        Self::read(results, overview, left, has_page, keys)
    }

    /// The user has not seen `left` of the reasons.
    pub(crate) fn read(
        results: &Results,
        overview: &'a Task,
        left: usize,
        has_page: bool,
        keys: &'a Keys,
    ) -> Option<Self> {
        let needs_you = results.needs_you(overview)?;
        let mut steps: Vec<Step> = Vec::new();
        for action in &needs_you.actions {
            // Its key would refuse it now.
            let Some(by) = By::of(action.kind).now(overview) else {
                continue;
            };
            let does = said(action);
            let same = |it: &&mut Step| by != By::Hand && it.by == by;
            // Its dialog has both.
            match steps.iter_mut().find(same) {
                Some(step) if step.does == does => {}
                Some(step) => step.does = say!("{this}, or {that}", this = step.does, that = does),
                None => steps.push(Step {
                    by,
                    goes_on: action.goes_on,
                    does,
                }),
            }
        }
        let instead = |by, does: &str| Step {
            by,
            goes_on: false,
            does: does.to_owned(),
        };
        let has = |steps: &[Step], by| steps.iter().any(|step| step.by == by);
        if can_talk(needs_you) && talk::is_possible(overview) && !has(&steps, By::Talk) {
            let at = steps.iter().take_while(|step| step.goes_on).count();
            let does = say!("lets you talk with the agent about it");
            steps.insert(at, instead(By::Talk, does));
        }
        for action in offered(overview, Some(needs_you)) {
            let by = By::Act(action).now(overview);
            if let Some(by) = by.filter(|&by| !has(&steps, by)) {
                steps.push(instead(by, does(action)));
            }
        }
        if Action::merge_waits(overview) {
            steps.push(instead(
                By::NoMerge,
                say!("says why it cannot be merged now"),
            ));
        }
        if has_page {
            steps.push(instead(By::Page, say!("opens its page in the browser")));
        }
        if !steps.iter().any(|step| step.goes_on) {
            let nothing = Step {
                by: By::Hand,
                goes_on: true,
                does: say!("nook does not know what helps").to_owned(),
            };
            steps.insert(0, nothing);
        }
        Some(Self {
            overview,
            steps,
            reasons: things_to_approve(&results.details.signals).len(),
            left,
            keys,
        })
    }

    fn button(&self, step: &Step) -> Option<(Button, Button, Hue)> {
        step.by.button(self.overview, self.reasons, self.keys)
    }

    fn goes_on(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|step| step.goes_on)
    }

    fn large(&self) -> impl Iterator<Item = &Step> {
        let is_large = |step: &&Step| step.goes_on || !step.by.is_small(self.overview);
        self.steps.iter().filter(is_large)
    }

    /// The one that stands out, once everything was looked at.
    pub(crate) fn first(&self) -> Option<(Button, Hue)> {
        let (large, _, hue) = self.button(self.goes_on().next()?)?;
        Some((large, hue))
    }

    /// Each with its whole name, and what goes on first.
    pub(crate) fn ways(&self) -> Vec<(By, Button)> {
        let all = { self.large() }.filter_map(|step| Some((step.by, self.button(step)?.0)));
        all.collect()
    }

    pub(crate) fn next(&self) -> String {
        let talks = self.steps.iter().any(|step| step.by == By::Talk);
        let first = self.goes_on().next();
        first.map_or_else(String::new, |first| match self.button(first) {
            _ if first.by == By::Act(Action::Approve) && talks => {
                say!("Approve goes on, talk goes back").to_owned()
            }
            Some((button, ..)) if !button.label().is_empty() => {
                say!(
                    "{button} {does}",
                    button = button.label(),
                    does = first.does
                )
            }
            _ => sentence(&first.does),
        })
    }

    /// `area` has two rows. The second one says what the button under the mouse does.
    pub(crate) fn draw(&self, ui: &mut Ui<'_>, area: Rect) {
        let theme = ui.theme();
        let mut area = area.inset();
        area.take_left(1);
        let mut row = area.take_top(1);
        ui.put_next(&mut row, say!("Then"), theme.bold(Hue::Text));
        row.take_left(1);
        let mut said: Vec<&str> = Vec::new();
        let mut under_the_mouse = None;
        let mut has_or = false;
        let mut is_first = true;
        for step in self.large() {
            let button = self.button(step);
            if !step.goes_on && !has_or {
                let wanted = button.as_ref().map_or(0, |(large, ..)| large.width());
                if row.width < wanted + 4 {
                    break;
                }
                ui.put_next(
                    &mut row,
                    say!("or", as "between two buttons"),
                    theme.fg(Hue::Dim),
                );
                row.take_left(2);
                has_or = true;
            }
            let Some((large, _, hue)) = button else {
                row.take_left(1);
                let is_whole = self.sentence(ui, &mut row, step);
                row.take_left(2);
                said.extend((!is_whole).then_some(step.does.as_str()));
                continue;
            };
            let is_held = step.by == By::Act(Action::Approve) && self.left > 0;
            let large = match step.goes_on {
                true if is_first && !is_held => large.filled(hue),
                true => large.named(hue),
                false => large,
            };
            is_first = false;
            let place = Rect {
                width: large.width(),
                ..row
            };
            if !ui.large_button(&mut row, &large) {
                break;
            }
            if ui.look.is_over(place) {
                under_the_mouse = Some(step.does.as_str());
            }
        }
        area.take_left(6);
        let decides = self.goes_on().any(|it| it.by == By::Act(Action::Approve));
        if decides && self.left > 0 {
            let text = say!("{count} not looked at yet", count = self.left);
            ui.put_next(&mut area, &text, theme.fg(Hue::Yellow));
            area.take_left(2);
        }
        let below = under_the_mouse.map_or_else(|| said.join("  "), str::to_owned);
        ui.put(area, &sentence(&below), theme.fg(Hue::Dim));
    }

    /// In at most half of `row` if something comes after it. Returns whether that is all of the
    /// sentence.
    fn sentence(&self, ui: &mut Ui<'_>, row: &mut Rect, step: &Step) -> bool {
        let style = ui.theme().fg(Hue::Text);
        let mut part = row.take_left(self.room_of_a_sentence(row.width));
        let left = part.width;
        ui.put_next(&mut part, &sentence(&step.does), style);
        let used = left - part.width;
        // What was not needed is there for what comes next.
        row.x -= part.width;
        row.width += part.width;
        used == columns(&step.does)
    }

    fn room_of_a_sentence(&self, width: u16) -> u16 {
        if self.steps.len() > 1 {
            width / 2
        } else {
            width
        }
    }

    /// Whether [`Self::keys`] has room for all of the first thing that goes on.
    pub(crate) fn fits(&self, width: u16) -> bool {
        let room = width.saturating_sub(columns(say!("Then")) + 2);
        self.goes_on()
            .next()
            .is_some_and(|step| match self.button(step) {
                Some((_, small, _)) => small.width() - 2 <= room,
                None => columns(&step.does) <= self.room_of_a_sentence(room),
            })
    }

    pub(crate) fn keys(&self, ui: &mut Ui<'_>, row: &mut Rect) {
        let theme = ui.theme();
        ui.put_next(row, say!("Then"), theme.bold(Hue::Text));
        for step in self.goes_on() {
            let Some((_, small, _)) = self.button(step) else {
                row.take_left(2);
                self.sentence(ui, row, step);
                continue;
            };
            if row.width < small.width() {
                break;
            }
            row.take_left(2);
            put_key(ui, row, &small);
        }
    }

    /// Only what has a key and can be done now, in the order of the details.
    pub(crate) fn buttons(&self) -> Vec<Button> {
        let can_be_done = self.large().filter(|step| step.by != By::NoMerge);
        let buttons = can_be_done.filter_map(|step| self.button(step));
        buttons.map(|(_, small, _)| small).collect()
    }

    /// Without `large` ones, that is everything but what goes on.
    pub(crate) fn small(&self, large: bool) -> Vec<Button> {
        let is_here = |step: &&Step| !step.goes_on && (!large || step.by.is_small(self.overview));
        let here = self.steps.iter().filter(is_here);
        here.filter_map(|step| self.button(step))
            .map(|(_, small, _)| small)
            .collect()
    }
}

fn put_key(ui: &mut Ui<'_>, row: &mut Rect, button: &Button) {
    let theme = ui.theme();
    let at = row.take_left(button.width() - 2);
    let mut text = at;
    ui.put(text, button.label(), theme.bold(Hue::Yellow));
    text.take_left(button.name_at());
    let name = theme.marked(Hue::Text, ui.look.is_over(at));
    ui.put(text, button.name(), name);
    ui.hits.push((at, button.press().into()));
}

/// Also those that it needs through others.
pub(crate) fn with_needed(live: &LiveTasks, task: TaskId) -> BTreeSet<TaskId> {
    let (mut all, mut next) = (BTreeSet::new(), vec![task]);
    while let Some(task) = next.pop() {
        if all.insert(task) {
            next.extend(live.task(task).map_or_else(Vec::new, Task::needs));
        }
    }
    all
}

/// After an answer, until the settings are asked about again.
const SETTINGS_AGAIN: Duration = Duration::from_secs(3);

impl App {
    /// `None` if that was not read of the task as it is now.
    pub(crate) fn needs_you(&self, overview: &Task) -> Option<&NeedsYou> {
        match &self.details {
            Some(details) => details.needs_you(overview),
            None => self.glance()?.needs_you(overview),
        }
    }

    /// If the answer could not be read, the state says what can be done, as in the details.
    fn waits_for_what_helps(&self, overview: &Task) -> bool {
        self.details.is_none()
            && !overview.causes().is_empty()
            && self.needs_you(overview).is_none()
            && self.reading_of(overview.id).is_none_or(Reading::is_asked)
    }

    /// Until the board knows what helps, that is only what the core has no say in, because it could
    /// refuse the rest.
    pub(crate) fn offers(&self, overview: &Task) -> Vec<Action> {
        let mut all = offered(overview, self.needs_you(overview));
        if self.waits_for_what_helps(overview) {
            all.retain(|&action| action.kind().is_none() || action == Action::Change);
        }
        all
    }

    /// As far as is known.
    pub(crate) fn offers_a_start(&self, overview: &Task) -> bool {
        overview.can_start_talk()
            && !self.waits_for_what_helps(overview)
            && self.needs_you(overview).is_none_or(can_talk)
    }

    /// In the order of the details, without what is done less often.
    pub(crate) fn buttons_on_the_board(&self, overview: &Task) -> Vec<Button> {
        let mut actions = self.offers(overview);
        actions.retain(|action| !action.is_small(overview));
        let results = self.glance();
        let keys = self.settings.keys();
        let asks = talk::on_the_board(keys);
        let Some(then) = results.and_then(|it| Then::read(it, overview, 0, false, keys)) else {
            return talk::buttons_with(Some(asks), overview, &actions, keys);
        };
        let of_task = then.buttons().into_iter();
        let of_task = of_task.map(|button| talk::as_on_the_board(button, keys));
        let mut all: Vec<Button> = of_task.collect();
        if all.iter().all(|button| button.press() != asks.press()) {
            all.insert(talk::place_among(&actions).min(all.len()), asks);
        }
        all
    }

    /// Reads again while the settings have to be corrected, because nothing tells when somebody did
    /// that. It waits for each answer before the next one.
    pub(crate) fn ask_about_settings_again(&mut self) {
        let live = &self.spaces.shown().live;
        let open = self.details.as_ref().map(|details| &details.reading);
        let reading = open.or(self.glanced()).filter(|it| !it.is_asked());
        let waits = reading.filter(|reading| {
            let results = reading.results.as_ref();
            let overview = live.task(reading.task);
            let needs_you = overview.and_then(|it| results?.needs_you(it));
            let mut helps = needs_you.into_iter().flat_map(|it| &it.actions);
            helps.any(|it| it.kind == ActionKind::CorrectSettings)
        });
        let Some(task) = waits.map(|reading| reading.task) else {
            self.settings_wrong_since = None;
            return;
        };
        let since = *self.settings_wrong_since.get_or_insert(self.clock);
        // A clock that was set back does not make it wait longer.
        let waited = self.clock.duration_since(since);
        if waited.is_ok_and(|waited| waited < SETTINGS_AGAIN) {
            return;
        }
        self.read_again(task);
    }
}

/// What a person does by hand names the command, if there is one.
fn said(action: &cause::Action) -> String {
    let does = one_line(&said_by_daemon(&action.does));
    match &action.command {
        Some(command) if By::of(action.kind) == By::Hand => {
            say!("`{command}` {does}", command, does)
        }
        _ => does,
    }
}

/// What helps the task and has no key.
pub(crate) fn sentences(task: &TaskReport) -> Vec<String> {
    let Some(needs_you) = task.needs_you.as_deref() else {
        return Vec::new();
    };
    let by_hand = { needs_you.actions.iter() }.filter(|it| By::of(it.kind) == By::Hand);
    by_hand.map(|it| sentence(&said(it))).collect()
}

#[cfg(test)]
mod tests;
