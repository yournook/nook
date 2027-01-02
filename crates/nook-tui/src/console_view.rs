use nook_words::say;

use crate::app::App;
use crate::console::{Console, Phase, Whom};
use crate::dialog::frame_in;
use crate::keys::moving;
use crate::parts::{Button, control};
use crate::select::{Place, Selection};
use crate::talk_view::{Drawn, draw_screen};
use crate::text::fit;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use nook_client::ui_settings::{KeyAction, Keys};

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

/// Draws nothing if there is no room or no conversation is open.
pub(crate) fn draw(app: &mut App, outer: &mut Ui<'_>, screen: Rect) -> Option<Drawn> {
    let link = app.spaces.shown().link.clone();
    let behind = app.note_about_console();
    let console = app.console.as_deref()?;
    let frame = frame_in(screen, app.layout, &link)?;
    let keys = &app.settings.keys().on(console.whom.window());
    // The mark, the line of the frame, the help, and the cross keep their places.
    let title = console.whom.title(&console.label);
    let title = fit(&title, usize::from(frame.width).saturating_sub(16));
    let mut body = outer.window(screen, frame, (&title, hue_of(&console.whom)));
    let last = body.row(body.height - 1);
    let mut ui = outer.within(body);
    let (text, hue) = stands(console);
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
    let (cursor, more) = draw_terminal(&mut ui, body, console, app.selection.as_mut());
    // A frame without a body has how it stands in the last row.
    if frame.height > 4 {
        let (all, moves) = keys_of(console, keys);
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
    console: &Console,
    selection: Option<&mut Selection>,
) -> (Option<(u16, u16)>, String) {
    let still = selection.and_then(Selection::agent);
    let (screen, marks) = still.unwrap_or_else(|| (console.parser.screen(), Vec::new()));
    let theme = ui.theme();
    draw_screen(&mut ui.canvas.within(area), theme, area, (screen, &marks));
    let more = match screen.scrollback() {
        0 => String::new(),
        back => format!("↓ {}", say!("{count} more", count = back)),
    };
    let (row, column) = screen.cursor_position();
    let at = (area.x + column, area.y + row);
    let is_shown = console.phase == Phase::Typing && more.is_empty() && !screen.hide_cursor();
    let cursor = Some(at).filter(|&at| is_shown && area.contains(at.into()));
    (cursor, more)
}

fn hue_of(whom: &Whom) -> Hue {
    match whom {
        Whom::Lead(_) => Hue::Mauve,
        Whom::Shell(_) => Hue::Blue,
    }
}

fn stands(console: &Console) -> (&'static str, Hue) {
    match console.phase {
        _ if console.is_ending => (console.whom.ends(), Hue::Yellow),
        Phase::Ended => (say!("Its program has ended"), Hue::Yellow),
        _ if console.is_lost() => (console.whom.is_lost(), Hue::Red),
        Phase::Starting | Phase::Attaching => (console.whom.starts(), Hue::Dim),
        Phase::Typing => (say!("You type to it"), hue_of(&console.whom)),
        Phase::Beside => (console.whom.goes_on(), Hue::Dim),
    }
}

fn keys_of(console: &Console, keys: &Keys) -> (Vec<Button>, String) {
    if console.phase == Phase::Typing {
        let all = vec![
            Button::new(control('g'), "ctrl+g", say!("Stop typing")),
            Button::new(
                KeyCode::Enter,
                "enter",
                match console.whom {
                    Whom::Lead(_) => say!("Send"),
                    Whom::Shell(_) => say!("Run", as "what enter does in a terminal"),
                },
            ),
        ];
        return (all, console.whom.other_keys().to_owned());
    }
    if console.is_starting() {
        return (
            vec![Button::new(KeyCode::Esc, "esc", say!("Back"))],
            String::new(),
        );
    }
    let mut all = vec![Button::of(keys, KeyAction::Menu, say!("More"))];
    all.extend(can_do(console, keys));
    all.push(Button::of(keys, KeyAction::Back, say!("Back")));
    let moves = moving(keys, [KeyAction::Down, KeyAction::Up], say!("Scroll"));
    (all, moves)
}

fn can_do(console: &Console, keys: &Keys) -> Vec<Button> {
    let goes_on = match console.phase {
        _ if console.is_ending => None,
        Phase::Starting | Phase::Attaching | Phase::Typing => None,
        Phase::Beside => Some(say!("Type")),
        Phase::Ended => Some(say!("Start again")),
    };
    let mut all = Vec::new();
    let (again, end) = match console.whom {
        Whom::Lead(_) => (
            KeyAction::Talk,
            Button::of(keys, KeyAction::Clear, say!("Clear")),
        ),
        Whom::Shell(_) => (
            KeyAction::Terminal,
            Button::of(keys, KeyAction::CloseTerminal, say!("Close")),
        ),
    };
    all.extend(goes_on.map(|name| Button::of(keys, again, name)));
    if console.can_be_ended() {
        all.push(end);
    }
    all
}
