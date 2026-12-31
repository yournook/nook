//! The sign-in to a new account: the terminal on which the daemon runs the agent for it.
//!
//! Every key but `ctrl+g` goes to the agent. Closing the way to the daemon cancels the sign-in,
//! and the daemon then leaves nothing of the account.

use nook_protocol::account::AccountName;
use nook_protocol::config::Kind;
use nook_protocol::protocol::{Response, SessionOutput};
use nook_protocol::terminal::TerminalSize;

use crate::app::{App, Bottom};
use crate::encode;
use crate::input::LETTER_HINT;
use crate::machine::MachineId;
use crate::parts::{Button, control};
use crate::select::{Place, Selection};
use crate::session::{Command, Update, What};
use crate::talk::size_of;
use crate::talk_view::draw_screen;
use crate::text::{sentence, wrap_words};
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use vt100::Parser;

/// The most rows of why there is no account.
const FAILURE_ROWS: usize = 3;

/// The rows on the screen that it leaves free: the first one, the one for a message, and the
/// last one.
const FREE_ROWS: u16 = 3;

pub(crate) struct SignIn {
    number: u64,
    /// The machine that gets the account.
    machine: MachineId,
    kind: Kind,
    name: AccountName,
    pub(crate) parser: Parser,
    /// The size that the terminal was given last, once there was one to give.
    size: Option<TerminalSize>,
    /// Why there is no account, once it is over.
    failure: Option<String>,
}

#[cfg(test)]
impl Clone for SignIn {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            parser: crate::fixtures::copy_of(&self.parser),
            failure: self.failure.clone(),
            ..*self
        }
    }
}

impl std::fmt::Debug for SignIn {
    /// Without the screen, which can have a part of the login.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn")
            .field("number", &self.number)
            .field("name", &self.name)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

impl App {
    /// Lets the user sign in to the new account `name`. It begins once the size of its terminal
    /// is known.
    pub(crate) fn begin_sign_in(&mut self, kind: Kind, name: AccountName) {
        let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
        self.sign_in = Some(Box::new(SignIn {
            number: self.next_number(),
            machine: self.usage_on(),
            kind,
            name,
            parser: Parser::new(rows, cols, 0),
            size: None,
            failure: None,
        }));
    }

    /// Closes the sign-in, which cancels it unless it is over.
    pub(crate) fn close_sign_in(&mut self) {
        if let Some(sign_in) = self.sign_in.take() {
            self.to_sign_in.push(Command::Close);
            if sign_in.failure.is_none() {
                self.bottom = Bottom::Message("The sign-in was cancelled.".to_owned());
            }
        }
    }

