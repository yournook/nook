//! The list of the closed tasks, as a dialog over the board. The conversations with leads that are
//! over stand among them.

use std::cmp::Reverse;
use std::time::SystemTime;

use nook_client::clock::Now;
use nook_core::protocol::{LeadKey, Request};
use nook_core::task::{Task, TaskId};
use nook_core::ui_settings::{KeyAction, Window};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::action::Action;
use crate::app::{App, Bottom, around, contains};
use crate::asker::{Ask, Then};
use crate::card::{Standing, age, reason, title};
use crate::dialog::frame_in;
use crate::kept::{self, KeptTalk, KeptView, Talks};
use crate::keys;
use crate::number::Numbered;
use crate::parts::{Button, out_of_view, scrolled};
use crate::project_group::Card;
use crate::space::Spaces;
use crate::text::fold;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use crate::view::{project_width, widths};

/// What a row of the list is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Chosen {
    Task(Card),
    /// The conversation with this number.
    Talk(LeadKey, u32),
}

enum Row<'a> {
    Task(Card, &'a Task),
    Talk(&'a KeptTalk),
}

impl Row<'_> {
    fn is(&self) -> Chosen {
        match self {
            Self::Task(card, _) => Chosen::Task(*card),
            Self::Talk(talk) => talk.is(),
        }
    }

    /// When it was over, if somebody can tell.
    fn since(&self) -> Option<SystemTime> {
        match self {
            Self::Task(_, overview) => Some(overview.state_since),
            Self::Talk(talk) => talk.ended_at,
        }
    }
}

/// The rows of the board that `spaces` shows, with the last one that was over first.
fn rows<'a>(spaces: &'a Spaces, kept: &'a [KeptTalk]) -> Vec<Row<'a>> {
    let tasks = spaces.closed().into_iter();
    let kept = kept.iter().filter(|talk| spaces.shows_lead(&talk.of));
    let mut all: Vec<_> = tasks
        .map(|(card, overview)| Row::Task(card, overview))
        .collect();
    all.extend(kept.map(Row::Talk));
    // The order of the tasks stays.
    all.sort_by_key(|row| Reverse(row.since()));
    all
}

/// The list, while it is open. The details of a task can be open over it.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Closed {
    pub(crate) selected: Option<Chosen>,
    /// Whether the user has done nothing since it opened.
    pub(crate) is_untouched: bool,
    /// Tells its answer from that for an earlier one.
    pub(crate) number: u64,
    pub(crate) talks: Talks,
    /// The conversation that is read, in place of the list.
    pub(crate) reads: Option<Box<KeptView>>,
    /// Where the selected task was, to choose the one that takes its place if it
    /// runs again.
    pub(crate) at: usize,
    /// The first task that is shown.
    scroll: usize,
    /// How many tasks there is room for.
    room: usize,
}

impl Closed {
    /// The chosen task, if it is one.
    pub(crate) fn card(&self) -> Option<Card> {
        match self.selected {
            Some(Chosen::Task(card)) => Some(card),
            _ => None,
        }
    }
}

impl App {
    /// Shows the list in place of what is open over the board.
    pub(crate) fn open_closed(&mut self) {
        self.details = None;
        self.close_talk();
        let number = self.next_number();
        self.closed = Some(Closed {
            number,
            is_untouched: true,
            ..Closed::default()
        });
        self.asks
            .push(Ask::daemon(Request::ListLeads, Then::Kept { number }));
        self.keep_a_closed_selection();
    }

    /// The task that is chosen in the list, if it is open, or else on the board.
    pub(crate) fn chosen(&self) -> Option<TaskId> {
        self.chosen_card().map(|card| card.task)
    }

    /// The same, with its project.
    pub(crate) fn chosen_card(&self) -> Option<Card> {
        match &self.closed {
            Some(closed) => closed.card(),
            None => self.spaces.selected(),
        }
    }

    /// The conversation that is chosen in the list, if it is one.
    pub(crate) fn chosen_talk(&self) -> Option<&KeptTalk> {
        let closed = self.closed.as_ref().filter(|_| self.details.is_none())?;
        let mut talks = closed.talks.all.iter();
        talks.find(|talk| Some(talk.is()) == closed.selected)
    }

    /// Makes the choice in the list fit what is in it.
    pub(crate) fn keep_a_closed_selection(&mut self) {
        let Some(closed) = &mut self.closed else {
            return;
        };
        let rows = rows(&self.spaces, &closed.talks.all);
        let found = { rows.iter() }.position(|row| Some(row.is()) == closed.selected);
        closed.at = found.unwrap_or(closed.at.min(rows.len().saturating_sub(1)));
        closed.selected = rows.get(closed.at).map(Row::is);
    }

