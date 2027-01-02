use nook_client::text::one_line;
use nook_words::say;

use crate::app::App;
use crate::dialog::frame_in;
use crate::keys::moving;
use crate::lead_talk::{LeadTalk, Phase};
use crate::parts::{Button, control};
use crate::select::{Place, Selection};
use crate::talk_view::{Drawn, draw_screen};
use crate::text::fit;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use nook_client::ui_settings::{KeyAction, Keys, Window};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

/// Draws nothing if there is no room or no conversation is open.
pub(crate) fn draw(app: &mut App, outer: &mut Ui<'_>, screen: Rect) -> Option<Drawn> {
    let link = app.spaces.shown().link.clone();
    let behind = app.lead_is_behind();
    let lead = app.lead.as_deref()?;
    let frame = frame_in(screen, app.layout, &link)?;
    let keys = &app.settings.keys().on(Window::Lead);
    let label = one_line(&lead.label);
    // The mark, the line of the frame, the help, and the cross keep their places.
    let title = format!("◆  {}", say!("The lead of {name}", name = label));
    let title = fit(&title, usize::from(frame.width).saturating_sub(16));
    let mut body = outer.window(screen, frame, (&title, Hue::Mauve));
    let last = body.row(body.height - 1);
    let mut ui = outer.within(body);
    let (text, hue) = stands(lead);
    let mut row = body.take_top(1).inset();
    let style = ui.theme().fg(hue);
    ui.put_last(&mut row, text, style);
    if let Some(behind) = behind {
        row.take_right(2);
        let style = ui.theme().fg(Hue::Yellow);
        ui.put(row, &fit(&behind, row.width.into()), style);
    }
    body.take_bottom(ui.last_rows());
    ui.hits.push((body, Does::Text(Place::Agent)));
    let (cursor, more) = draw_terminal(&mut ui, body, lead, app.selection.as_mut());
    // A frame without a body has how it stands in the last row.
    if frame.height > 4 {
        let (all, moves) = keys_of(lead, keys);
        ui.hints(last, &all, &moves);
    }
    // This is on the frame, and not inside it.
    outer.hint(frame, &more);
    Some(Drawn { last, cursor })
}

/// Returns where the cursor is, if the user types, and how much is below what is shown.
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
        back => format!("↓ {}", say!("{count} more", count = back)),
    };
    let (row, column) = screen.cursor_position();
    let at = (area.x + column, area.y + row);
    let is_shown = lead.phase == Phase::Typing && more.is_empty() && !screen.hide_cursor();
    let cursor = Some(at).filter(|&at| is_shown && area.contains(at.into()));
    (cursor, more)
}

fn stands(lead: &LeadTalk) -> (&'static str, Hue) {
    match lead.phase {
        _ if lead.is_clearing => (say!("Clearing the conversation…"), Hue::Yellow),
        Phase::Ended => (say!("Its program has ended"), Hue::Yellow),
        _ if lead.is_lost() => (say!("No way to the lead, trying again"), Hue::Red),
        Phase::Starting | Phase::Attaching => (say!("The lead starts…"), Hue::Dim),
        Phase::Typing => (say!("You type to it"), Hue::Mauve),
        Phase::Beside => (say!("The lead goes on"), Hue::Dim),
    }
}

fn keys_of(lead: &LeadTalk, keys: &Keys) -> (Vec<Button>, String) {
    if lead.phase == Phase::Typing {
        let all = vec![
            Button::new(control('g'), "ctrl+g", say!("Stop typing")),
            Button::new(KeyCode::Enter, "enter", say!("Send")),
        ];
        let says = say!("Other keys go to the lead");
        return (all, says.to_owned());
    }
    if lead.is_starting() {
        return (
            vec![Button::new(KeyCode::Esc, "esc", say!("Back"))],
            String::new(),
        );
    }
    let mut all = vec![Button::of(keys, KeyAction::Menu, say!("More"))];
    all.extend(can_do(lead, keys));
    all.push(Button::of(keys, KeyAction::Back, say!("Back")));
    let moves = moving(keys, [KeyAction::Down, KeyAction::Up], say!("Scroll"));
    (all, moves)
}

fn can_do(lead: &LeadTalk, keys: &Keys) -> Vec<Button> {
    let goes_on = match lead.phase {
        _ if lead.is_clearing => None,
        Phase::Starting | Phase::Attaching | Phase::Typing => None,
        Phase::Beside => Some(say!("Type")),
        Phase::Ended => Some(say!("Start again")),
    };
    let mut all = Vec::new();
    all.extend(goes_on.map(|name| Button::of(keys, KeyAction::Talk, name)));
    if lead.can_be_cleared() {
        all.push(Button::of(keys, KeyAction::Clear, say!("Clear")));
    }
    all
}
