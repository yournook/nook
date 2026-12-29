//! Drawing the conversation with an interactive agent and what it has changed, in place
//! of the details of its task.

use std::ops::Range;

use nook_client::clock::Now;
use nook_core::task::Task;
use nook_core::ui_settings::KeyAction;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use vt100::{Cell, Screen};

use crate::app::{App, Bottom, Layout};
use crate::canvas::{Canvas, THICK, THIN};
use crate::card::Standing;
use crate::details::Status;
use crate::dialog::{Head, frame_in, pager_rows, pane_border, still_in, window};
use crate::form::Known;
use crate::keys::label;
use crate::motion::Mark;
use crate::parts::{Button, control};
use crate::reach;
use crate::select::{Place, Selection};
use crate::talk::{self, END, Part, Phase, Talk, buttons_with, is_talking};
use crate::text::width;
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};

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
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Drawn> {
    let talk = app.talk.as_ref()?;
    let space = app.spaces.shown();
    let overview = space.live.task(talk.task)?;
    let frame = frame_in(screen, app.layout, &space.link)?;
    let Standing { mark, hue, .. } = Standing::of(overview);
    let (run, missing) = match app.known(talk.task) {
        Known::Results(results) => (
            Some(results.details.runs).filter(|&runs| runs > 1),
            reach::missing(&results.details),
        ),
        Known::Reading | Known::Failed(_) => (None, None),
    };
    let (status, status_hue, next) = status(app, overview, app.now());
    let head = Head {
        overview,
        project: app.names(space),
        place: ui.look.motion.symbol(mark).to_owned(),
        run,
        missing,
        hue: match talk.phase {
            Phase::Ended => hue,
            _ => Hue::Mauve,
        },
        status,
        status_hue,
        next,
    };
    let (body, last) = window(ui, screen, frame, &head, app.clock);

    let part = talk.part(app.layout);
    let (terminal, changes) = match app.layout {
        Layout::Columns => {
            let (terminal, changes) = beside(body);
            (terminal, Some(changes))
        }
        Layout::List => (body, (part == Part::Changes).then_some(body)),
    };
    // It keeps its size while the changes are shown in its place.
    ui.hits.push((terminal.inside(), Does::Text(Place::Agent)));
    let cursor = if changes == Some(terminal) {
        None
    } else {
        let has_the_keys = changes.is_some() && part == Part::Terminal;
        // Without a key of its own, `enter` still does it.
        let types = Some(label(app.settings.keys(), KeyAction::Talk));
        let types = types.filter(|key| !key.is_empty());
        let title = title_of(talk, types.as_deref().unwrap_or("enter"));
        let selection = app.selection.as_mut();
        let ui = &mut ui.within(body);
        draw_terminal(ui, terminal, &title, talk, selection, has_the_keys)
    };
    // A frame without a body has its status in the last row.
    if frame.height > 4 && !matches!(app.bottom, Bottom::Command(_)) {
        let (all, moves) = keys_of(app, overview, part);
        ui.hints(last, &all, moves);
    }
    if let (Some(area), Some(talk)) = (changes, &mut app.talk) {
        let is_chosen = part == Part::Changes;
        let selection = app.selection.as_mut();
        draw_changes(&mut ui.within(body), area, talk, selection, is_chosen);
    }
    Some(Drawn { last, cursor })
}

/// The places of the terminal and of the changes next to it.
fn beside(area: Rect) -> (Rect, Rect) {
    let width = u32::from(area.width) * TERMINAL_PERCENT / 100;
    let mut changes = area;
    let terminal = changes.take_left(u16::try_from(width).unwrap_or(area.width));
    changes.take_left(1);
    (terminal, changes)
}

/// What is said over the terminal, in which the key `types` begins to type.
fn title_of(talk: &Talk, types: &str) -> String {
    let title = match talk.phase {
        Phase::Waiting => "the agent has not started",
        _ if talk.lost.is_some() => "no way to the agent, trying again",
        Phase::Typing | Phase::Finishing => "the terminal of the agent",
        Phase::Beside => return format!("the terminal of the agent, {types} to type"),
        Phase::Ended => "the conversation has ended",
    };
    title.to_owned()
}

