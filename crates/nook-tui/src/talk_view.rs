use std::ops::Range;

use nook_client::clock::Now;
use nook_protocol::task::Task;
use nook_words::say;

use crate::app::{App, Bottom, Layout};
use crate::canvas::{Canvas, THICK, THIN};
use crate::card::standing;
use crate::details::Status;
use crate::dialog::{Head, Title, frame_in, pager_rows, pane_border, still_in, window};
use crate::form::Known;
use crate::keys::{Press, after_typing, goes_on, moving};
use crate::motion::Mark;
use crate::parts::{Button, control};
use crate::select::{Place, Selection};
use crate::talk::{self, Part, Phase, Talk, buttons_with, end};
use crate::text::{sentence, width};
use crate::theme::{Hue, Theme};
use crate::ui::{Area, Does, Ui};
use nook_client::ui_settings::{KeyAction, Window};

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use vt100::{Cell, Screen};

const TERMINAL_PERCENT: u32 = 52;

pub(crate) struct Drawn {
    pub(crate) last: Rect,
    /// Where the cursor of the agent is, while the user types to it.
    pub(crate) cursor: Option<(u16, u16)>,
}

/// Draws nothing if there is no room or no conversation is open.
pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) -> Option<Drawn> {
    let talk = app.talk.as_ref()?;
    let space = app.spaces.shown();
    let overview = space.live.task(talk.task)?;
    let frame = frame_in(screen, app.layout, &space.link)?;
    let (mark, hue) = standing(overview);
    let run = match app.known(talk.task) {
        Known::Results(results) => Some(results.details.runs).filter(|&runs| runs > 1),
        Known::Reading | Known::Failed(_) => None,
    };
    let (status, status_hue, next) = status(app, overview, app.now());
    let head = Head {
        title: Title {
            overview,
            project: app.names(space),
            place: ui.look.motion.symbol(mark).to_owned(),
            run,
            hue: match talk.phase {
                Phase::Ended => hue,
                _ => Hue::Mauve,
            },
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
        let types = goes_on(&app.settings.keys().on(Window::Talk));
        let title = title_of(talk, &types);
        let selection = app.selection.as_mut();
        let ui = &mut ui.within(body);
        draw_terminal(ui, terminal, &title, talk, selection, has_the_keys)
    };
    // A frame without a body has its status in the last row.
    if frame.height > 4 && !matches!(app.bottom, Bottom::Command(_)) {
        let (all, moves) = keys_of(app, overview, part);
        ui.hints(last, &all, &moves);
    }
    if let (Some(area), Some(talk)) = (changes, &mut app.talk) {
        let is_chosen = part == Part::Changes;
        let selection = app.selection.as_mut();
        draw_changes(&mut ui.within(body), area, talk, selection, is_chosen);
    }
    Some(Drawn { last, cursor })
}

fn beside(area: Rect) -> (Rect, Rect) {
    let width = u32::from(area.width) * TERMINAL_PERCENT / 100;
    let mut changes = area;
    let terminal = changes.take_left(u16::try_from(width).unwrap_or(area.width));
    changes.take_left(1);
    (terminal, changes)
}

fn title_of(talk: &Talk, types: &str) -> String {
    let title = match talk.phase {
        Phase::Waiting => say!("The agent has not started"),
        _ if talk.lost.is_some() => say!("No way to the agent, trying again"),
        Phase::Typing | Phase::Finishing => say!("The terminal of the agent"),
        Phase::Beside => return say!("The terminal of the agent, {key} to type", key = types),
        Phase::Ended => say!("The conversation has ended"),
    };
    title.to_owned()
}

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
        ui.hint(area, &format!("↓ {}", say!("{count} more", count = back)));
    }
    let (row, column) = agent.cursor_position();
    let at = (inside.x + column, inside.y + row);
    let is_shown = is_typing && back == 0 && !agent.hide_cursor();
    Some(at).filter(|&at| is_shown && inside.contains(at.into()))
}

