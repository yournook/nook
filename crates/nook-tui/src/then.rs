//! `then`, which is what a person can do about a task that needs them. What helps, in which order,
//! and what of it takes the task on is said by the [core](nook_core::cause). Here each gets its key,
//! and what only this program can do comes after it.

use std::collections::BTreeSet;
use std::time::Duration;

use nook_client::text::one_line;
use nook_core::cause::{self, ActionKind, NeedsYou};
use nook_core::status::TaskReport;
use nook_core::subscription::LiveTasks;
use nook_core::task::{Task, TaskId};
use nook_core::ui_settings::{KeyAction, Keys};
use ratatui::layout::Rect;

use crate::action::Action;
use crate::app::App;
use crate::details::{Details, Looked};
use crate::dialog::name_of;
use crate::parts::{Button, columns};
use crate::reader::{Reading, Results};
use crate::talk;
use crate::theme::Hue;
use crate::ui::{Area, Ui};

/// What is said if the core knows nothing that helps.
const NOTHING: &str = "Nook does not know what helps";

/// What does it here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Act(Action),
    /// The conversation with the agent.
    Talk,
    /// The dialog about the tasks behind one that was given up.
    Behind,
    /// A merge that is not possible now.
    NoMerge,
    /// The page on GitHub.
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
            ActionKind::RerunCi => Self::Act(Action::RerunCi),
            ActionKind::OpenPullRequest => Self::Act(Action::PullRequest),
            ActionKind::Change => Self::Act(Action::Change),
            ActionKind::Behind => Self::Behind,
            ActionKind::Drop => Self::Act(Action::Drop),
            ActionKind::CorrectOther
            | ActionKind::CorrectSettings
            | ActionKind::Wait
            | ActionKind::OnGitHub
            | ActionKind::Clean => Self::Hand,
        }
    }

    /// What its key does to the task as it is now, for which `needs_you` says what helps. `None` if
    /// that would refuse it.
    pub(crate) fn now(self, overview: &Task, needs_you: Option<&NeedsYou>) -> Option<Self> {
        match self {
            // The key of the gates is also that of the checks on GitHub.
            Self::Act(action) => { of_key(action.key(), Some(overview), needs_you) }
                .filter(|it| it.is_possible(overview))
                .map(Self::Act),
            Self::Talk => talk::is_possible(overview).then_some(self),
            Self::Behind => (!overview.stuck_behind().is_empty()).then_some(self),
            Self::NoMerge | Self::Page | Self::Hand => Some(self),
        }
    }

    /// The large and the small button with its key in `keys`, and the color.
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
            Self::Talk if talk::is_open(overview) => (
                both(KeyAction::Talk, "Go on talking", "go on talking"),
                Hue::Mauve,
            ),
            Self::Talk => (
                both(KeyAction::Talk, "Talk to the agent", "talk"),
                Hue::Mauve,
            ),
            Self::Behind => (
                both(
                    KeyAction::Behind,
                    "Plan what is stuck",
                    "plan what is stuck",
                ),
                Hue::Blue,
            ),
            Self::NoMerge => {
                let button = |is_small| Action::waiting_merge(overview, is_small, keys);
                ((button(false)?, button(true)?), Hue::Green)
            }
            Self::Page => (both(KeyAction::Page, "Open on GitHub", "GitHub"), Hue::Blue),
            Self::Hand => return None,
        };
        Some((large, small, hue))
    }

    /// Whether it is done less often, so that it has no large button unless it goes on.
    fn is_small(self, overview: &Task) -> bool {
        matches!(self, Self::Act(action) if action.is_small(overview))
    }
}

/// One thing behind `then`.
#[derive(Debug)]
struct Step {
    by: By,
    goes_on: bool,
    does: String,
}

/// What stands behind `then` for a task.
pub(crate) struct Then<'a> {
    overview: &'a Task,
    steps: Vec<Step>,
    /// How many reasons an approval is about.
    reasons: usize,
    /// How many of the reasons the user has not seen.
    left: usize,
    keys: &'a Keys,
}

/// What an action does that the core does not name, because it helps for no cause. Only what has a
/// large button says so.
fn does(action: Action) -> &'static str {
    match action {
        Action::Stop => "stops the agent",
        Action::Merge => "merges the pull request on GitHub",
        _ => "opens a dialog that says what it does",
    }
}

/// Whether the gates help before the checks on GitHub, so that their key is about the gates.
fn gates_come_first(needs_you: &NeedsYou) -> bool {
    let mut helps = needs_you.actions.iter();
    let first = helps.find_map(|it| match By::of(it.kind) {
        By::Act(it @ (Action::RerunCi | Action::Recheck)) => Some(it),
        _ => None,
    });
    first == Some(Action::Recheck)
}

