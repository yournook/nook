use nook_protocol::task::TaskId;

use super::{render, text};
use crate::app::App;
use crate::parts::control;
use crate::project_group::Card;

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::machine::ProjectKey;

pub(crate) fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

pub(crate) fn name(name: &str) -> ProjectKey {
    name.parse().unwrap()
}

pub(crate) fn card_of(app: &App, number: u64) -> Card {
    Card {
        space: app.spaces.shown().number,
        task: id(number),
    }
}

pub(crate) fn screen(app: &mut App, size: (u16, u16)) -> String {
    text(&render(app, size.0, size.1))
}

pub(crate) fn press(app: &mut App, key: impl Into<KeyEvent>) {
    app.event(Event::Key(key.into()));
}

/// In `keys`, `\n` is enter, `\u{1b}` is esc, and `\u{10}` is `ctrl+p`. Unlike
/// [`press_keys`](super::press_keys), it leaves what they ask for where it is.
pub(crate) fn type_keys(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let key = match key {
            '\n' => KeyCode::Enter.into(),
            '\u{1b}' => KeyCode::Esc.into(),
            '\u{10}' => control('p'),
            key => KeyEvent::from(KeyCode::Char(key)),
        };
        press(app, key);
    }
}

pub(crate) fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
    app.event(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }));
}

pub(crate) fn click(app: &mut App, at: (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), at);
}
