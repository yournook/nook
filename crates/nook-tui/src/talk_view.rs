//! Drawing the conversation with an interactive agent, in place of the details of its
//! task.

use std::time::SystemTime;

use nook_core::subscription::TaskOverview;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use vt100::{Cell, Screen};

use crate::action::Action;
use crate::app::{App, Bottom, Layout};
use crate::canvas::{Canvas, THICK, THIN};
use crate::card::{hue_of, mark};
use crate::details::Status;
use crate::dialog::{frame_in, pane_border, status_line, steps_line, top_line};
use crate::form::Known;
use crate::parts::{Button, control, edge_hint, foot, titled};
use crate::talk::{self, Phase, Talk, TalkHits, buttons_with, can_start, is_talking};
use crate::text::width;
use crate::theme::{Hue, Theme};

/// What was drawn of the conversation.
pub(crate) struct Drawn {
    /// The last row in the frame, with an empty one above it for a message.
    pub(crate) last: Rect,
    /// Where the cursor of the agent is, while the user types to it.
    pub(crate) cursor: Option<(u16, u16)>,
}

/// Draws the conversation of `app` over the faded `screen`. Draws nothing if there is
/// no room or no conversation is open.
pub(crate) fn draw(
    app: &mut App,
    now: SystemTime,
    canvas: &mut Canvas<'_>,
    screen: Rect,
) -> Option<Drawn> {
    let look = app.look();
    let theme = look.theme;
    let talk = app.talk.as_ref()?;
    let overview = app.spaces.shown().live.task(talk.task)?;
    let frame = frame_in(screen, app.layout == Layout::List, &app.spaces.shown().link);
    if frame.width < 4 || frame.height < 4 {
        return None;
    }
    let hue = match talk.phase {
        Phase::Ended => hue_of(overview),
        _ => Hue::Mauve,
    };
    canvas.fill(frame, theme.ground(Hue::Ground));
    let mut canvas = canvas.within(frame);
    canvas.frame(frame, &THICK, theme.edge(hue));
    let place = mark(overview);
    let run = match app.known(talk.task) {
        Known::Results(results) => Some(results.details.runs).filter(|&runs| runs > 1),
        Known::Reading | Known::Failed(_) => None,
    };
    let buttons = &mut app.hits.buttons;
    let about = (place, hue, run);
    let cross = top_line(&mut canvas, frame, overview, about, now, look, buttons);

    let inner = Rect {
        x: frame.x + 1,
        y: frame.y + 1,
        width: frame.width - 2,
        height: frame.height - 2,
    };
    let mut canvas = canvas.within(inner);
    let row = |y| Rect {
        y,
        height: 1,
        ..inner
    };
    let (status, hue, next) = status(app, overview, now);
    steps_line(&mut canvas, row(inner.y), overview, &status.next, theme);
    let buttons = &mut app.hits.buttons;
    let status_row = row(inner.y + 1);
    let next = next.as_slice();
    status_line(&mut canvas, status_row, &status, (hue, next), look, buttons);

    let area = Rect {
        y: inner.y + 2,
        height: inner.height.saturating_sub(4),
        ..inner
    };
    let title = match talk.phase {
        Phase::Waiting => "the agent has not started",
        Phase::Typing | Phase::Finishing => "the terminal of the agent",
        Phase::Beside => "the terminal of the agent, i to type",
        Phase::Ended => "the conversation has ended",
    };
    let is_typing = talk.phase == Phase::Typing;
    let border = if is_typing { &THICK } else { &THIN };
    let line = pane_border(theme, is_typing, Hue::Mauve);
    let title = (title, theme.bold(Hue::Mauve));
    titled(&mut canvas, area, border, line, title);
    let inside = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    };
    let agent = talk.parser.screen();
    draw_screen(&mut canvas.within(inside), theme, inside, agent);
    let back = agent.scrollback();
    if back > 0 {
        edge_hint(&mut canvas, area, &format!("↓ {back} more"), theme);
    }
    let (row_at, column) = agent.cursor_position();
    let at = (inside.x + column, inside.y + row_at);
    let is_shown = is_typing && back == 0 && !agent.hide_cursor();
    let cursor = Some(at).filter(|&at| is_shown && inside.contains(at.into()));

    let last = row(inner.bottom() - 1);
    if inner.height > 2 && !matches!(app.bottom, Bottom::Command(_)) {
        let (all, moves) = keys_of(app, overview);
        foot(&mut canvas, look, last, &all, moves, &mut app.hits.buttons);
    }
    app.hits.talk = Some(TalkHits {
        frame,
        cross,
        screen: inside,
    });
    Some(Drawn { last, cursor })
}

