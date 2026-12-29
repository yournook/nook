//! Drawing the conversation with a lead: one frame, with the terminal of the lead between the rows
//! of Nook.

use nook_client::clock::Now;
use nook_client::text::one_line;
use nook_core::protocol::{Lead, LeadState, LeadTask};
use nook_core::ui_settings::{KeyAction, Keys, Window};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

use crate::app::App;
use crate::dialog::{frame_in, pager_rows, still_in};
use crate::keys::{Press, after_typing, moving};
use crate::lead_notes::{lines, news};
use crate::lead_talk::{LeadTalk, Over, Phase};
use crate::parts::{Button, columns, control};
use crate::select::{Place, Selection};
use crate::talk_to::entry_of;
use crate::talk_view::{Drawn, draw_screen};
use crate::text::{fit, width};
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// The mark and the color of what a lead does, in the list of projects and in its conversation.
pub(crate) fn mark(state: LeadState) -> (&'static str, Hue) {
    match state {
        LeadState::Waiting => ("◇", Hue::Dim),
        LeadState::Answered | LeadState::Asking => ("●", Hue::Mauve),
        LeadState::Working => ("▸", Hue::Blue),
    }
}

/// Draws the conversation with a lead over the faded `screen`. Draws nothing if there is no room or
/// none is open.
pub(crate) fn draw(app: &mut App, outer: &mut Ui<'_>, screen: Rect) -> Option<Drawn> {
    let state = app.state_of_lead(&app.lead.as_ref()?.of);
    let link = app.spaces.shown().link.clone();
    let has_board = app.spaces.has(&entry_of(&app.lead.as_ref()?.of));
    let lead = app.lead.as_mut()?;
    let frame = frame_in(screen, app.layout, &link)?;
    let now = Now {
        at: app.clock,
        zone: &app.zone,
    };
    let keys = &app.settings.keys().on(Window::Lead);
    lead.write(lines(lead, &app.machine, keys, has_board, now));
    let (kind, label) = (lead.of.kind(), one_line(&lead.label));
    // The mark, the line of the frame, the help, and the cross keep their places.
    let title = format!("◆  the lead of the {kind} {label}");
    let title = fit(&title, usize::from(frame.width).saturating_sub(16));
    let mut body = outer.window(screen, frame, (&title, Hue::Mauve));
    let last = body.row(body.height - 1);
    let mut ui = outer.within(body);
    top_row(&mut ui, body.take_top(1).inset(), lead.lead.as_ref());
    let news = news(lead, &app.machine, now);
    state_row(&mut ui, body.take_top(1).inset(), (lead, keys), state, news);
    let mut below = body.take_bottom(ui.last_rows());
    // It keeps its size while the notes are shown in its place.
    ui.hits.push((body, Does::Text(Place::Agent)));
    let mut selection = app.selection.as_mut();
    let mut cursor = None;
    let more;
    if lead.shows_notes {
        ui.fill(body, Hue::Ground);
        ui.hits.push((body, Does::Changes));
        let still = still_in(&mut selection, Place::Changes);
        let (pager, span) = still.unwrap_or((&mut lead.notes, None));
        ui.hits.push((body.inset(), Does::Text(Place::Changes)));
        more = pager_rows(&mut ui.within(body), body, pager, (None, span));
    } else {
        (cursor, more) = draw_terminal(&mut ui, body, lead, selection);
    }
    let made = lead.lead.as_ref().map_or(&[][..], |lead| &lead.tasks);
    let row = below.take_top(1).inset();
    if let Some(task) = made.last() {
        let text = task_row(task, made.len() - 1, row.width.into());
        ui.put(row, &text, ui.theme().fg(Hue::Green));
    }
    // A frame without a body has how it stands in the last row.
    if frame.height > 4 {
        let (all, moves) = keys_of(lead, keys);
        ui.hints(last, &all, &moves);
    }
    // This is on the frame, and not inside it.
    outer.hint(frame, &more);
    Some(Drawn { last, cursor })
}

