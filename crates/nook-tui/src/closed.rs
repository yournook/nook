//! The list of the closed tasks, as a dialog over the board.

use nook_client::clock::Now;
use nook_core::task::{Task, TaskId};
use nook_core::ui_settings::{KeyAction, Window};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::action::Action;
use crate::app::{App, Bottom, around, contains};
use crate::card::{Standing, age, reason, title};
use crate::dialog::frame_in;
use crate::keys;
use crate::parts::{Button, out_of_view, scrolled};
use crate::project_group::Card;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::view::{project_width, widths};

/// The list, while it is open. The details of a task can be open over it.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Closed {
    pub(crate) selected: Option<Card>,
    /// Where the selected task was, to choose the one that takes its place if it
    /// runs again.
    pub(crate) at: usize,
    /// The first task that is shown.
    scroll: usize,
    /// How many tasks there is room for.
    room: usize,
}

impl App {
    /// Shows the list in place of what is open over the board.
    pub(crate) fn open_closed(&mut self) {
        self.details = None;
        self.close_talk();
        self.closed = Some(Closed::default());
        self.keep_a_closed_selection();
    }

    /// The task that is chosen in the list, if it is open, or else on the board.
    pub(crate) fn chosen(&self) -> Option<TaskId> {
        self.chosen_card().map(|card| card.task)
    }

    /// The same, with its project.
    pub(crate) fn chosen_card(&self) -> Option<Card> {
        match &self.closed {
            Some(closed) => closed.selected,
            None => self.spaces.selected(),
        }
    }

    /// Makes the choice in the list fit what is in it.
    pub(crate) fn keep_a_closed_selection(&mut self) {
        let Some(closed) = &mut self.closed else {
            return;
        };
        let rows = self.spaces.closed();
        let found = { rows.iter() }.position(|(card, _)| Some(*card) == closed.selected);
        closed.at = found.unwrap_or(closed.at.min(rows.len().saturating_sub(1)));
        closed.selected = rows.get(closed.at).map(|(card, _)| *card);
    }

    pub(crate) fn select_closed(&mut self, chosen: Card) {
        if let Some(closed) = &mut self.closed {
            closed.selected = Some(chosen);
        }
        self.keep_a_closed_selection();
    }

    /// Chooses the next row that has `needle`, which is folded, in it, as on the board. Returns
    /// whether there is one.
    pub(crate) fn find_closed(&mut self, needle: &str, forward: bool) -> bool {
        let Some(closed) = &self.closed else {
            return false;
        };
        let rows = self.spaces.closed();
        let has = |overview| contains(overview, needle, self.now());
        let order = rows.iter().map(|(card, _)| *card).collect();
        let mut order = around(order, closed.selected, forward).into_iter();
        let found = order.find(|it| {
            rows.iter()
                .any(|(card, overview)| card == it && has(overview))
        });
        let is_there = found.is_some();
        if let Some(found) = found {
            self.select_closed(found);
        }
        is_there
    }

    /// Moves the choice by `steps` tasks. It stops at the ends.
    pub(crate) fn step_closed(&mut self, steps: isize) {
        if let Some(closed) = &mut self.closed {
            let last = self.spaces.closed().len().saturating_sub(1);
            closed.at = closed.at.saturating_add_signed(steps).min(last);
            closed.selected = None;
        }
        self.keep_a_closed_selection();
    }

    /// Moves the choice by half of the tasks in view.
    fn half_page_closed(&mut self, down: bool) {
        let room = self.closed.as_ref().map_or(0, |closed| closed.room);
        let half = isize::try_from((room / 2).max(1)).unwrap_or(1);
        self.step_closed(if down { half } else { -half });
    }

    /// Does what a key does in the list that cannot be changed.
    pub(crate) fn closed_key(&mut self, code: KeyCode) {
        if code != KeyCode::Esc {
            return self.other_key(code);
        }
        // It ends the search first.
        if self.search.take().is_none() {
            self.perform(KeyAction::Back);
        }
    }

    /// Does `action` in the list. Returns whether it is one of its own.
    pub(crate) fn closed_does(&mut self, action: KeyAction) -> bool {
        match action {
            KeyAction::Back => self.closed = None,
            KeyAction::Down => self.step_closed(1),
            KeyAction::Up => self.step_closed(-1),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => self.step_closed(isize::MIN),
            KeyAction::Last => self.step_closed(isize::MAX),
            KeyAction::HalfDown => self.half_page_closed(true),
            KeyAction::HalfUp => self.half_page_closed(false),
            _ => return false,
        }
        true
    }
}

