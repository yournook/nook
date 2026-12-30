//! What a person can do about a task that needs them. What helps, in which order,
//! and what of it takes the task on is said by the [core](nook_protocol::cause). Here each gets its
//! key, and what only this program can do comes after it.

use std::collections::BTreeSet;
use std::time::Duration;

use nook_client::text::one_line;
use nook_protocol::cause::{self, ActionKind, NeedsYou};
use nook_protocol::status::TaskReport;
use nook_protocol::subscription::LiveTasks;
use nook_protocol::task::{Task, TaskId};

use crate::action::Action;
use crate::app::App;
use crate::details::{Details, Looked};
use crate::parts::Button;
use crate::reader::{Reading, Results};
use crate::talk;
use crate::theme::Hue;
use crate::ui::{Area, Ui};
use crate::ui_settings::{KeyAction, Keys};

use ratatui::layout::Rect;

/// What is said if the core knows nothing that helps.
const NOTHING: &str = "Nook does not know what helps";

/// What does it here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Act(Action),
    /// The conversation with the agent.
    Talk,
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
            ActionKind::OpenPullRequest => Self::Act(Action::PullRequest),
            ActionKind::Merge => Self::Act(Action::Merge),
            ActionKind::Change => Self::Act(Action::Change),
            ActionKind::Drop => Self::Act(Action::Drop),
            ActionKind::CorrectOther
            | ActionKind::CorrectSettings
            | ActionKind::Wait
            | ActionKind::OnGitHub
            | ActionKind::Clean => Self::Hand,
        }
    }

    /// This if the task allows it as it is now. `None` if its key would refuse it.
    pub(crate) fn now(self, overview: &Task) -> Option<Self> {
        match self {
            Self::Act(action) => action.is_possible(overview).then_some(self),
            Self::Talk => talk::is_possible(overview).then_some(self),
            Self::NoMerge | Self::Page | Self::Hand => Some(self),
        }
    }

    /// The button with its key in `keys`, and its color.
    fn button(self, overview: &Task, keys: &Keys) -> Option<(Button, Hue)> {
        Some(match self {
            Self::Act(action) => (action.button(overview, keys), action.hue()),
            Self::Talk => (talk::button(overview, keys)?, Hue::Mauve),
            Self::NoMerge => (Action::waiting_merge(overview, keys)?, Hue::Green),
            Self::Page => (Button::of(keys, KeyAction::Page, "GitHub"), Hue::Blue),
            Self::Hand => return None,
        })
    }

    /// Whether it is done less often, so that only the list has it unless it goes on.
    fn is_small(self, overview: &Task) -> bool {
        matches!(self, Self::Act(action) if action.is_small(overview))
    }
}

/// One thing that can be done.
#[derive(Debug)]
struct Step {
    by: By,
    goes_on: bool,
    does: String,
}

/// What can be done about a task, the best first.
pub(crate) struct Then<'a> {
    overview: &'a Task,
    steps: Vec<Step>,
    /// How many reasons an approval is about.
    reasons: usize,
    /// How many of the reasons the user has not seen.
    left: usize,
    keys: &'a Keys,
}

/// The actions that are offered for the task `overview`, for which `needs_you` says what helps.
/// What the core knows and does not name there is left out, because it would be refused or does not
/// help. Only a change also sets the priority, which the core does not speak of. Without any name,
/// the core could not find out what helps, and that says nothing about an action.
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

