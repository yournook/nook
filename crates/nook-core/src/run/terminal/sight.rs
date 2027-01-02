//! What the terminal of an agent shows now. A dialog can be there without any hook that tells of
//! it, or before, and the enter after a text would answer it.

use std::time::Duration;

use nook_agent::chat::{Chat, Look, Shown};
use nook_protocol::terminal::TerminalSize;
use tokio::time::Instant;

/// The mark in the title of an agent that works turns each second.
const TURNS_WITHIN: Duration = Duration::from_millis(2500);

pub(super) struct Sight(vt100::Parser<Title>);

#[derive(Debug, Default)]
struct Title {
    text: String,
    set_at: Option<Instant>,
}

impl vt100::Callbacks for Title {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.text = String::from_utf8_lossy(title).into_owned();
        self.set_at = Some(Instant::now());
    }
}

impl Sight {
    pub(super) fn new(size: TerminalSize) -> Self {
        let parser = vt100::Parser::new_with_callbacks(size.rows, size.cols, 0, Title::default());
        Self(parser)
    }

    pub(super) fn printed(&mut self, bytes: &[u8]) {
        self.0.process(bytes);
    }

    pub(super) fn resized(&mut self, size: TerminalSize) {
        self.0.screen_mut().set_size(size.rows, size.cols);
    }

    /// An agent that seems to work is not known to do so if its title stands still.
    pub(super) fn look(&self, chat: Chat) -> Look {
        let screen = self.0.screen();
        let rows: Vec<_> = screen.rows(0, screen.size().1.into()).collect();
        let title = self.0.callbacks();
        let look = (chat.look)(&Shown {
            rows: &rows,
            title: &title.text,
        });
        let turns = { title.set_at }.is_some_and(|at| at.elapsed() < TURNS_WITHIN);
        if look == Look::Works && !turns {
            return Look::Other;
        }
        look
    }
}