/// `is_chosen` is whether the keys are for it while the user does not type.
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
        say!("Changes")
    } else {
        say!("Changes so far")
    };
    let title = match talk.changed() {
        None => name.to_owned(),
        Some(files) => {
            let count = say!(one "{count} file", many "{count} files", count = files);
            format!("{name}  {count}")
        }
    };
    let has_the_keys = is_chosen && talk.phase != Phase::Typing;
    let line = pane_border(theme, has_the_keys, Hue::Blue);
    let inside = ui.titled(area, (&THIN, line), (&title, Hue::Blue));
    let said = match talk.changes_failure() {
        Some(failure) => Some(sentence(failure)),
        None if talk.changes.total().is_none() => Some(say!("Reading the changes…").to_owned()),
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

fn status(app: &App, overview: &Task, now: Now<'_>) -> (Status, Hue, Option<Button>) {
    let next = say!("Next: the gates");
    let keys = &app.settings.keys().on(Window::Talk);
    let of_task = || {
        let details = app.details.as_ref();
        let looked = &app.spaces.shown().looked(overview.id);
        details.map(|details| Status::of(overview, details, looked, now, keys))
    };
    let talk = app.talk.as_ref();
    // The task is still Running until the changes are committed.
    let ends = talk.is_some_and(|talk| matches!(talk.phase, Phase::Finishing | Phase::Ended));
    let ends = ends && overview.is_talking();
    let runs = |talk: &&Talk| ends || talk.is_open();
    let Some(talk) = talk.filter(runs) else {
        let status = of_task().unwrap_or(Status {
            mark: standing(overview).0,
            name: String::new(),
            more: String::new(),
            next: String::new(),
        });
        return (status, standing(overview).1, None);
    };
    let is_decided = app.is_decided(overview);
    let button = |action, name: &'static str| {
        let label = after_typing(keys, action, talk.phase == Phase::Typing);
        Button::new(Press::Do(action), label, name)
    };
    let (mark, name, more, hue, button) = if ends {
        let more = say!("Its changes are committed, and then the gates run");
        let name = say!("The session ends");
        (Mark::Runs, name, more.to_owned(), Hue::Mauve, None)
    } else if is_decided {
        let button = button(KeyAction::Finish, end());
        let more = match talk.changed() {
            Some(files) => sentence(&changed(files)),
            None => String::new(),
        };
        let mark = Mark::Still("✓");
        (mark, say!("Decided"), more, Hue::Green, Some(button))
    } else {
        let button = button(KeyAction::Decided, say!("It is decided"));
        if talk.works(now.at) {
            let more = String::new();
            (Mark::Runs, say!("Working"), more, Hue::Mauve, Some(button))
        } else {
            let more = match talk.changed() {
                Some(files) => nook_words::list([say!("Your turn"), &changed(files)]),
                None => say!("Your turn").to_owned(),
            };
            let mark = Mark::Still("?");
            (mark, say!("Undecided"), more, Hue::Yellow, Some(button))
        }
    };
    let status = Status {
        mark,
        name: name.to_owned(),
        more,
        next: next.to_owned(),
    };
    (status, hue, button)
}

fn changed(files: u64) -> String {
    match files {
        0 => say!("nothing changed yet").to_owned(),
        files => say!(one "{count} file changed", many "{count} files changed", count = files),
    }
}

fn keys_of(app: &App, overview: &Task, part: Part) -> (Vec<Button>, String) {
    let talk = app.talk.as_ref().filter(|talk| talk.is_open());
    if talk.is_some_and(|talk| talk.phase == Phase::Typing) {
        let all = vec![
            Button::new(control('g'), "ctrl+g", say!("Stop typing")),
            Button::new(Press::Do(KeyAction::Finish), "type /exit", end()),
        ];
        let others = match app.layout {
            Layout::Columns => say!("Other keys go to the agent"),
            // 80 columns have no room for more.
            Layout::List => say!("Keys go to the agent"),
        };
        return (all, others.to_owned());
    }
    let keys = &app.settings.keys().on(Window::Talk);
    let mut all = vec![Button::of(keys, KeyAction::Menu, say!("More"))];
    if talk.is_some() {
        all.extend([
            Button::of(keys, KeyAction::Talk, say!("Type")),
            Button::of(keys, KeyAction::Finish, end()),
        ]);
    }
    all.push(Button::of(keys, KeyAction::Back, say!("Back")));
    let other = part.other().name();
    let scroll = match app.layout {
        Layout::Columns if part == Part::Terminal => say!("Scroll the terminal"),
        Layout::Columns => say!("Scroll the changes"),
        Layout::List => say!("Scroll"),
    };
    let moves = moving(keys, [KeyAction::Down, KeyAction::Up], scroll);
    all.push(Button::of(keys, KeyAction::OtherPart, other));
    let start = talk::button(overview, keys).filter(|_| app.offers_a_start(overview));
    all.extend(buttons_with(start, overview, &app.offers(overview), keys));
    (all, moves)
}

/// `marks` has the cells of each row that are selected.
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

/// As wide as the agent expects. The parser and the UI can disagree about a cluster of several code
/// points.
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

/// The usual colors are those of the UI, and the first 16 those of the terminal. Without colors,
/// only the rest of the look is left.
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