/// Draws the terminal of the lead. Returns where its cursor is, if the user types, and how much
/// is below what is shown.
fn draw_terminal(
    ui: &mut Ui<'_>,
    area: Rect,
    lead: &LeadTalk,
    selection: Option<&mut Selection>,
) -> (Option<(u16, u16)>, String) {
    let still = selection.and_then(Selection::agent);
    let (screen, marks) = still.unwrap_or_else(|| (lead.parser.screen(), Vec::new()));
    let theme = ui.theme();
    draw_screen(&mut ui.canvas.within(area), theme, area, (screen, &marks));
    let more = match screen.scrollback() {
        0 => String::new(),
        back => format!("↓ {back} more"),
    };
    let (row, column) = screen.cursor_position();
    let at = (area.x + column, area.y + row);
    let is_shown = lead.phase == Phase::Typing && more.is_empty() && !screen.hide_cursor();
    let cursor = Some(at).filter(|&at| is_shown && area.contains(at.into()));
    (cursor, more)
}

/// `reads app, api +2 more`, in `room` columns. The first name is always there, if only its
/// beginning.
fn reads(names: &[String], room: usize) -> String {
    let with = |count: usize| {
        let more = match names.len() - count {
            0 => String::new(),
            more => format!(" +{more} more"),
        };
        (names[..count].join(", "), more)
    };
    let all = (1..=names.len()).rev().map(with);
    let fits = |(shown, more): &(String, String)| 6 + width(shown) + width(more) <= room;
    let mut all = all.peekable();
    let Some((shown, more)) = all
        .find(fits)
        .or_else(|| (!names.is_empty()).then(|| with(1)))
    else {
        return String::new();
    };
    let shown = fit(&shown, room.saturating_sub(6 + width(&more)));
    format!("reads {shown}{more}")
}

/// What the lead reads, and that it changes nothing itself. What it may do without being asked has to be
/// known, so that takes the place of the other two, and what does not fit is in the notes.
fn top_row(ui: &mut Ui<'_>, mut row: Rect, lead: Option<&Lead>) {
    const NOTHING: &str = "changes nothing itself";
    let theme = ui.theme();
    // Until it has started, nobody knows.
    let copies = lead.map_or(&[][..], |lead| &lead.copies);
    let readable = copies.iter().filter(|copy| copy.commit.is_some());
    let names: Vec<String> = readable.map(|copy| one_line(&copy.label)).collect();
    let cannot = lead.is_some_and(|lead| !lead.can_make_tasks);
    let does = lead
        .map_or_else(Vec::new, |lead| lead.may.does())
        .join(" · ");
    let more = if cannot {
        "cannot make a task now"
    } else if does.is_empty() {
        "makes a task when you ask"
    } else {
        &does
    };
    let whole = format!("{NOTHING} · {more}");
    let wanted = columns(&reads(&names, usize::MAX));
    // That it cannot make a task has to be known, and the rest of the names is in the notes.
    let right = if cannot || row.width >= columns(&whole) + 2 + wanted {
        whole
    } else if does.is_empty() {
        NOTHING.to_owned()
    } else {
        does
    };
    ui.put_last(&mut row, &right, theme.fg(Hue::Dim));
    row.take_right(2);
    let text = reads(&names, row.width.into());
    ui.put(row, &text, theme.fg(Hue::Text));
}

/// How the conversation stands.
fn stands(lead: &LeadTalk, state: Option<LeadState>) -> (String, Hue) {
    let (text, hue) = match &lead.phase {
        _ if lead.is_clearing => ("clearing the conversation…", Hue::Yellow),
        Phase::Over(Over::Refused(_)) => ("did not start", Hue::Red),
        Phase::Over(Over::Ended) => ("its program has ended", Hue::Yellow),
        Phase::Over(Over::Replaced) => ("this conversation is over", Hue::Yellow),
        Phase::Over(Over::Cleared(_)) => ("cleared", Hue::Green),
        _ if lead.is_lost() => ("no way to the lead, trying again", Hue::Red),
        Phase::Starting | Phase::Attaching => ("the lead starts…", Hue::Dim),
        Phase::Typing | Phase::Beside => {
            let Some(state) = state else {
                return (String::new(), Hue::Dim);
            };
            let (mark, hue) = mark(state);
            let does = match state {
                LeadState::Waiting => "waits for you",
                LeadState::Answered => "answered",
                LeadState::Asking => "asks you",
                LeadState::Working => "works",
            };
            return (format!("{mark} {does}"), hue);
        }
    };
    (text.to_owned(), hue)
}

