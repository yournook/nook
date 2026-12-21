//! Drawing the conversation with an interactive agent and what it has changed, in place
//! of the details of its task.

use std::ops::Range;
use std::time::SystemTime;

use nook_core::subscription::TaskOverview;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use vt100::{Cell, Screen};

use crate::action::Action;
use crate::app::{App, Bottom, Layout};
use crate::canvas::{Canvas, THICK, THIN};
use crate::card::Standing;
use crate::details::Status;
use crate::dialog::{
    frame_in, pager_rows, pane_border, status_line, steps_line, still_in, text_in, top_line,
};
use crate::form::Known;
use crate::motion::Mark;
use crate::number::link_in_reason;
use crate::parts::{Button, control, edge_hint, foot, titled};
use crate::select::{Place, Selection};
use crate::talk::{self, END, Part, Phase, Talk, buttons_with, can_start, is_talking};
use crate::text::{width, wrap};
use crate::theme::{Hue, Theme};
use crate::ui::Does;

/// How much of the width the terminal takes if the changes are beside it.
const TERMINAL_PERCENT: u32 = 52;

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
        Phase::Ended => Standing::of(overview).hue,
        _ => Hue::Mauve,
    };
    canvas.fill(frame, theme.ground(Hue::Ground));
    let mut canvas = canvas.within(frame);
    canvas.frame(frame, &THICK, theme.edge(hue));
    let place = look.motion.symbol(Standing::of(overview).mark);
    let run = match app.known(talk.task) {
        Known::Results(results) => Some(results.details.runs).filter(|&runs| runs > 1),
        Known::Reading | Known::Failed(_) => None,
    };
    let hits = &mut app.hits.places;
    hits.extend([(screen, Does::Close), (frame, Does::Nothing)]);
    let about = (place, hue, run);
    top_line(&mut canvas, frame, overview, about, now, look, hits);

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
    steps_line(&mut canvas, row(inner.y), overview, &status.next, look);
    let hits = &mut app.hits.places;
    let status_row = row(inner.y + 1);
    let next = next.as_slice();
    let more = status_line(&mut canvas, status_row, &status, (hue, next), look, hits);
    link_in_reason(&mut canvas, look, more.at(), overview, hits);

    let area = Rect {
        y: inner.y + 2,
        height: inner.height.saturating_sub(4),
        ..inner
    };
    let part = talk.part(app.layout);
    let (terminal, changes) = match app.layout {
        Layout::Columns => {
            let (terminal, changes) = beside(area);
            (terminal, Some(changes))
        }
        Layout::List => (area, (part == Part::Changes).then_some(area)),
    };
    // It keeps its size while the changes are shown in its place.
    let hits = &mut app.hits.places;
    hits.push((inside(terminal), Does::Text(Place::Agent)));
    let cursor = if changes == Some(terminal) {
        None
    } else {
        let has_the_keys = changes.is_some() && part == Part::Terminal;
        let selection = app.selection.as_mut();
        draw_terminal(&mut canvas, terminal, talk, selection, has_the_keys, theme)
    };

    let last = row(inner.bottom() - 1);
    if inner.height > 2 && !matches!(app.bottom, Bottom::Command(_)) {
        let (all, moves) = keys_of(app, overview, part);
        foot(&mut canvas, look, last, &all, moves, &mut app.hits.places);
    }
    if let (Some(area), Some(talk)) = (changes, &mut app.talk) {
        let (is_chosen, selection) = (part == Part::Changes, app.selection.as_mut());
        let text = draw_changes(&mut canvas, area, talk, selection, is_chosen, theme);
        let hits = &mut app.hits.places;
        hits.push((area, Does::Changes));
        hits.extend(text.map(|text| (text, Does::Text(Place::Changes))));
    }
    Some(Drawn { last, cursor })
}

/// The places of the terminal and of the changes next to it.
fn beside(area: Rect) -> (Rect, Rect) {
    let width = u32::from(area.width) * TERMINAL_PERCENT / 100;
    let width = u16::try_from(width).unwrap_or(area.width);
    let terminal = Rect { width, ..area };
    let changes = Rect {
        x: area.x + width + 1,
        width: area.width.saturating_sub(width + 1),
        ..area
    };
    (terminal, changes)
}