    pub(crate) fn select_closed(&mut self, chosen: Chosen) {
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
        let rows = rows(&self.spaces, &closed.talks.all);
        let has = |row: &Row<'_>| match row {
            Row::Task(_, overview) => contains(overview, needle, self.now()),
            Row::Talk(talk) => fold(&talk.name()).contains(needle),
        };
        let order = rows.iter().map(Row::is).collect();
        let mut order = around(order, closed.selected.clone(), forward).into_iter();
        let found = order.find(|it| rows.iter().any(|row| row.is() == *it && has(row)));
        let is_there = found.is_some();
        if let Some(found) = found {
            self.select_closed(found);
        }
        is_there
    }

    /// Moves the choice by `steps` tasks. It stops at the ends.
    pub(crate) fn step_closed(&mut self, steps: isize) {
        if let Some(closed) = &mut self.closed {
            let last = rows(&self.spaces, &closed.talks.all)
                .len()
                .saturating_sub(1);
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
        // It ends the search first, which each of the two has for itself.
        let ended = match self.kept_mut() {
            Some(view) => view.search.take().is_some(),
            None => self.search.take().is_some(),
        };
        if !ended {
            self.perform(KeyAction::Back);
        }
    }

    /// Does `action` in the list. Returns whether it is one of its own.
    pub(crate) fn closed_does(&mut self, action: KeyAction) -> bool {
        if self.kept().is_some() {
            return self.kept_does(action);
        }
        match action {
            KeyAction::Back => self.closed = None,
            KeyAction::Down => self.step_closed(1),
            KeyAction::Up => self.step_closed(-1),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => self.step_closed(isize::MIN),
            KeyAction::Last => self.step_closed(isize::MAX),
            KeyAction::HalfDown => self.half_page_closed(true),
            KeyAction::HalfUp => self.half_page_closed(false),
            KeyAction::Open if self.chosen_talk().is_some() => self.open_kept(),
            KeyAction::Open => self.open_details(),
            _ => return false,
        }
        true
    }
}

/// Draws the list over the faded `screen`. Returns the last row in the frame, with an
/// empty one above it for a message. Draws nothing if there is no room or the list is
/// not open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Rect> {
    if app.kept().is_some() {
        return kept::draw(app, ui, screen);
    }
    let (closed, space) = (app.closed.as_mut()?, app.spaces.shown());
    let frame = frame_in(screen, app.layout, &space.link)?;
    let theme = ui.theme();
    let rows = rows(&app.spaces, &closed.talks.all);
    let tasks = rows.iter().filter_map(|row| match row {
        Row::Task(_, overview) => Some(*overview),
        Row::Talk(_) => None,
    });
    let count = tasks.clone().count();
    let plural = if count == 1 { "" } else { "s" };
    let and_talks = closed.talks.count(rows.len() - count);
    let heading = format!("closed  {count} task{plural}{and_talks}");
    let mut inner = ui.window(screen, frame, (&heading, Hue::Blue));
    // Above the last row is an empty one for a message, and one is below the note.
    let last = inner.row(inner.height.saturating_sub(1));
    inner.take_bottom(ui.last_rows());
    let note = inner.take_top(2).row(0).inset();
    let keys = &app.settings.keys().on(Window::Closed);
    let said = match closed.selected {
        None if !closed.talks.is_known => "",
        None => "No task is closed yet.",
        Some(Chosen::Task(_)) => {
            "Their worktrees are gone. A dropped task can run again from its branch."
        }
        Some(Chosen::Talk(..)) => "This conversation is over. It can be read, and nothing else.",
    };
    let moves = if rows.is_empty() {
        String::new()
    } else {
        let steps = [KeyAction::Down, KeyAction::Up];
        keys::with_find(keys, &[keys::moving(keys, steps, "move")])
    };
    match closed.talks.problem(&app.spaces) {
        Some(problem) => ui.put(note, &problem, theme.fg(Hue::Red)),
        None => ui.put(note, said, theme.fg(Hue::Dim)),
    };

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
    for (it, row) in rows.iter().skip(first).zip(inner.rows()) {
        let is_chosen = closed.selected == Some(it.is());
        match it {
            Row::Task(card, overview) => {
                ui.hits.push((row, Does::Task(*card)));
                let project = app.spaces.find(*card).map_or("", |(space, _)| &space.label);
                let project = (project, name_width);
                closed_row(ui, row, (overview, project), is_chosen, widths, now);
            }
            Row::Talk(talk) => {
                ui.hits
                    .push((row, Does::Kept(talk.of.clone(), talk.number)));
                kept::row(ui, row, talk, is_chosen, now);
            }
        }
    }
    ui.hint(frame, &out_of_view(first, closed.room, rows.len()));

    if !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)) {
        let mut all = vec![
            Button::of(keys, KeyAction::Menu, "keys"),
            Button::of(keys, KeyAction::Back, "close"),
        ];
        let chosen = closed.card().and_then(|card| app.spaces.find(card));
        if let Some((_, overview)) = chosen {
            all.push(Button::of(keys, KeyAction::Open, "open"));
            let actions = Action::offered(overview).into_iter();
            all.extend(actions.map(|action| action.button(overview, keys)));
        }
        if matches!(closed.selected, Some(Chosen::Talk(..))) {
            all.push(Button::of(keys, KeyAction::Open, "read"));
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
    let to = Numbered::in_reason(overview);
    ui.put_linked(&mut right, &reason(overview, now), dim, to.as_ref());
}

#[cfg(test)]
mod tests;