/// What `key` does to the task `overview`, for which `needs_you` says what helps. If that has the
/// gates before the checks on GitHub, their key is about the gates.
pub(crate) fn of_key(
    key: KeyAction,
    overview: Option<&Task>,
    needs_you: Option<&NeedsYou>,
) -> Option<Action> {
    let action = Action::of_key(key, overview)?;
    let gates_first = needs_you.is_some_and(gates_come_first);
    Some(if action == Action::RerunCi && gates_first {
        Action::Recheck
    } else {
        action
    })
}

/// The actions that are offered for the task `overview`, for which `needs_you` says what helps.
/// What the core knows and does not name there is left out, because it would be refused or does not
/// help. Only a change also sets the priority, which the core does not speak of. Without any name,
/// the core could not find out what helps, and that says nothing about an action.
pub(crate) fn offered(overview: &Task, needs_you: Option<&NeedsYou>) -> Vec<Action> {
    let mut all = Action::offered(overview);
    if let Some(needs_you) = needs_you.filter(|it| !it.actions.is_empty()) {
        // One key can be about two actions, of which only one is offered.
        let has_key = |by, key| matches!(by, By::Act(named) if named.key() == key);
        let is_named = |action: Action| {
            let mut named = needs_you.actions.iter().map(|it| By::of(it.kind));
            named.any(|by| has_key(by, action.key()))
        };
        all.retain(|&action| {
            !action.is_known_to_the_core() || action == Action::Change || is_named(action)
        });
    }
    let now = |action: Action| of_key(action.key(), Some(overview), needs_you).unwrap_or(action);
    all.into_iter().map(now).collect()
}

/// Whether nothing keeps a conversation from starting. It reads the settings as a resume does.
fn can_talk(needs_you: &NeedsYou) -> bool {
    let helps = |kind| needs_you.actions.iter().any(|it| it.kind == kind);
    !helps(ActionKind::CorrectSettings) || helps(ActionKind::Resume)
}

/// What does `action`, which `needs_you` has for the task `overview`, and what it does. `None` if
/// its key would refuse it now.
fn step(action: &cause::Action, overview: &Task, needs_you: &NeedsYou) -> Option<(By, String)> {
    let by = By::of(action.kind).now(overview, Some(needs_you))?;
    Some(match (action.kind, by) {
        // The key is about the new commits then, and GitHub has not checked those.
        (ActionKind::RerunCi, By::Act(Action::Recheck)) if overview.by_hand.is_some() => {
            let does = "runs the gates on the commits that a person made";
            (by, does.to_owned())
        }
        // The gates have the key, and their dialog does not lead to the checks.
        (ActionKind::RerunCi, By::Act(Action::Recheck)) => (By::Hand, runs_ci(action)),
        _ => (by, said(action)),
    })
}

/// How the checks on GitHub run again while the gates have their key.
fn runs_ci(action: &cause::Action) -> String {
    format!("`:{}` {}", Action::RerunCi.name(), said(action))
}

impl<'a> Then<'a> {
    /// `None` if the task needs nobody, or if it was not read yet why it does.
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