/// Draws the terminal of the agent. Returns where its cursor is, if the user types.
fn draw_terminal(
    ui: &mut Ui<'_>,
    area: Rect,
    title: &str,
    talk: &Talk,
    selection: Option<&mut Selection>,
    has_the_keys: bool,
) -> Option<(u16, u16)> {
    let theme = ui.theme();
    let is_typing = talk.phase == Phase::Typing;
    let line = if is_typing {
        (&THICK, theme.edge(Hue::Mauve))
    } else {
        (&THIN, pane_border(theme, has_the_keys, Hue::Blue))
    };
    let inside = ui.titled(area, line, (title, Hue::Mauve));
    let still = selection.and_then(Selection::agent);
    let (agent, marks) = still.unwrap_or_else(|| (talk.parser.screen(), Vec::new()));
    draw_screen(
        &mut ui.canvas.within(inside),
        theme,
        inside,
        (agent, &marks),
    );
    let back = agent.scrollback();
    if back > 0 {
        ui.hint(area, &format!("↓ {back} more"));
    }
    let (row, column) = agent.cursor_position();
    let at = (inside.x + column, inside.y + row);
    let is_shown = is_typing && back == 0 && !agent.hide_cursor();
    Some(at).filter(|&at| is_shown && inside.contains(at.into()))
}

/// Draws what the agent has changed. `is_chosen` is whether the keys are for it while
/// the user does not type.
fn draw_changes(
    ui: &mut Ui<'_>,
    area: Rect,
    talk: &mut Talk,
    mut selection: Option<&mut Selection>,
    is_chosen: bool,
) {
    let theme = ui.theme();
    ui.hits.push((area, Does::Changes));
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
    let inside = ui.titled(area, (&THIN, line), (&title, Hue::Blue));
    let said = match talk.changes_failure() {
        Some(failure) => Some(failure.to_owned()),
        None if talk.changes.total().is_none() => Some("Reading the changes…".to_owned()),
        None => None,
    };
    if let Some(said) = said {
        ui.put_lines(inside.inset(), &said, theme.fg(Hue::Dim));
        return;
    }
    let still = still_in(&mut selection, Place::Changes);
    let (pager, span) = match (still, talk.changes.pager()) {
        (Some(still), _) => still,
        (None, Some(pager)) => (pager, None),
        (None, None) => return,
    };
    ui.hits.push((inside.inset(), Does::Text(Place::Changes)));
    let hint = pager_rows(ui, inside, pager, (None, span));
    ui.hint(area, &hint);
}

/// Where the conversation stands, in which color, and what the user can say about it.
fn status(app: &App, overview: &Task, now: Now<'_>) -> (Status, Hue, Option<Button>) {
    let next = "next: the gates";
    let of_task = || {
        let details = app.details.as_ref();
        let (looked, keys) = (&app.spaces.shown().looked, app.settings.keys());
        details.map(|details| Status::of(overview, details, looked, now, keys))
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
        return (status, Standing::of(overview).hue, None);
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
        if talk.works(now.at) {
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
    (status, hue, button)
}

fn changed(files: u64) -> String {
    match files {
        0 => "nothing changed yet".to_owned(),
        1 => "1 file changed".to_owned(),
        files => format!("{files} files changed"),
    }
}

/// What can be done now, and the keys that only move.
fn keys_of(app: &App, overview: &Task, part: Part) -> (Vec<Button>, &'static str) {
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
    let keys = app.settings.keys();
    let mut all = vec![Button::of(keys, KeyAction::Menu, "keys")];
    if talk.is_some() {
        all.extend([
            Button::of(keys, KeyAction::Talk, "type"),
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
    let start = talk::button(overview, keys).filter(|_| app.offers_a_start(overview));
    all.extend(buttons_with(start, overview, &app.offers(overview), keys));
    (all, moves)
}

/// Draws what the agent has on its `screen`. `marks` has the cells of each row that are
/// selected, if any are.
pub(crate) fn draw_screen(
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
