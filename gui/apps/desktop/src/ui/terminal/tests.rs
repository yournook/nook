use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use nook_app_model::terminal;

use super::*;
use crate::settings::tests::with_file;

/// It gets what is typed, and prints only what the test says.
#[derive(Default)]
struct Echo {
    terminal: terminal::Terminal,
    got: Vec<u8>,
    is_gone: bool,
}

impl Program for Rc<RefCell<Echo>> {
    fn set_room(&self, room: TerminalSize) {
        self.borrow_mut().terminal.set_size(room);
    }

    fn picture(
        &self,
        viewed: &mut Viewed,
        from: Option<usize>,
        count: usize,
        colors: &Colors,
    ) -> Option<Picture> {
        let terminal = &mut self.borrow_mut().terminal;
        Some(Picture::of(terminal, viewed, from, count, colors))
    }

    fn type_in(&self, typed: Direct<'_>) -> Option<bool> {
        let mut echo = self.borrow_mut();
        let bytes = typed.bytes(&echo.terminal)?;
        echo.got.extend(bytes);
        Some(!echo.is_gone)
    }

    fn take_copied(&self) -> Option<String> {
        self.borrow_mut().terminal.take_copied()
    }

    fn word_at(&self, at: Place) -> (Place, Place) {
        self.borrow_mut().terminal.word_at(at)
    }

    fn text(&self, from: Place, to: Place) -> String {
        self.borrow_mut().terminal.text(from, to)
    }
}

struct Opened {
    terminal: gpui::Entity<Terminal>,
    program: Rc<RefCell<Echo>>,
    told: Rc<RefCell<Vec<TerminalEvent>>>,
}

impl Opened {
    fn typed(&self) -> String {
        String::from_utf8(std::mem::take(&mut self.program.borrow_mut().got)).unwrap()
    }

    fn print(&self, bytes: &[u8], cx: &mut VisualTestContext) {
        self.program.borrow_mut().terminal.print(bytes);
        self.terminal.update(cx, Terminal::refresh);
        cx.run_until_parked();
    }

    /// The middle of a cell that is visible.
    fn at(&self, row: u8, column: u8, cx: &VisualTestContext) -> Point<Pixels> {
        self.terminal.read_with(cx, |terminal, _| {
            let cell = size(terminal.cell, ROW);
            let (x, y) = (f32::from(column) + 0.5, f32::from(row) + 0.5);
            terminal.origin + point(cell.width * x, cell.height * y)
        })
    }
}

fn open(cx: &mut TestAppContext) -> (Opened, &mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_global(Theme::light());
        cx.bind_keys(bindings());
    });
    let program = Rc::new(RefCell::new(Echo::default()));
    let runs = Rc::clone(&program);
    let (terminal, cx) = cx.add_window_view(|_, cx| Terminal::new(runs, cx));
    let told = Rc::<RefCell<Vec<_>>>::default();
    let hears = Rc::clone(&told);
    cx.update(|window, cx| {
        let subscription = cx.subscribe(&terminal, move |_, event, _| {
            hears.borrow_mut().push(*event);
        });
        subscription.detach();
        window.focus(&gpui::Focusable::focus_handle(&terminal, cx), cx);
    });
    cx.simulate_resize(size(px(600.), px(330.)));
    cx.run_until_parked();
    let opened = Opened {
        terminal,
        program,
        told,
    };
    (opened, cx)
}

#[gpui::test]
fn every_key_but_one_goes_to_the_program(cx: &mut TestAppContext) {
    let (opened, cx) = open(cx);
    cx.simulate_keystrokes("h i enter escape ctrl-c");
    assert_eq!(opened.typed(), "hi\r\x1b\x03");
    cx.simulate_keystrokes("ctrl-g");
    assert_eq!(*opened.told.borrow(), [TerminalEvent::Leaves]);
    assert_eq!(opened.typed(), "");

    opened.program.borrow_mut().is_gone = true;
    cx.simulate_keystrokes("h");
    assert_eq!(opened.told.borrow().last(), Some(&TerminalEvent::NoWay));
}