/// How the conversation stands, and before that the newest thing that a person has to know. The
/// rest is in the notes.
fn state_row(
    ui: &mut Ui<'_>,
    mut row: Rect,
    (lead, keys): (&LeadTalk, &Keys),
    state: Option<LeadState>,
    news: Option<(String, usize)>,
) {
    let theme = ui.theme();
    let (text, hue) = stands(lead, state);
    ui.put_last(&mut row, &text, theme.fg(hue));
    row.take_right(2);
    // While it starts, no key shows them.
    let is_hidden = !lead.shows_notes && !lead.is_starting();
    if let Some((newest, count)) = news.filter(|_| is_hidden) {
        let plural = if count == 1 { "" } else { "s" };
        let label = after_typing(keys, KeyAction::OtherPart, lead.phase == Phase::Typing);
        let does = Press::Do(KeyAction::OtherPart);
        let button = Button::new(does, label, format!("{count} note{plural}"));
        let used = ui.buttons(row, &[button]);
        row.take_left(used);
        ui.put(row, &newest, theme.fg(Hue::Yellow));
    }
}

/// The line of a task that the lead has made, in `room` columns, with how many it made before. The
/// number and the state are never cut off.
fn task_row(task: &LeadTask, before: usize, room: usize) -> String {
    let more = match before {
        0 => String::new(),
        before => format!(" · +{before} before"),
    };
    let named = |label: &str, title: &str| {
        let (label, title) = (label.to_owned(), title.to_owned());
        let cut = LeadTask {
            label,
            title,
            ..task.clone()
        };
        cut.line() + &more
    };
    let (label, title) = (one_line(&task.label), one_line(&task.title));
    let label = fit(&label, room / 4);
    let left = room.saturating_sub(width(&named(&label, "")));
    named(&label, &fit(&title, left))
}

/// What can be done now, and what is said beside that.
fn keys_of(lead: &LeadTalk, keys: &Keys) -> (Vec<Button>, String) {
    if lead.phase == Phase::Typing {
        let all = vec![
            Button::new(control('g'), "ctrl+g", "stop typing"),
            Button::new(KeyCode::Enter, "enter", "send"),
        ];
        let can_make_tasks = lead.lead.as_ref().is_some_and(|lead| lead.can_make_tasks);
        let says = if can_make_tasks {
            "“make it a task” and it is queued"
        } else {
            "other keys go to the lead"
        };
        return (all, says.to_owned());
    }
    if lead.is_starting() {
        return (
            vec![Button::new(KeyCode::Esc, "esc", "back")],
            String::new(),
        );
    }
    let mut all = vec![Button::of(keys, KeyAction::Menu, "keys")];
    all.extend(can_do(lead, keys));
    all.push(Button::of(keys, KeyAction::Back, "back"));
    let moves = moving(keys, [KeyAction::Down, KeyAction::Up], "scroll");
    (all, moves)
}

/// The keys that do something with the conversation now.
fn can_do(lead: &LeadTalk, keys: &Keys) -> Vec<Button> {
    let goes_on = match &lead.phase {
        _ if lead.is_clearing => None,
        Phase::Starting | Phase::Attaching | Phase::Typing => None,
        Phase::Beside => Some("type"),
        Phase::Over(Over::Refused(_)) => Some("try again"),
        Phase::Over(Over::Ended) => Some("start again"),
        Phase::Over(Over::Replaced) => Some("go to the next one"),
        Phase::Over(Over::Cleared(_)) => Some("begin a new one"),
    };
    let mut all = Vec::new();
    all.extend(goes_on.map(|name| Button::of(keys, KeyAction::Talk, name)));
    let other = if lead.shows_notes {
        "terminal"
    } else {
        "notes"
    };
    all.push(Button::of(keys, KeyAction::OtherPart, other));
    if lead.can_be_cleared() {
        all.push(Button::of(keys, KeyAction::Clear, "clear"));
    }
    all
}

#[cfg(test)]
mod tests;