    /// Passes `event` to the agent that signs in. Returns whether that was all.
    pub(crate) fn sign_in_event(&mut self, event: &Event) -> bool {
        let Some(sign_in) = self.sign_in.as_ref().filter(|it| it.failure.is_none()) else {
            return false;
        };
        let screen = sign_in.parser.screen();
        let bytes = match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                if *key == control('g') {
                    self.close_sign_in();
                    return true;
                }
                let is_control = key.modifiers.contains(KeyModifiers::CONTROL);
                if is_control && matches!(key.code, KeyCode::Char(char) if !char.is_ascii()) {
                    // It can be `ctrl+g` on a keyboard of another script.
                    self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
                    return true;
                }
                encode::key(*key, screen)
            }
            Event::Paste(text) => encode::paste(text, screen),
            Event::Mouse(_) => return false,
            Event::Key(_) | Event::FocusGained | Event::FocusLost | Event::Resize(..) => {
                return true;
            }
        };
        self.bottom = Bottom::Keys;
        self.to_sign_in.push(Command::Type(bytes));
        true
    }

    /// Takes in what comes from the sign-in. Returns it if it is of another session.
    pub(crate) fn sign_in_said(&mut self, update: Update) -> Option<Update> {
        let sign_in = self.sign_in.as_mut();
        let Some(sign_in) = sign_in.filter(|it| it.number == update.number) else {
            return Some(update);
        };
        match update.what {
            What::Message(Response::SessionResized(size)) => {
                sign_in.parser.screen_mut().set_size(size.rows, size.cols);
            }
            What::Message(Response::SessionOutput(SessionOutput { bytes })) => {
                sign_in.parser.process(&bytes);
            }
            What::Message(Response::AccountAdded(account)) => {
                self.sign_in = None;
                self.to_sign_in.push(Command::Close);
                let name = &account.name;
                self.choose_account(account.key);
                let text = format!("Added {name}. enter lets new agents use it.");
                self.tell(Bottom::Message(text));
            }
            What::Message(_) => {}
            What::Lost(why) => sign_in.failure = Some(sentence(&why)),
        }
        None
    }

    /// Begins the sign-in as soon as the size of its terminal is known, and passes on another
    /// size.
    pub(crate) fn settle_sign_in(&mut self) {
        let area = self.hits.text(Place::SignIn);
        let Some(sign_in) = &mut self.sign_in else {
            return;
        };
        let size = area.and_then(size_of).filter(|_| sign_in.failure.is_none());
        let Some(size) = size.filter(|size| sign_in.size != Some(*size)) else {
            return;
        };
        self.to_sign_in.push(match sign_in.size.replace(size) {
            Some(_) => Command::Resize(size),
            None => Command::SignIn {
                number: sign_in.number,
                machine: sign_in.machine,
                kind: sign_in.kind,
                name: sign_in.name.clone(),
                size,
            },
        });
    }
}

/// Draws the sign-in over the whole `screen`, because the address of a login is long. Returns
/// where the cursor is.
pub(crate) fn draw(
    sign_in: &SignIn,
    selection: Option<&mut Selection>,
    ui: &mut Ui<'_>,
    screen: Rect,
) -> Option<(u16, u16)> {
    let theme = ui.theme();
    let mut below = screen;
    let above = below.take_top(1);
    let frame = below.take_top(screen.height.saturating_sub(FREE_ROWS));
    let title = format!("Sign in to {}", sign_in.name.as_str());
    let mut inner = ui.dialog(screen, frame, (&title, Hue::Blue));
    // A click beside another dialog closes it, which would cancel the sign-in.
    ui.hits.push((above, Does::Nothing));
    ui.hits.push((below, Does::Nothing));
    let foot = inner.take_bottom(1);
    let Some(failure) = &sign_in.failure else {
        let used = ui.buttons(foot, &[Button::new(control('g'), "ctrl+g", "Cancel")]);
        let mut rest = foot;
        rest.take_left(used + 1);
        let says = format!("Every other key goes to {}.", sign_in.kind.title());
        ui.put(rest, &says, theme.fg(Hue::Dim));
        let still = selection.and_then(Selection::agent);
        let (agent, marks) = still.unwrap_or_else(|| (sign_in.parser.screen(), Vec::new()));
        draw_screen(&mut ui.canvas, theme, inner, (agent, &marks));
        ui.hits.push((inner, Does::Text(Place::SignIn)));
        let (row, column) = agent.cursor_position();
        let at = (inner.x + column, inner.y + row);
        return Some(at).filter(|&at| !agent.hide_cursor() && inner.contains(at.into()));
    };
    ui.buttons(foot, &[Button::new(KeyCode::Esc, "esc", "Back")]);
    let rows = wrap_words(failure, inner.width.into(), FAILURE_ROWS);
    let below = inner.take_bottom(u16::try_from(rows.len()).unwrap_or(0));
    for (text, row) in rows.iter().zip(below.rows()) {
        ui.put(row, text, theme.bold(Hue::Red));
    }
    // What the agent said last can say why.
    let agent = sign_in.parser.screen();
    draw_screen(&mut ui.canvas, theme, inner, (agent, &[]));
    None
}