    /// The same from the `results` alone, of whose reasons the user has not seen `left`.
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
            let Some((by, does)) = step(action, overview, needs_you) else {
                continue;
            };
            let same = |it: &&mut Step| by != By::Hand && it.by == by;
            // Its dialog has both.
            match steps.iter_mut().find(same) {
                Some(step) if step.does == does => {}
                Some(step) => step.does = format!("{}, or {does}", step.does),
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
            let does = "lets you talk with the agent about it";
            steps.insert(at, instead(By::Talk, does));
        }
        for action in offered(overview, Some(needs_you)) {
            let by = By::Act(action).now(overview, Some(needs_you));
            if let Some(by) = by.filter(|&by| !has(&steps, by)) {
                steps.push(instead(by, does(action)));
            }
        }
        if Action::merge_waits(overview) {
            steps.push(instead(By::NoMerge, "says why it cannot be merged now"));
        }
        if has_page {
            steps.push(instead(By::Page, "opens its page in the browser"));
        }
        if !steps.iter().any(|step| step.goes_on) {
            let nothing = Step {
                by: By::Hand,
                goes_on: true,
                does: NOTHING.to_owned(),
            };
            steps.insert(0, nothing);
        }
        Some(Self {
            overview,
            steps,
            reasons: results.details.signals.len(),
            left,
            keys,
        })
    }

    /// The large and the small button of `step`, and their color.
    fn button(&self, step: &Step) -> Option<(Button, Button, Hue)> {
        step.by.button(self.overview, self.reasons, self.keys)
    }

    fn goes_on(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|step| step.goes_on)
    }

    /// What the state line says comes next.
    pub(crate) fn next(&self) -> String {
        let talks = self.steps.iter().any(|step| step.by == By::Talk);
        let first = self.goes_on().next();
        first.map_or_else(String::new, |first| match self.button(first) {
            _ if first.by == By::Act(Action::Approve) && talks => {
                "approve goes on, talk goes back".to_owned()
            }
            Some((button, ..)) if !button.label().is_empty() => {
                format!("{} {}", button.label(), first.does)
            }
            _ => first.does.clone(),
        })
    }

    /// The large buttons, and below them what the one under the mouse does. `area` has two rows.
    pub(crate) fn draw(&self, ui: &mut Ui<'_>, area: Rect) {
        let theme = ui.theme();
        let mut area = area.inset();
        area.take_left(1);
        let mut row = area.take_top(1);
        ui.put_next(&mut row, "then", theme.bold(Hue::Text));
        row.take_left(1);
        let mut said: Vec<&str> = Vec::new();
        let mut under_the_mouse = None;
        let large = |step: &&Step| step.goes_on || !step.by.is_small(self.overview);
        let mut has_or = false;
        let mut is_first = true;
        for step in self.steps.iter().filter(large) {
            let button = self.button(step);
            if !step.goes_on && !has_or {
                let wanted = button.as_ref().map_or(0, |(large, ..)| large.width());
                if row.width < wanted + 4 {
                    break;
                }
                ui.put_next(&mut row, "or", theme.fg(Hue::Dim));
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
            let text = format!("{} not looked at yet", self.left);
            ui.put_next(&mut area, &text, theme.fg(Hue::Yellow));
            area.take_left(2);
        }
        let below = under_the_mouse.map_or_else(|| said.join("  "), str::to_owned);
        ui.put(area, &below, theme.fg(Hue::Dim));
    }

    /// Writes what `step` says into `row`, in at most half of it if something comes after it.
    /// Returns whether that is all of it.
    fn sentence(&self, ui: &mut Ui<'_>, row: &mut Rect, step: &Step) -> bool {
        let style = ui.theme().fg(Hue::Text);
        let mut part = row.take_left(self.room_of_a_sentence(row.width));
        let left = part.width;
        ui.put_next(&mut part, &step.does, style);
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

    /// Whether [`Self::keys`] has room in `width` for all of the first thing that goes on.
    pub(crate) fn fits(&self, width: u16) -> bool {
        let room = width.saturating_sub(columns("then") + 2);
        self.goes_on()
            .next()
            .is_some_and(|step| match self.button(step) {
                Some((_, small, _)) => small.width() - 2 <= room,
                None => columns(&step.does) <= self.room_of_a_sentence(room),
            })
    }

    /// `then` with the keys of what goes on, from the left of `row` as far as there is room.
    pub(crate) fn keys(&self, ui: &mut Ui<'_>, row: &mut Rect) {
        let theme = ui.theme();
        ui.put_next(row, "then", theme.bold(Hue::Text));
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

    /// What goes on, each with its button if it has a key, as far as `width` has room for `then`
    /// and for all of it. Also how wide that is, which is 0 if not even the first one fits.
    fn whole(&self, width: u16) -> (Vec<(&Step, Option<Button>)>, u16) {
        let mut used = columns("then");
        let mut all = Vec::new();
        for step in self.goes_on() {
            let small =
                { self.button(step) }.map(|(_, small, _)| talk::as_on_the_board(small, self.keys));
            // Two cells are before each. A button counts its two of the ground.
            let wanted = match &small {
                Some(small) => small.width(),
                None => columns(&step.does).saturating_add(2),
            };
            let with_it = used.saturating_add(wanted);
            if with_it > width {
                break;
            }
            used = with_it;
            all.push((step, small));
        }
        let used = if all.is_empty() { 0 } else { used };
        (all, used)
    }

    /// How many of `width` columns [`Self::draw_whole`] takes.
    pub(crate) fn whole_width(&self, width: u16) -> u16 {
        self.whole(width).1
    }

    /// `then` with what goes on in `row`. What does not fit is left out from the end, and nothing
    /// is cut.
    pub(crate) fn draw_whole(&self, ui: &mut Ui<'_>, mut row: Rect) {
        let theme = ui.theme();
        let (all, _) = self.whole(row.width);
        if !all.is_empty() {
            ui.put_next(&mut row, "then", theme.bold(Hue::Text));
        }
        for (step, small) in all {
            row.take_left(2);
            match small {
                Some(small) => put_key(ui, &mut row, &small),
                None => {
                    ui.put_next(&mut row, &step.does, theme.fg(Hue::Text));
                }
            }
        }
    }

    /// A small button for everything that has a key and can be done now, in the order of the
    /// details.
    pub(crate) fn buttons(&self) -> Vec<Button> {
        let can_be_done = self.steps.iter().filter(|step| step.by != By::NoMerge);
        let buttons = can_be_done.filter_map(|step| self.button(step));
        buttons.map(|(_, small, _)| small).collect()
    }

    /// The small buttons for what has no large one. Without `large` ones, that is everything but
    /// what goes on.
    pub(crate) fn small(&self, large: bool) -> Vec<Button> {
        let is_here = |step: &&Step| !step.goes_on && (!large || step.by.is_small(self.overview));
        let here = self.steps.iter().filter(is_here);
        here.filter_map(|step| self.button(step))
            .map(|(_, small, _)| small)
            .collect()
    }
}

/// The key and the name of `button` from the left of `row` on, without its ground.
fn put_key(ui: &mut Ui<'_>, row: &mut Rect, button: &Button) {
    let theme = ui.theme();
    let at = row.take_left(button.width() - 2);
    let mut text = at;
    ui.put(text, button.label(), theme.bold(Hue::Yellow));
    text.take_left(button.name_at());
    let name = if ui.look.is_over(at) {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    ui.put(text, button.name(), name);
    ui.hits.push((at, button.press().into()));
}

/// `task` with the tasks that it needs, also through others.
pub(crate) fn with_needed(live: &LiveTasks, task: TaskId) -> BTreeSet<TaskId> {
    let (mut all, mut next) = (BTreeSet::new(), vec![task]);
    while let Some(task) = next.pop() {
        if all.insert(task) {
            next.extend(live.task(task).map_or_else(Vec::new, Task::needs));
        }
    }
    all
}

/// How long it takes after an answer until the settings are asked about again.
const SETTINGS_AGAIN: Duration = Duration::from_secs(3);

impl App {
    /// Why the current task `overview` needs the user and what helps, if that was read of it as it
    /// is now: for the open details, or else for the board.
    pub(crate) fn needs_you(&self, overview: &Task) -> Option<&NeedsYou> {
        match &self.details {
            Some(details) => details.needs_you(overview),
            None => self.glance()?.needs_you(overview),
        }
    }

    /// Whether the answer is still to come that tells the board what helps the task `overview`,
    /// which needs the user. If that could not be read, the state says what can be done, as in the
    /// details.
    fn waits_for_what_helps(&self, overview: &Task) -> bool {
        self.details.is_none()
            && !overview.causes().is_empty()
            && self.needs_you(overview).is_none()
            && self.reading_of(overview.id).is_none_or(Reading::is_asked)
    }

    /// What is [`offered`] for the current task `overview`. Until the board knows what helps, that
    /// is only what the core has no say in, because it could refuse the rest.
    pub(crate) fn offers(&self, overview: &Task) -> Vec<Action> {
        let mut all = offered(overview, self.needs_you(overview));
        if self.waits_for_what_helps(overview) {
            all.retain(|&action| !action.is_known_to_the_core() || action == Action::Change);
        }
        all
    }

    /// Whether a conversation about the current task `overview` can start, as far as is known.
    pub(crate) fn offers_a_start(&self, overview: &Task) -> bool {
        talk::can_start(overview)
            && !self.waits_for_what_helps(overview)
            && self.needs_you(overview).is_none_or(can_talk)
    }

    /// The buttons of the chosen task `overview` in the last row of the board, in the order of the
    /// details.
    pub(crate) fn buttons_on_the_board(&self, overview: &Task) -> Vec<Button> {
        let actions = self.offers(overview);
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

    /// Has the open details, or else what the board shows of the chosen task, read again from time
    /// to time while the settings have to be corrected, because nothing tells it when somebody did.
    /// It waits for each answer before the next one.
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

/// What `action` does. What a person does by hand names the command, if there is one.
fn said(action: &cause::Action) -> String {
    let does = one_line(&action.does);
    match &action.command {
        Some(command) if By::of(action.kind) == By::Hand => format!("`{command}` {does}"),
        _ => does,
    }
}

/// What helps the task and has no key.
pub(crate) fn sentences(task: &TaskReport) -> Vec<String> {
    let Some(needs_you) = task.needs_you.as_deref() else {
        return Vec::new();
    };
    let has_no_key = task.by_hand.is_none() && gates_come_first(needs_you);
    let sentence = |action: &cause::Action| match By::of(action.kind) {
        By::Hand => Some(said(action)),
        By::Act(Action::RerunCi) => has_no_key.then(|| runs_ci(action)),
        _ => None,
    };
    needs_you.actions.iter().filter_map(sentence).collect()
}

#[cfg(test)]
mod tests;