/// Whether nothing keeps a conversation from starting. It reads the settings as a resume does.
fn can_talk(needs_you: &NeedsYou) -> bool {
    let helps = |kind| needs_you.actions.iter().any(|it| it.kind == kind);
    !helps(ActionKind::CorrectSettings) || helps(ActionKind::Resume)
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
            // Its key would refuse it now.
            let Some(by) = By::of(action.kind).now(overview) else {
                continue;
            };
            let does = said(action);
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
        let instead = |by| Step {
            by,
            goes_on: false,
            does: String::new(),
        };
        let has = |steps: &[Step], by| steps.iter().any(|step| step.by == by);
        if can_talk(needs_you) && talk::is_possible(overview) && !has(&steps, By::Talk) {
            let at = steps.iter().take_while(|step| step.goes_on).count();
            steps.insert(at, instead(By::Talk));
        }
        for action in offered(overview, Some(needs_you)) {
            let by = By::Act(action).now(overview);
            if let Some(by) = by.filter(|&by| !has(&steps, by)) {
                steps.push(instead(by));
            }
        }
        if Action::merge_waits(overview) {
            steps.push(instead(By::NoMerge));
        }
        if has_page {
            steps.push(instead(By::Page));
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

    /// The button of `step` in a row with `room` columns left, and its color. That of an approval
    /// says how much it is about and how much of that nobody has seen, as far as there is room.
    fn button(&self, step: &Step, room: u16) -> Option<(Button, Hue)> {
        let (button, hue) = step.by.button(self.overview, self.keys)?;
        if step.by != By::Act(Action::Approve) {
            return Some((button, hue));
        }
        let all = match self.reasons {
            ..2 => "approve".to_owned(),
            many => format!("approve all {many}"),
        };
        let unseen = match self.left {
            0 => None,
            left => Some(format!("{all}, {left} not looked at")),
        };
        let named = |name| Button::of(self.keys, KeyAction::Approve, name);
        let whole = unseen.map(named).filter(|it| it.width() <= room);
        Some((whole.unwrap_or_else(|| named(all)), hue))
    }

    fn goes_on(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|step| step.goes_on)
    }

    /// What goes on, and what is not done less often.
    fn main(&self) -> impl Iterator<Item = &Step> {
        let is_main = |step: &&Step| step.goes_on || !step.by.is_small(self.overview);
        self.steps.iter().filter(is_main)
    }

    /// What the state line says comes next.
    pub(crate) fn next(&self) -> String {
        let talks = self.steps.iter().any(|step| step.by == By::Talk);
        let first = self.goes_on().next();
        first.map_or_else(String::new, |first| {
            match first.by.button(self.overview, self.keys) {
                _ if first.by == By::Act(Action::Approve) && talks => {
                    "approve goes on, talk goes back".to_owned()
                }
                Some((button, ..)) if !button.label().is_empty() => {
                    format!("{} {}", button.label(), first.does)
                }
                _ => first.does.clone(),
            }
        })
    }

    /// Draws the main things from the left of `row` on, as far as there is room. Only the first one
    /// is filled, and an approval only once every reason was seen.
    pub(crate) fn draw(&self, ui: &mut Ui<'_>, row: &mut Rect) {
        let mut is_first = true;
        for step in self.main() {
            let Some((button, hue)) = self.button(step, row.width) else {
                row.take_left(1);
                self.sentence(ui, row, step);
                row.take_left(2);
                continue;
            };
            let is_held = step.by == By::Act(Action::Approve) && self.left > 0;
            let button = match step.goes_on {
                true if is_first && !is_held => button.filled(hue),
                true => button.named(hue),
                false => button,
            };
            is_first = false;
            if !ui.button(row, &button) {
                break;
            }
        }
    }

    /// Writes what `step` says into `row`, in at most half of it if something comes after it.
    fn sentence(&self, ui: &mut Ui<'_>, row: &mut Rect, step: &Step) {
        let room = if self.steps.len() > 1 {
            row.width / 2
        } else {
            row.width
        };
        let part = Rect {
            width: room,
            ..*row
        };
        let said = ui.put(part, &step.does, ui.theme().fg(Hue::Text));
        row.take_left(said.width);
    }

    /// A button for each main thing that has a key and can be done now, in the order of the
    /// details.
    pub(crate) fn buttons(&self) -> Vec<Button> {
        let can_be_done = self.main().filter(|step| step.by != By::NoMerge);
        let buttons = can_be_done.filter_map(|step| step.by.button(self.overview, self.keys));
        buttons.map(|(button, _)| button).collect()
    }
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
            all.retain(|&action| action.kind().is_none() || action == Action::Change);
        }
        all
    }

    /// Whether a conversation about the current task `overview` can start, as far as is known.
    pub(crate) fn offers_a_start(&self, overview: &Task) -> bool {
        overview.can_start_talk()
            && !self.waits_for_what_helps(overview)
            && self.needs_you(overview).is_none_or(can_talk)
    }

    /// The buttons of the chosen task `overview` in the last row of the board, in the order of the
    /// details, without what is done less often.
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
    let by_hand = { needs_you.actions.iter() }.filter(|it| By::of(it.kind) == By::Hand);
    by_hand.map(said).collect()
}

#[cfg(test)]
mod tests;
