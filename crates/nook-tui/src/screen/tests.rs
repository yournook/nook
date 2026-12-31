use std::cell::RefCell;
use std::io::{self, Write};
use std::num::NonZeroU16;

use nook_protocol::task::TaskState;

use super::Screen;
use crate::fixtures::{LANGUAGES, app, now, task};
use crate::text::sentence;
use crate::theme::Scheme;
use crate::view::draw;

use ratatui::crossterm::event::{Event, KeyCode};
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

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
    let (width, height) = (220, 40);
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
        // The reason is in the second row below the top of the card, which is the chosen one.
        let at = rows.iter().position(|row| row.contains('┏')).unwrap() + 2;
        // The emulator does not join emoji, and shows a family in parts.
        if language != "a family" {
            assert!(
                rows[at].contains(&sentence(words)),
                "{language}: {}",
                rows[at]
            );
        }
        let cell = |row: usize, column| {
            let row = u16::try_from(row).unwrap();
            seen.screen().cell(row, column).unwrap().contents()
        };
        let corner = (0..width).find(|&column| cell(at - 2, column) == "┓");
        assert_eq!(cell(at, corner.unwrap()), "┃", "{language}: {}", rows[at]);
    }
}
