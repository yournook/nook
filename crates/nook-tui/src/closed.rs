use nook_client::clock::Now;
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_words::say;

use crate::action::Action;
use crate::app::{App, Bottom};
use crate::card::{age, on_its_own, reason, standing};
use crate::dialog::frame_in;
use crate::keys;
use crate::parts::{Button, columns, out_of_view, scrolled};
use crate::project_group::Card;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::view::list::{project_width, widths};
use nook_client::ui_settings::{KeyAction, Window};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

/// The details of a task can be open over it.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Closed {
    pub(crate) selected: Option<Card>,
    /// Where the selected task was, to choose the one that takes its place if it
    /// runs again.
    at: usize,
    scroll: usize,
    room: usize,
}

impl App {
    pub(crate) fn open_closed(&mut self) {
        self.details = None;
        self.close_talk();
        self.closed = Some(Closed::default());
        self.keep_a_closed_selection();
    }

    pub(crate) fn chosen(&self) -> Option<TaskId> {
        self.chosen_card().map(|card| card.task)
    }

    pub(crate) fn chosen_card(&self) -> Option<Card> {
        match &self.closed {
            Some(closed) => closed.selected,
            None => self.spaces.selected(),
        }
    }

    pub(crate) fn keep_a_closed_selection(&mut self) {
        let Some(closed) = &mut self.closed else {
            return;
        };
        let tasks = self.spaces.closed();
        let found = tasks
            .iter()
            .position(|(card, _)| Some(*card) == closed.selected);
        closed.at = found.unwrap_or(closed.at.min(tasks.len().saturating_sub(1)));
        closed.selected = tasks.get(closed.at).map(|(card, _)| *card);
    }

    pub(crate) fn select_closed(&mut self, card: Card) {
        if let Some(closed) = &mut self.closed {
            closed.selected = Some(card);
        }
        self.keep_a_closed_selection();
    }

    pub(crate) fn step_closed(&mut self, steps: isize) {
        if let Some(closed) = &mut self.closed {
            let last = self.spaces.closed().len().saturating_sub(1);
            closed.at = closed.at.saturating_add_signed(steps).min(last);
            closed.selected = None;
        }
        self.keep_a_closed_selection();
    }

    fn half_page_closed(&mut self, down: bool) {
        let room = self.closed.as_ref().map_or(0, |closed| closed.room);
        let half = isize::try_from((room / 2).max(1)).unwrap_or(1);
        self.step_closed(if down { half } else { -half });
    }

    pub(crate) fn closed_key(&mut self, code: KeyCode) {
        if code != KeyCode::Esc {
            return self.other_key(code);
        }
        // It ends the search first.
        if self.search.take().is_none() {
            self.perform(KeyAction::Back);
        }
    }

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

/// Returns the last row in the frame, with an empty one above it for a message. Draws nothing if
/// there is no room or the list is not open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    let (closed, space) = (app.closed.as_mut()?, app.spaces.shown());
    let frame = frame_in(screen, app.layout, &space.link)?;
    let theme = ui.theme();
    let tasks = app.spaces.closed();
    let count = say!(one "{count} task", many "{count} tasks", count = tasks.len());
    let heading = format!("{}  {count}", say!("Closed"));
    let mut inner = ui.window(screen, frame, (&heading, Hue::Blue));
    // The empty row above the last one is for a message.
    let last = inner.row(inner.height.saturating_sub(1));
    inner.take_bottom(ui.last_rows());
    let note = inner.take_top(2).row(0).inset();
    let keys = &app.settings.keys().on(Window::Closed);
    let (said, moves) = if tasks.is_empty() {
        (say!("No task is closed yet."), String::new())
    } else {
        let steps = [KeyAction::Down, KeyAction::Up];
        let moves = keys::with_find(keys, &[keys::moving(keys, steps, say!("Move"))]);
        let said = say!("Their worktrees are gone. A dropped task can run again from its branch.");
        (said, moves)
    };
    ui.put(note, said, theme.fg(Hue::Dim));

    closed.room = usize::from(inner.height);
    let kept = Some(closed.at..=closed.at);
    let first = scrolled(closed.scroll, kept, closed.room, tasks.len());
    closed.scroll = first;
    let widths = widths(tasks.iter().map(|&(_, overview)| overview), app.clock);
    let name_width = project_width(&app.spaces, inner.width);
    let now = Now {
        at: app.clock,
        zone: &app.zone,
    };
    for (&(card, overview), row) in tasks.iter().skip(first).zip(inner.rows()) {
        ui.hits.push((row, Does::Task(card)));
        let is_chosen = closed.selected == Some(card);
        let project = app.spaces.find(card).map_or("", |(space, _)| &space.label);
        let project = (project, name_width);
        closed_row(ui, row, (overview, project), is_chosen, widths, now);
    }
    ui.hint(frame, &out_of_view(first, closed.room, tasks.len()));

    if !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let mut all = vec![
            Button::of(keys, KeyAction::Menu, say!("More")),
            Button::of(keys, KeyAction::Back, say!("Close")),
        ];
        let chosen = closed.selected.and_then(|card| app.spaces.find(card));
        if let Some((_, overview)) = chosen {
            all.push(Button::of(keys, KeyAction::Open, say!("Open")));
            let actions = Action::offered(overview).into_iter();
            all.extend(actions.map(|action| action.button(overview, keys)));
        }
        if app.search.is_some() {
            all.push(Button::of(keys, KeyAction::NextMatch, say!("Next match")));
        }
        ui.hints(last, &all, &moves);
    }
    Some(last)
}

fn state_name(state: TaskState) -> &'static str {
    match state {
        TaskState::Merged => say!("Merged"),
        TaskState::Cleaned => say!("Cleaned"),
        _ => say!("Dropped"),
    }
}

/// The name of the project has a column of its own, if that has a width. Half of the row is for the
/// title.
fn closed_row(
    ui: &mut Ui<'_>,
    row: Rect,
    (overview, (project, name_width)): (&Task, (&str, u16)),
    is_chosen: bool,
    (id_width, age_width): (usize, usize),
    now: Now<'_>,
) {
    let theme = ui.theme();
    let (mark, hue) = standing(overview);
    let (dim, hue) = (theme.fg(Hue::Dim), theme.fg(hue));
    ui.row_ground(row, is_chosen);
    let mut right = row;
    let mut left = right.take_left(row.width / 2);
    left.take_left(1);
    if is_chosen {
        ui.put(left, "▌", hue);
    }
    left.take_left(1);
    let mark = ui.look.motion.symbol(mark);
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
    let name = theme.marked(Hue::Text, is_chosen);
    ui.put(left, &overview.title(), name);

    let mut right = right.inset();
    let age = format!("{:>age_width$}", age(overview.state_since, now.at));
    ui.put_last(&mut right, &age, dim);
    right.take_right(1);
    let all = [TaskState::Merged, TaskState::Cleaned, TaskState::Dropped];
    let state_width = all
        .map(|state| columns(state_name(state)))
        .into_iter()
        .max()
        .unwrap_or(0);
    let state = right.take_left(state_width + 2).take_left(state_width);
    ui.put(state, state_name(overview.state), hue);
    ui.put(right, &on_its_own(overview, &reason(overview, now)), dim);
}

#[cfg(test)]
mod tests;