/// Draws the list over the faded `screen`. Returns the last row in the frame, with an
/// empty one above it for a message. Draws nothing if there is no room or the list is
/// not open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    let (closed, space) = (app.closed.as_mut()?, app.spaces.shown());
    let frame = frame_in(screen, app.layout, &space.link)?;
    let theme = ui.theme();
    let rows = app.spaces.closed();
    let tasks = rows.iter().map(|(_, overview)| *overview);
    let count = rows.len();
    let plural = if count == 1 { "" } else { "s" };
    let heading = format!("closed  {count} task{plural}");
    let mut inner = ui.window(screen, frame, (&heading, Hue::Blue));
    // Above the last row is an empty one for a message, and one is below the note.
    let last = inner.row(inner.height.saturating_sub(1));
    inner.take_bottom(ui.last_rows());
    let note = inner.take_top(2).row(0).inset();
    let keys = &app.settings.keys().on(Window::Closed);
    let said = match closed.selected {
        None => "No task is closed yet.",
        Some(_) => "Their worktrees are gone. A dropped task can run again from its branch.",
    };
    let moves = if rows.is_empty() {
        String::new()
    } else {
        let steps = [KeyAction::Down, KeyAction::Up];
        keys::with_find(keys, &[keys::moving(keys, steps, "move")])
    };
    ui.put(note, said, theme.fg(Hue::Dim));

    closed.room = usize::from(inner.height);
    let kept = Some(closed.at..=closed.at);
    let first = scrolled(closed.scroll, kept, closed.room, rows.len());
    closed.scroll = first;
    let widths = widths(tasks, app.clock);
    let name_width = project_width(&app.spaces, inner.width);
    let now = Now {
        at: app.clock,
        zone: &app.zone,
    };
    for ((card, overview), row) in rows.iter().skip(first).zip(inner.rows()) {
        let is_chosen = closed.selected == Some(*card);
        ui.hits.push((row, Does::Task(*card)));
        let project = app.spaces.find(*card).map_or("", |(space, _)| &space.label);
        let project = (project, name_width);
        closed_row(ui, row, (overview, project), is_chosen, widths, now);
    }
    ui.hint(frame, &out_of_view(first, closed.room, rows.len()));

    if !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let mut all = vec![
            Button::of(keys, KeyAction::Menu, "keys"),
            Button::of(keys, KeyAction::Back, "close"),
        ];
        let chosen = closed.selected.and_then(|card| app.spaces.find(card));
        if let Some((_, overview)) = chosen {
            all.push(Button::of(keys, KeyAction::Open, "open"));
            let actions = Action::offered(overview).into_iter();
            all.extend(actions.map(|action| action.button(overview, keys)));
        }
        if app.search.is_some() {
            all.push(Button::of(keys, KeyAction::NextMatch, "next match"));
        }
        ui.hints(last, &all, &moves);
    }
    Some(last)
}

/// One task, with the name of its project in a column of its own, if that has a width. Half of
/// the row is for the title, and the rest for how it ended.
fn closed_row(
    ui: &mut Ui<'_>,
    row: Rect,
    (overview, (project, name_width)): (&Task, (&str, u16)),
    is_chosen: bool,
    (id_width, age_width): (usize, usize),
    now: Now<'_>,
) {
    let theme = ui.theme();
    let standing = Standing::of(overview);
    let (dim, hue) = (theme.fg(Hue::Dim), theme.fg(standing.hue));
    ui.row_ground(row, is_chosen);
    let mut right = row;
    let mut left = right.take_left(row.width / 2);
    left.take_left(1);
    if is_chosen {
        ui.put(left, "▌", hue);
    }
    left.take_left(1);
    let mark = ui.look.motion.symbol(standing.mark);
    ui.put_next(&mut left, mark, hue);
    left.take_left(1);
    let id = format!("{:>id_width$}", overview.id);
    ui.put_next(&mut left, &id, dim);
    if name_width > 0 {
        ui.put(
            left.take_left(3 + name_width),
            &format!(" · {project}"),
            dim,
        );
    }
    left.take_left(2);
    let name = if is_chosen {
        theme.bold(Hue::Text)
    } else {
        theme.fg(Hue::Text)
    };
    ui.put(left, title(overview), name);

    let mut right = right.inset();
    let age = format!("{:>age_width$}", age(overview.state_since, now.at));
    ui.put_last(&mut right, &age, dim);
    right.take_right(1);
    let state = right.take_left(9).take_left(7);
    ui.put(state, overview.state.as_str(), hue);
    ui.put(right, &reason(overview, now), dim);
}

#[cfg(test)]
mod tests;