/// Where the conversation stands, in which color, and what the user can say about it.
fn status(app: &App, overview: &TaskOverview, now: SystemTime) -> (Status, Hue, Vec<Button>) {
    let next = "finish goes on to the gates";
    let of_task = || {
        let details = app.details.as_ref();
        details.map(|details| Status::of(overview, details, &app.spaces.shown().looked, now))
    };
    let talk = app.talk.as_ref();
    // The task is still Running until the changes are committed.
    let ends = talk.is_some_and(|talk| matches!(talk.phase, Phase::Finishing | Phase::Ended));
    let ends = ends && is_talking(overview);
    let runs = |talk: &&Talk| ends || talk.is_open();
    let Some(talk) = talk.filter(runs) else {
        let status = of_task().unwrap_or(Status {
            mark: mark(overview),
            name: "",
            more: String::new(),
            next: String::new(),
        });
        return (status, hue_of(overview), Vec::new());
    };
    let is_decided = app.is_decided(overview);
    let button = |key, label: [&'static str; 2], name: &'static str| {
        Button::new(
            KeyCode::Char(key),
            label[usize::from(talk.phase == Phase::Typing)],
            name,
        )
    };
    let (mark, name, more, hue, button) = if ends {
        let more = "its changes are committed, and then the gates run";
        ("▸", "the session ends", more.to_owned(), Hue::Mauve, None)
    } else if is_decided {
        let button = button('f', ["f", "ctrl+g f"], "finish and check");
        let more = match talk.changed {
            Some(files) => changed(files),
            None => String::new(),
        };
        ("✓", "decided", more, Hue::Green, Some(button))
    } else {
        let button = button('a', ["a", "ctrl+g a"], "it is decided");
        if talk.works(now) {
            ("▸", "working", String::new(), Hue::Mauve, Some(button))
        } else {
            let more = match talk.changed {
                Some(files) => format!("your turn, {}", changed(files)),
                None => "your turn".to_owned(),
            };
            ("?", "undecided", more, Hue::Yellow, Some(button))
        }
    };
    let status = Status {
        mark,
        name,
        more,
        next: next.to_owned(),
    };
    (status, hue, button.into_iter().collect())
}

fn changed(files: u64) -> String {
    match files {
        0 => "nothing changed yet".to_owned(),
        1 => "1 file changed".to_owned(),
        files => format!("{files} files changed"),
    }
}

/// What can be done now, and the keys that only move.
fn keys_of(app: &App, overview: &TaskOverview) -> (Vec<Button>, &'static str) {
    let talk = app.talk.as_ref().filter(|talk| talk.is_open());
    if talk.is_some_and(|talk| talk.phase == Phase::Typing) {
        let all = vec![
            Button::new(control('g'), "ctrl+g", "stop typing"),
            Button::new(KeyCode::Char('f'), "/exit", "finish and check"),
        ];
        return (all, "other keys go to the agent");
    }
    let mut all = vec![Button::new(KeyCode::Char(' '), "space", "keys")];
    if talk.is_some() {
        all.extend([
            Button::new(KeyCode::Char('i'), "i", "type"),
            Button::new(KeyCode::Char('f'), "f", "finish"),
        ]);
    }
    all.push(Button::new(KeyCode::Char('q'), "q", "back"));
    let start = talk::button(overview).filter(|_| can_start(overview));
    all.extend(buttons_with(start, &Action::offered(overview)));
    (all, "j k scroll")
}

/// Draws what the agent has on its `screen`.
fn draw_screen(canvas: &mut Canvas<'_>, theme: Theme, area: Rect, screen: &Screen) {
    let (rows, columns) = screen.size();
    for row in 0..rows.get().min(area.height) {
        for column in 0..columns.get().min(area.width) {
            let Some(cell) = screen.cell(row, column) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (x, y) = (area.x + column, area.y + row);
            canvas.put(x, y, symbol(cell), style(theme, cell));
        }
    }
}

/// What to draw for `cell`, which is as wide as the agent expects. The parser and the
/// UI can disagree about a cluster of several code points.
fn symbol(cell: &Cell) -> &str {
    let room = if cell.is_wide() { 2 } else { 1 };
    let whole = cell.contents();
    let first = whole
        .chars()
        .next()
        .map_or("", |char| &whole[..char.len_utf8()]);
    let fits = [whole, first].into_iter().find(|text| width(text) == room);
    fits.unwrap_or(if room == 2 { "  " } else { " " })
}

/// The look that the agent gave to `cell`. Its usual colors are those of the UI, and
/// the first 16 those of the terminal. Without colors, only the rest is left.
fn style(theme: Theme, cell: &Cell) -> Style {
    let usual = theme.ground(Hue::Ground);
    let (mut fg, mut bg) = (usual.fg, usual.bg);
    if theme.has_colors() {
        fg = color(cell.fgcolor()).or(fg);
        bg = color(cell.bgcolor()).or(bg);
    }
    let modifiers = [
        (cell.bold(), Modifier::BOLD),
        (cell.dim(), Modifier::DIM),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
    ];
    let modifiers = modifiers.into_iter().filter(|(is_set, _)| *is_set);
    Style {
        fg,
        bg,
        add_modifier: modifiers.map(|(_, modifier)| modifier).collect(),
        ..Style::new()
    }
}

fn color(color: vt100::Color) -> Option<Color> {
    match color {
        vt100::Color::Default => None,
        vt100::Color::Idx(index) => Some(Color::Indexed(index)),
        vt100::Color::Rgb(red, green, blue) => Some(Color::Rgb(red, green, blue)),
    }
}