#[gpui::test]
fn what_is_composed_is_sent_once_it_is_done(cx: &mut TestAppContext) {
    let (opened, cx) = open(cx);
    cx.update(|window, cx| {
        opened.terminal.update(cx, |terminal, cx| {
            terminal.replace_and_mark_text_in_range(None, "にほん", None, window, cx);
            assert_eq!(terminal.marked_text_range(window, cx), Some(0..3));
        });
    });
    // The input method has these keys.
    cx.simulate_keystrokes("enter");
    assert_eq!(opened.typed(), "");
    cx.update(|window, cx| {
        opened.terminal.update(cx, |terminal, cx| {
            terminal.replace_text_in_range(None, "日本", window, cx);
            assert_eq!(terminal.marked_text_range(window, cx), None);
        });
    });
    assert_eq!(opened.typed(), "日本");
}

#[gpui::test]
fn what_is_selected_is_copied_as_it_was_printed(cx: &mut TestAppContext) {
    let (opened, cx) = open(cx);
    // So many rows that the first ones are only in the scrollback.
    let rows: Vec<String> = (0..60).map(|row| format!("row {row}\r\n")).collect();
    opened.print(format!("{}日本 and more", rows.concat()).as_bytes(), cx);
    let copied = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("cmd-c");
        cx.read_from_clipboard().and_then(|item| item.text())
    };
    cx.simulate_keystrokes("cmd-a");
    let all = copied(cx).unwrap();
    assert!(all.starts_with("row 0\nrow 1\n"), "{all}");
    assert!(all.trim_end().ends_with("row 59\n日本 and more"), "{all}");

    let none = Modifiers::none();
    let rows = { &opened.terminal }.read_with(cx, |terminal, _| terminal.room.rows.get());
    let last = u8::try_from(rows).unwrap() - 1;
    let (from, to) = (opened.at(last, 0, cx), opened.at(last, 8, cx));
    cx.simulate_mouse_down(from - point(px(2.), px(0.)), MouseButton::Left, none);
    cx.simulate_mouse_move(to - point(px(2.), px(0.)), MouseButton::Left, none);
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    assert_eq!(copied(cx).as_deref(), Some("日本 and"));
}

#[gpui::test]
fn what_was_before_stays_in_place_while_more_is_printed(cx: &mut TestAppContext) {
    let (opened, cx) = open(cx);
    let rows: Vec<String> = (0..60).map(|row| format!("\r\nrow {row}")).collect();
    opened.print(rows.concat().as_bytes(), cx);
    let first = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        let text = |it: &Terminal, _: &App| it.shown.rows[&it.shown.first][0].text.clone();
        opened.terminal.read_with(cx, text).trim_end().to_owned()
    };
    let scroll = |rows, cx: &mut VisualTestContext| {
        opened
            .terminal
            .update(cx, |terminal, cx| terminal.scroll_by(rows, cx));
    };
    let last = first(cx);
    scroll(isize::MAX, cx);
    scroll(-2, cx);
    assert_eq!(first(cx), "row 1");
    opened.print(b"\r\nmore", cx);
    assert_eq!(first(cx), "row 1");
    scroll(isize::MIN, cx);
    assert!(first(cx) > last);
    // Whoever types wants to see it.
    scroll(5, cx);
    cx.simulate_keystrokes("enter");
    assert!(first(cx) > last);
}

#[gpui::test]
fn an_agent_writes_the_clipboard_only_if_the_person_lets_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::set_up);
    let (opened, cx) = open(cx);
    let none = Modifiers::none();
    // It takes the mouse.
    opened.print(b"\x1b[?1000h\x1b[?1006h", cx);
    // `hi`, as a program in the terminal writes it.
    let writes = b"\x1b]52;c;aGk=\x07";
    let copies = |is_released: bool, cx: &mut VisualTestContext| {
        cx.write_to_clipboard(ClipboardItem::new_string("mine".to_owned()));
        if is_released {
            let at = opened.at(0, 0, cx);
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            cx.simulate_mouse_up(at, MouseButton::Left, none);
            assert_eq!(opened.typed(), "\x1b[<0;1;1M\x1b[<0;1;1m");
        }
        opened.print(writes, cx);
        cx.read_from_clipboard().and_then(|item| item.text())
    };
    assert_eq!(copies(false, cx).as_deref(), Some("mine"));
    assert_eq!(copies(true, cx).as_deref(), Some("hi"));
    assert_eq!(copies(false, cx).as_deref(), Some("mine"));
    let _home = with_file("[clipboard]\ncopy = false\n", cx);
    assert_eq!(copies(true, cx).as_deref(), Some("mine"));
}