/// What is inside the border of `area`.
fn inside(area: Rect) -> Rect {
    Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

/// Draws the terminal of the agent. Returns where its cursor is, if the user types.
fn draw_terminal(
    canvas: &mut Canvas<'_>,
    area: Rect,
    talk: &Talk,
    selection: Option<&mut Selection>,
    has_the_keys: bool,
    theme: Theme,
) -> Option<(u16, u16)> {
    let title = match talk.phase {
        Phase::Waiting => "the agent has not started",
        Phase::Typing | Phase::Finishing => "the terminal of the agent",
        Phase::Beside => "the terminal of the agent, i to type",
        Phase::Ended => "the conversation has ended",
    };
    let is_typing = talk.phase == Phase::Typing;
    let (border, line) = if is_typing {
        (&THICK, theme.edge(Hue::Mauve))
    } else {
        (&THIN, pane_border(theme, has_the_keys, Hue::Blue))
    };
    let title = (title, theme.bold(Hue::Mauve));
    titled(canvas, area, border, line, title);
    let inside = inside(area);
    let still = selection.and_then(Selection::agent);
    let (agent, marks) = still.unwrap_or_else(|| (talk.parser.screen(), Vec::new()));
    draw_screen(&mut canvas.within(inside), theme, inside, (agent, &marks));
    let back = agent.scrollback();
    if back > 0 {
        edge_hint(canvas, area, &format!("↓ {back} more"), theme);
    }
    let (row, column) = agent.cursor_position();
    let at = (inside.x + column, inside.y + row);
    let is_shown = is_typing && back == 0 && !agent.hide_cursor();
    Some(at).filter(|&at| is_shown && inside.contains(at.into()))
}

/// Draws what the agent has changed. `is_chosen` is whether the keys are for it while
/// the user does not type. Returns where their text is, if there is one.
fn draw_changes(
    canvas: &mut Canvas<'_>,
    area: Rect,
    talk: &mut Talk,
    mut selection: Option<&mut Selection>,
    is_chosen: bool,
    theme: Theme,
) -> Option<Rect> {
    let has_ended = talk.phase == Phase::Ended;
    let name = if has_ended {
        "changes"
    } else {
        "changes so far"
    };
    let title = match talk.changed() {
        None => name.to_owned(),
        Some(1) => format!("{name}  1 file"),
        Some(files) => format!("{name}  {files} files"),
    };
    let has_the_keys = is_chosen && talk.phase != Phase::Typing;
    let line = pane_border(theme, has_the_keys, Hue::Blue);
    titled(canvas, area, &THIN, line, (&title, theme.bold(Hue::Blue)));
    let inside = inside(area);
    let said = match talk.changes_failure() {
        Some(failure) => Some(failure.to_owned()),
        None if talk.changes.total().is_none() => Some("Reading the changes…".to_owned()),
        None => None,
    };
    if let Some(said) = said {
        let room = usize::from(inside.width).saturating_sub(2);
        let lines = wrap(&said, room, usize::from(inside.height));
        for (line, y) in lines.iter().zip(inside.y..) {
            canvas.put(inside.x + 1, y, line, theme.fg(Hue::Dim));
        }
        return None;
    }
    let (pager, span) = match still_in(&mut selection, Place::Changes) {
        Some(still) => still,
        None => (talk.changes.pager()?, None),
    };
    let hint = pager_rows(canvas, inside, pager, (None, span), theme);
    edge_hint(canvas, area, &hint, theme);
    Some(text_in(inside))
}

/// Where the conversation stands, in which color, and what the user can say about it.
fn status(app: &App, overview: &TaskOverview, now: SystemTime) -> (Status, Hue, Vec<Button>) {
    let next = "next: the gates";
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
            mark: Standing::of(overview).mark,
            name: "",
            more: String::new(),
            next: String::new(),
        });
        return (status, Standing::of(overview).hue, Vec::new());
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
        let name = "the session ends";
        (Mark::Runs, name, more.to_owned(), Hue::Mauve, None)
    } else if is_decided {
        let button = button('f', ["f", "ctrl+g f"], END);
        let more = match talk.changed() {
            Some(files) => changed(files),
            None => String::new(),
        };
        let mark = Mark::Still("✓");
        (mark, "decided", more, Hue::Green, Some(button))
    } else {
        let button = button('a', ["a", "ctrl+g a"], "it is decided");
        if talk.works(now) {
            let more = String::new();
            (Mark::Runs, "working", more, Hue::Mauve, Some(button))
        } else {
            let more = match talk.changed() {
                Some(files) => format!("your turn, {}", changed(files)),
                None => "your turn".to_owned(),
            };
            let mark = Mark::Still("?");
            (mark, "undecided", more, Hue::Yellow, Some(button))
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
fn keys_of(app: &App, overview: &TaskOverview, part: Part) -> (Vec<Button>, &'static str) {
    let talk = app.talk.as_ref().filter(|talk| talk.is_open());
    if talk.is_some_and(|talk| talk.phase == Phase::Typing) {
        let all = vec![
            Button::new(control('g'), "ctrl+g", "stop typing"),
            Button::new(KeyCode::Char('f'), "type /exit", END),
        ];
        let others = match app.layout {
            Layout::Columns => "other keys go to the agent",
            // 80 columns have no room for more.
            Layout::List => "keys go to the agent",
        };
        return (all, others);
    }
    let mut all = vec![Button::new(KeyCode::Char(' '), "space", "keys")];
    if talk.is_some() {
        all.extend([
            Button::new(KeyCode::Char('i'), "i", "type"),
            Button::new(KeyCode::Char('f'), "f", END),
        ]);
    }
    all.push(Button::new(KeyCode::Char('q'), "q", "back"));
    let other = part.other().name();
    let moves = match app.layout {
        Layout::Columns if part == Part::Terminal => "j k scroll the terminal",
        Layout::Columns => "j k scroll the changes",
        Layout::List => "j k scroll",
    };
    all.push(Button::new(KeyCode::Char('d'), "d", other));
    let start = talk::button(overview).filter(|_| can_start(overview));
    all.extend(buttons_with(start, &Action::offered(overview)));
    (all, moves)
}

/// Draws what the agent has on its `screen`. `marks` has the cells of each row that are
/// selected, if any are.
fn draw_screen(
    canvas: &mut Canvas<'_>,
    theme: Theme,
    area: Rect,
    (screen, marks): (&Screen, &[Range<usize>]),
) {
    let (rows, columns) = screen.size();
    for row in 0..rows.get().min(area.height) {
        let marked = marks.get(usize::from(row));
        for column in 0..columns.get().min(area.width) {
            let Some(cell) = screen.cell(row, column) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let (x, y) = (area.x + column, area.y + row);
            let is_marked = marked.is_some_and(|marked| marked.contains(&usize::from(column)));
            let style = if is_marked {
                theme.selected()
            } else {
                style(theme, cell)
            };
            canvas.put(x, y, symbol(cell), style);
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
