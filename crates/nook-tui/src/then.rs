//! `then`, which is what a person can do about a task that needs them. What helps, in which order,
//! and what of it takes the task on is said by the [core](nook_core::cause). Here each gets its key,
//! and what only this program can do comes after it.

use nook_client::text::one_line;
use nook_core::cause::{self, ActionKind, NeedsYou};
use nook_core::task::Task;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::action::Action;
use crate::details::{Details, Looked};
use crate::dialog::name_of;
use crate::parts::{Button, columns};
use crate::talk;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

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

    /// What its key does to the task as it is now. `None` if that would refuse it.
    pub(crate) fn now(self, overview: &Task) -> Option<Self> {
        match self {
            // The key of the gates is also that of the checks on GitHub.
            Self::Act(action) => { Action::of_key(action.key(), Some(overview)) }
                .filter(|it| it.is_possible(overview))
                .map(Self::Act),
            Self::Talk => talk::button(overview).map(|_| self),
            Self::Behind => (!overview.stuck_behind().is_empty()).then_some(self),
            Self::NoMerge | Self::Page | Self::Hand => Some(self),
        }
    }

    /// The key, the name on a large and on a small button, and the color.
    fn button(self, overview: &Task, reasons: usize) -> Option<(Button, Button, Hue)> {
        let both = |key: char, label, large: &'static str, small: &'static str| {
            let key = KeyCode::Char(key);
            (
                Button::new(key, label, large),
                Button::new(key, label, small),
            )
        };
        let ((large, small), hue) = match self {
            Self::Act(action) => {
                let key = KeyCode::Char(action.key());
                let large = Button::new(key, action.label(), name_of(action, overview, reasons));
                ((large, action.button(overview)), action.hue())
            }
            Self::Talk if talk::is_open(overview) => {
                (both('i', "i", "Go on talking", "go on talking"), Hue::Mauve)
            }
            Self::Talk => (both('i', "i", "Talk to the agent", "talk"), Hue::Mauve),
            Self::Behind => (
                both('B', "B", "Plan what is stuck", "plan what is stuck"),
                Hue::Blue,
            ),
            Self::NoMerge => {
                let button = |is_small| Action::merge_that_waits(overview, is_small);
                ((button(false)?, button(true)?), Hue::Green)
            }
            Self::Page => (both('O', "O", "Open on GitHub", "GitHub"), Hue::Blue),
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
}

/// What an action does that the core does not name, because it helps for no cause.
fn does(action: Action) -> &'static str {
    match action {
        Action::Stop => "stops the agent",
        Action::Merge => "merges the pull request on GitHub",
        Action::Close => "closes the pull request without a merge",
        Action::PullRequest => "pushes the task",
        _ => "opens a dialog that says what it does",
    }
}

impl<'a> Then<'a> {
    /// `None` if the task needs nobody, or if it was not read yet why it does.
    pub(crate) fn of(
        details: &Details,
        overview: &'a Task,
        looked: &Looked,
        has_page: bool,
    ) -> Option<Self> {
        let needs_you = details.needs_you(overview)?;
        let mut steps: Vec<Step> = Vec::new();
        for action in &needs_you.actions {
            let Some(by) = By::of(action.kind).now(overview) else {
                continue;
            };
            let does = match (action.kind, by) {
                // The key is about the new commits then, and GitHub has not checked those.
                (ActionKind::RerunCi, By::Act(Action::Recheck)) => {
                    "runs the gates on the commits that a person made".to_owned()
                }
                _ => said(action),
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
        let helps = |kind| needs_you.actions.iter().any(|it| it.kind == kind);
        // A conversation reads the settings as a resume does.
        let can_talk = !helps(ActionKind::CorrectSettings) || helps(ActionKind::Resume);
        if can_talk && talk::button(overview).is_some() && !has(&steps, By::Talk) {
            let at = steps.iter().take_while(|step| step.goes_on).count();
            let does = "lets you talk with the agent about it";
            steps.insert(at, instead(By::Talk, does));
        }
        // Then the core left out what would be refused now.
        let is_refused = helps(ActionKind::CorrectSettings)
            || helps(ActionKind::Wait)
            || overview.by_hand.is_some();
        for action in Action::offered(overview) {
            // It names a drop wherever it accepts one.
            let is_left_out = action == Action::Drop || is_refused && action.is_known_to_the_core();
            if !is_left_out && !has(&steps, By::Act(action)) {
                steps.push(instead(By::Act(action), does(action)));
            }
        }
        if Action::merge_that_waits(overview, false).is_some() {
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
            reasons: details.to_approve(),
            left: details.signals(looked).1,
        })
    }

    fn goes_on(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().filter(|step| step.goes_on)
    }

    /// What the state line says comes next.
    pub(crate) fn next(&self) -> String {
        let talks = self.steps.iter().any(|step| step.by == By::Talk);
        let first = self.goes_on().next();
        first.map_or_else(String::new, |first| {
            match first.by.button(self.overview, self.reasons) {
                _ if first.by == By::Act(Action::Approve) && talks => {
                    "approve goes on, talk goes back".to_owned()
                }
                Some((button, ..)) => format!("{} {}", button.label(), first.does),
                None => first.does.clone(),
            }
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
            let button = step.by.button(self.overview, self.reasons);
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
        let room = if self.steps.len() > 1 {
            row.width / 2
        } else {
            row.width
        };
        let mut part = row.take_left(room);
        let left = part.width;
        ui.put_next(&mut part, &step.does, style);
        let used = left - part.width;
        // What was not needed is there for what comes next.
        row.x -= part.width;
        row.width += part.width;
        used == columns(&step.does)
    }

    /// `then` with the keys of what goes on, from the left of `row` as far as there is room.
    pub(crate) fn keys(&self, ui: &mut Ui<'_>, row: &mut Rect) {
        let theme = ui.theme();
        ui.put_next(row, "then", theme.bold(Hue::Text));
        for step in self.goes_on() {
            let Some((_, small, _)) = step.by.button(self.overview, self.reasons) else {
                row.take_left(2);
                self.sentence(ui, row, step);
                continue;
            };
            let width = small.width() - 2;
            if row.width < width + 2 {
                break;
            }
            row.take_left(2);
            let at = row.take_left(width);
            let is_over = ui.look.is_over(at);
            let mut text = at;
            ui.put_next(&mut text, small.label(), theme.bold(Hue::Yellow));
            text.take_left(1);
            let name = if is_over {
                theme.bold(Hue::Text)
            } else {
                theme.fg(Hue::Text)
            };
            ui.put(text, small.name(), name);
            ui.hits.push((at, Does::Key(small.key())));
        }
    }

    /// The small buttons for what has no large one. Without `large` ones, that is everything but
    /// what goes on.
    pub(crate) fn small(&self, large: bool) -> Vec<Button> {
        let is_here = |step: &&Step| !step.goes_on && (!large || step.by.is_small(self.overview));
        let here = self.steps.iter().filter(is_here);
        here.filter_map(|step| step.by.button(self.overview, self.reasons))
            .map(|(_, small, _)| small)
            .collect()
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

/// What helps and has no key.
pub(crate) fn sentences(needs_you: &NeedsYou) -> impl Iterator<Item = String> {
    let by_hand = { needs_you.actions.iter() }.filter(|it| By::of(it.kind) == By::Hand);
    by_hand.map(said)
}

#[cfg(test)]
mod tests;
