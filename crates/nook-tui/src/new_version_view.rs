use nook_client::update::{Choice, Line, Stage};
use nook_words::say;

use crate::app::App;
use crate::dialog::pager_rows;
use crate::form_view::{WIDTH, centered};
use crate::new_version::key_of;
use crate::parts::{Button, columns};
use crate::theme::Hue;
use crate::ui::{Area as _, Does, Ui};
use nook_client::ui_settings::KeyAction;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

/// The first one, the one for a message, and the last one.
const FREE_ROWS: u16 = 3;

/// The border, the keys, and an empty row above these.
const OTHER_ROWS: u16 = 4;

/// An empty row and the link.
const PAGE_ROWS: u16 = 2;

/// So much is empty before it in the first row, and after it.
const GAP: u16 = 2;

const UPDATES: Does = Does::Action(KeyAction::UpdateNook);

/// At the right of `rest`, if it fits there, and never in the place of something else. Nothing can
/// be clicked while a field is open, so it is not there then.
pub(crate) fn line(app: &App, ui: &mut Ui<'_>, rest: &mut Rect) {
    let Some(text) = app.new_version.dialog.line().map(Line::text) else {
        return;
    };
    let width = columns(&text);
    if width + GAP > rest.width || app.bottom.asks() {
        return;
    }
    draw_line(ui, rest.take_right(width), &text);
}

/// Above what covers the board, where [`line`] has drawn it.
pub(crate) fn line_on_top(app: &App, ui: &mut Ui<'_>) {
    let drawn = { ui.hits.iter() }.find(|(_, does)| *does == UPDATES);
    if let (Some(&(place, _)), Some(line)) = (drawn, app.new_version.dialog.line()) {
        draw_line(ui, place, &line.text());
    }
}

fn draw_line(ui: &mut Ui<'_>, place: Rect, text: &str) {
    let mut style = ui.theme().fg(Hue::Blue);
    if ui.look.is_over(place) {
        style = ui.theme().bold(Hue::Blue);
    }
    ui.put(place, text, style);
    ui.hits.push((place, UPDATES));
}

pub(crate) fn draw(app: &mut App, ui: &mut Ui<'_>, screen: Rect) {
    if !app.new_version.dialog.is_open() {
        return;
    }
    let width = WIDTH.min(screen.width.saturating_sub(4));
    let room = width.saturating_sub(4);
    let stage = app.new_version.dialog.stage();
    let page = match stage {
        Stage::Offer(newer) => Some(newer.version.page()),
        _ => None,
    };
    let page_rows = if page.is_some() { PAGE_ROWS } else { 0 };
    let others = OTHER_ROWS + page_rows;
    let most = screen.height.saturating_sub(FREE_ROWS + others);
    let pager = &mut app.new_version.pager;
    let rows = pager.view(room.into(), most.into(), None).len();
    let rows = u16::try_from(rows).unwrap_or(most);
    let frame = centered(screen, width, (rows + others).min(screen.height));
    let mut ui = ui.within(frame);
    let choices = app.new_version.dialog.choices();
    let stage = app.new_version.dialog.stage();
    let hue = match stage {
        Stage::CouldNotLook(_) | Stage::CouldNotUpdate(_) => Hue::Red,
        _ => Hue::Blue,
    };
    let mut rest = ui.dialog(screen, frame, (say!("Update nook"), hue));
    let text = rest.take_top(rows);
    let pager = &mut app.new_version.pager;
    let mut hint = pager_rows(&mut ui, text, pager, (None, None));
    if hint.is_empty() && !pager.shows_its_end() {
        // The last line has begun, but goes on.
        say!("More below").clone_into(&mut hint);
    }
    ui.hint(frame, &hint);

    if let Some(url) = &page {
        let mut link = rest.row(1).inset();
        ui.page_link(link.take_left(columns(url)), &[url]);
    }
    let button = |choice: Choice| {
        let (code, label) = key_of(choice);
        let button = Button::new(code, label, choice.text());
        if code == KeyCode::Enter {
            button.filled(Hue::Green)
        } else {
            button
        }
    };
    let mut keys: Vec<Button> = choices.into_iter().map(button).collect();
    if page.is_some() {
        let close = keys.len().saturating_sub(1);
        keys.insert(
            close,
            Button::new(KeyCode::Char('O'), "O", say!("On GitHub")),
        );
    }
    let moves = if hint.is_empty() {
        String::new()
    } else {
        format!("j k {}  g G {}", say!("Scroll"), say!("First, last"))
    };
    ui.foot(rest.row(1 + page_rows), &keys, &moves);
}
