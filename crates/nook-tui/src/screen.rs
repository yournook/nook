//! Writing the frames to the terminal.

use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::crossterm::queue;
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use ratatui::layout::{Position, Size};

/// A backend that collects everything a frame changes and writes it at once,
/// marked as one update.
///
/// An input method shows the text that it converts at the cursor. The cursor
/// moves while a frame is drawn, so a terminal that sees half a frame would
/// show that text somewhere else.
pub(crate) struct Screen<W> {
    out: W,
    frame: Vec<u8>,
}

impl<W: Write> Screen<W> {
    pub(crate) fn new(out: W) -> Self {
        Self {
            out,
            frame: Vec::new(),
        }
    }

    /// Writes `bytes` at once, between two frames.
    pub(crate) fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.out.flush()
    }

    /// The backend that writes to the frame. It has no state of its own.
    fn backend(&mut self) -> CrosstermBackend<&mut Vec<u8>> {
        CrosstermBackend::new(&mut self.frame)
    }
}

impl<W: Write> Backend for Screen<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.backend().draw(content)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.backend().hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.backend().show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.backend().get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.backend().set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.backend().clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.backend().clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        CrosstermBackend::new(io::sink()).size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.backend().window_size()
    }

    /// Writes the frame. The terminal calls this once, at its end.
    fn flush(&mut self) -> io::Result<()> {
        let mut update = Vec::with_capacity(self.frame.len() + 16);
        queue!(update, BeginSynchronizedUpdate)?;
        update.append(&mut self.frame);
        queue!(update, EndSynchronizedUpdate)?;
        self.out.write_all(&update)?;
        self.out.flush()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::{self, Write};
    use std::num::NonZeroU16;

    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{Event, KeyCode};
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};

    use super::Screen;
    use crate::fixtures::{LANGUAGES, app, now, task};
    use crate::theme::Scheme;
    use crate::view::draw;

    /// Keeps each write on its own.
    struct Writes<'a>(&'a RefCell<Vec<Vec<u8>>>);

    impl Write for Writes<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_frame_is_one_write_and_leaves_the_cursor_where_the_user_types() {
        let (width, height) = (80, 24);
        let writes = RefCell::new(Vec::new());
        let mut terminal = Terminal::with_options(
            Screen::new(Writes(&writes)),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, width, height)),
            },
        )
        .unwrap();
        let size = |length| NonZeroU16::new(length).unwrap();
        let mut seen = vt100::Parser::new(size(height), size(width), 0);
        let mut app = app(
            Scheme::Dark,
            vec![task(1, TaskState::Running, "started", 5)],
        );
        app.event(Event::Key(KeyCode::Char('/').into()));
        app.event(Event::Paste("検索".to_owned()));

        // The ages of the tasks change above the field while the user types.
        for seconds in 0..3 {
            let later = now() + std::time::Duration::from_secs(seconds);
            terminal.draw(|frame| draw(&mut app, later, frame)).unwrap();

            let frame = std::mem::take(&mut *writes.borrow_mut());
            let [frame] = frame.as_slice() else {
                panic!("{} writes", frame.len());
            };
            assert!(frame.starts_with(b"\x1b[?2026h"));
            assert!(frame.ends_with(b"\x1b[?2026l"));
            seen.process(frame);
            // After the margin, the slash, and two wide characters.
            assert_eq!(seen.screen().cursor_position(), (height - 1, 6));
            assert!(!seen.screen().hide_cursor());
        }
        assert!(seen.screen().contents().contains("7s"));
    }

    #[test]
    fn the_terminal_gets_every_cluster_that_is_drawn_and_the_borders_in_their_place() {
        let (width, height) = (100, 40);
        for (language, words) in LANGUAGES {
            let writes = RefCell::new(Vec::new());
            let viewport = Viewport::Fixed(Rect::new(0, 0, width, height));
            let mut terminal =
                Terminal::with_options(Screen::new(Writes(&writes)), TerminalOptions { viewport })
                    .unwrap();
            let mut app = app(Scheme::Plain, vec![task(1, TaskState::Failed, words, 5)]);
            terminal.draw(|frame| draw(&mut app, now(), frame)).unwrap();

            let size = |length| NonZeroU16::new(length).unwrap();
            let mut seen = vt100::Parser::new(size(height), size(width), 0);
            seen.process(&writes.borrow().concat());
            let rows: Vec<String> = seen.screen().rows(0, width).collect();
            // The reason is in the first row of the box under the board.
            let title = |row: &String| row.starts_with("╭─ task 1  Task");
            let at = rows.iter().position(title).unwrap() + 1;
            // The emulator does not join emoji, and shows a family in parts.
            if language != "a family" {
                assert!(rows[at].contains(words), "{language}: {}", rows[at]);
            }
            let border = seen
                .screen()
                .cell(u16::try_from(at).unwrap(), width - 1)
                .unwrap();
            assert_eq!(border.contents(), "│", "{language}: {}", rows[at]);
        }
    }
}
