use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nook_protocol::task::TaskState;

use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::reader::{Piece, Read};
use crate::said::STAYS;
use crate::select::Place;
use crate::session::Command;
use crate::text::width;
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode, MouseButton, MouseEventKind};
use ratatui::style::Modifier;
use unicode_segmentation::UnicodeSegmentation;

const SIZE: (u16, u16) = (132, 40);
const LEFT: MouseButton = MouseButton::Left;

/// A task whose agent has printed `output` to its log.
fn reading(output: &str) -> App {
    let overview = task(17, TaskState::Error, "agent: exit code 1", 60);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    app.clipboard.copies = true;
    draw(&mut app);
    let read = |_: &_| [output.to_owned(), String::new()];
    open(&mut app, results(&overview), &read);
    // The log of the agent is the last one in the list.
    app.event(Event::Key(KeyCode::Char('G').into()));
    answer(&mut app, &read);
    draw(&mut app);
    app
}

/// A conversation whose agent has printed `output`.
fn talking(output: &str) -> App {
    let mut overview = task(18, TaskState::Running, "the agent runs", 60);
    overview.interactive = true;
    let mut app = app(Scheme::Plain, vec![overview]);
    app.clipboard.copies = true;
    draw(&mut app);
    talk_to(&mut app, 18, SIZE, output.as_bytes());
    draw(&mut app);
    app
}

fn draw(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// Where `part` begins on the screen.
fn place(app: &mut App, part: &str) -> (u16, u16) {
    let screen = draw(app);
    let found = screen.lines().zip(0..).find_map(|(line, y)| {
        let (before, _) = line.split_once(part)?;
        Some((u16::try_from(width(before)).unwrap(), y))
    });
    found.unwrap_or_else(|| panic!("{part:?} is not in\n{screen}"))
}

/// The last cell of `part` on the screen.
fn end_of(app: &mut App, part: &str) -> (u16, u16) {
    let (x, y) = place(app, part);
    (x + u16::try_from(width(part)).unwrap() - 1, y)
}

fn click(app: &mut App, at: (u16, u16)) {
    mouse(app, MouseEventKind::Down(LEFT), at);
    mouse(app, MouseEventKind::Up(LEFT), at);
}

/// Presses the button at `from` and moves the mouse to `to`.
fn hold(app: &mut App, from: (u16, u16), to: (u16, u16)) {
    mouse(app, MouseEventKind::Down(LEFT), from);
    mouse(app, MouseEventKind::Drag(LEFT), to);
}

fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) -> Option<String> {
    hold(app, from, to);
    mouse(app, MouseEventKind::Up(LEFT), to);
    copied(app)
}

/// The text that is sent to the clipboard, which is one sequence.
fn copied(app: &mut App) -> Option<String> {
    let bytes = String::from_utf8(app.clipboard.take()?).unwrap();
    let data = bytes.strip_prefix("\x1b]52;c;").unwrap();
    let data = data.strip_suffix("\x1b\\").unwrap();
    Some(String::from_utf8(STANDARD.decode(data).unwrap()).unwrap())
}

#[test]
fn a_drag_copies_the_text_once_when_the_button_is_released() {
    for mut app in [
        reading("first\nsecond line\nthorn\n"),
        talking("first\r\nsecond line\r\nthorn"),
    ] {
        let (from, to) = (place(&mut app, "rst"), end_of(&mut app, "tho"));
        hold(&mut app, from, to);
        draw(&mut app);
        assert_eq!(app.clipboard.take(), None, "the button is held");

        mouse(&mut app, MouseEventKind::Up(LEFT), to);

        let expected = format!(
            "\x1b]52;c;{}\x1b\\",
            STANDARD.encode("rst\nsecond line\ntho")
        );
        let sent = app.clipboard.take().unwrap();
        assert_eq!(String::from_utf8(sent).unwrap(), expected);
        let said = "Sent 3 lines to the clipboard of your terminal.";
        assert!(draw(&mut app).contains(said));
        assert_eq!(app.clipboard.take(), None);

        let backwards = drag(&mut app, to, from);
        assert_eq!(backwards.as_deref(), Some("rst\nsecond line\ntho"));
    }
}

#[test]
fn the_address_of_a_sign_in_is_copied_whole_and_nothing_behind_it_can_be() {
    let address = format!("https://example.com/login?code={}end", "x".repeat(150));
    let mut app = talking("behind it");
    app.usage = Some(usage([5, 49]));
    app.begin_sign_in(codex(), "work".parse().unwrap());
    app.shows_usage = true;
    sign_in_says(&mut app, SIZE, &address);
    app.to_sign_in.clear();

    let (from, to) = (place(&mut app, "https"), end_of(&mut app, "xend"));
    assert!(to.1 > from.1, "it takes two rows");
    hold(&mut app, from, to);
    // Drawing it again keeps what is marked, although a dialog covers everything else.
    draw(&mut app);
    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    assert_eq!(copied(&mut app), Some(address));
    assert!(app.to_sign_in.is_empty() && app.to_session.is_empty());

    // The first row is not covered, and has nothing of the sign-in.
    assert_eq!(drag(&mut app, (1, 0), (9, 0)), None);
    assert!(!draw(&mut app).contains("behind it"));
}

#[test]
fn what_is_said_about_a_copy_goes_away_without_a_key() {
    for mut app in [reading("first\n"), talking("first")] {
        let at =
            |app: &mut App, after| text(render_at(app, now() + after, SIZE).backend().buffer());
        let (from, to) = (place(&mut app, "first"), end_of(&mut app, "first"));
        assert_eq!(drag(&mut app, from, to).as_deref(), Some("first"));

        let said = "Sent 1 line to the clipboard of your terminal.";
        assert!(at(&mut app, Duration::ZERO).contains(said));
        let almost = STAYS.saturating_sub(Duration::from_millis(1));
        assert!(at(&mut app, almost).contains(said));
        let after = at(&mut app, STAYS);
        assert!(!after.contains(said), "{after}");
    }
}

#[test]
fn a_diff_is_copied_without_what_is_drawn_around_it() {
    let (overview, _) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    app.clipboard.copies = true;
    draw(&mut app);
    let patch = "@@ -1,2 +1,2 @@\n-\told(1)\n+\tnew(1)\n   end\n";
    let results = changed(results(&overview), &[], &[("a.rs", Some((1, 1)))]);
    open(&mut app, results, &|_| [patch.to_owned(), String::new()]);
    app.event(Event::Key(KeyCode::Char('G').into()));
    answer(&mut app, &|_| [patch.to_owned(), String::new()]);

    let (from, to) = (place(&mut app, "@@ -1,2"), end_of(&mut app, "  end"));
    let copied = drag(&mut app, from, to);

    assert_eq!(copied.as_deref(), Some(patch.trim_end()));
}

#[test]
fn blanks_at_the_end_of_a_line_are_copied_but_no_carriage_return() {
    let half = "a".repeat(4095);
    let output = format!("from\r\nblank \t\n{half} b\nuntil\n");
    let mut app = reading(&output);
    for key in ['l', 'g'] {
        app.event(Event::Key(KeyCode::Char(key).into()));
    }
    let from = place(&mut app, "from");
    mouse(&mut app, MouseEventKind::Down(LEFT), from);
    for _ in 0..40 {
        mouse(&mut app, MouseEventKind::ScrollDown, from);
    }
    let to = end_of(&mut app, "until");
    mouse(&mut app, MouseEventKind::Drag(LEFT), to);
    mouse(&mut app, MouseEventKind::Up(LEFT), to);

    let expected = format!("from\nblank \t\n{half} b\nuntil");
    assert_eq!(copied(&mut app), Some(expected));
}

#[test]
fn the_reason_above_the_text_can_be_copied() {
    let overview = task(18, TaskState::NeedsReview, "a reason", 60);
    let (_, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    app.clipboard.copies = true;
    draw(&mut app);
    open(&mut app, results, &|_| ["x\n".to_owned(), String::new()]);
    draw(&mut app);
    let area = app.hits.text(Place::Note).unwrap();

    let copied = drag(&mut app, (area.x, area.y), (area.right(), area.bottom()));

    let reason = "protected file changed: The tests are protected";
    assert_eq!(copied.as_deref(), Some(reason));
}

#[test]
fn a_line_that_is_only_wrapped_has_no_break_and_a_triple_click_takes_all_of_it() {
    let long: Vec<String> = (0..60).map(|number| format!("word{number}")).collect();
    let long = long.join(" ");
    for mut app in [
        reading(&format!("before\n{long}\nafter\n")),
        talking(&format!("before\r\n{long}\r\nafter")),
    ] {
        let (from, to) = (place(&mut app, "before"), end_of(&mut app, "after"));
        assert!(to.1 - from.1 > 3, "it is wrapped");
        let expected = format!("before\n{long}\nafter");
        assert_eq!(drag(&mut app, from, to), Some(expected));
        // In the last row of the line.
        let (from, to) = (place(&mut app, "ord58"), end_of(&mut app, "word59"));
        assert!(from.1 > place(&mut app, "word0").1 + 1);
        assert_eq!(drag(&mut app, from, to).as_deref(), Some("ord58 word59"));

        let at = place(&mut app, "word30");
        for _ in 0..3 {
            click(&mut app, at);
        }
        let sent = String::from_utf8(app.clipboard.take().unwrap()).unwrap();
        let last = sent.rsplit("\x1b]52;c;").next().unwrap();
        assert_eq!(last, format!("{}\x1b\\", STANDARD.encode(&long)));
    }
}

#[test]
fn a_selection_over_a_break_between_words_copies_the_text_as_it_was_written() {
    let (overview, results) = with_a_note();
    let note = results.details.agent_runs[0].note.as_ref().unwrap();
    let written = note.text.clone();
    let mut app = app(Scheme::Plain, vec![overview]);
    app.clipboard.copies = true;
    draw(&mut app);
    open(&mut app, results, &|_| ["x\n".to_owned(), String::new()]);
    let screen = draw(&mut app);
    let body = app.hits.text(Place::Text).unwrap();
    let row = |y: u16| -> String {
        let line = screen.lines().nth(usize::from(y)).unwrap();
        let shown = line.chars().skip(usize::from(body.x));
        shown.take(usize::from(body.width)).collect()
    };
    let (x, y) = place(&mut app, "If the server");
    let (first, second) = (row(y), row(y + 1));
    let (first, second) = (first.trim_end(), second.trim_end());
    assert!(!second.starts_with(' '), "{second:?}");
    let both = format!("{first} {second}");
    assert!(written.contains(&both), "{both:?} is not in {written:?}");

    let end = u16::try_from(width(second)).unwrap() - 1;
    let over = drag(&mut app, (x, y), (body.x + end, y + 1));
    assert_eq!(over, Some(both));
    // From the end of the first row on, beyond what is drawn of it.
    let last = second.split(' ').next().unwrap();
    let after = (body.x + body.width - 1, y);
    let to = (body.x + u16::try_from(width(last)).unwrap() - 1, y + 1);
    let over = drag(&mut app, after, to);
    assert_eq!(over.as_deref().map(str::trim_start), Some(last));

    let at = (body.x, y + 1);
    click(&mut app, at);
    click(&mut app, at);
    assert_eq!(copied(&mut app).as_deref(), Some(last));
    click(&mut app, at);
    let paragraph = written
        .lines()
        .find(|line| line.starts_with("If the"))
        .unwrap();
    assert_eq!(copied(&mut app).as_deref(), Some(paragraph));
}

#[test]
fn a_reason_in_the_history_is_copied_without_the_indent_of_its_rows() {
    let mut app = history_chosen(Scheme::Plain, SIZE, 1);
    app.clipboard.copies = true;
    let history = many_stops(1);
    let reason = history.entries[0].reason.clone().unwrap();
    give_history(&mut app, Ok(history));

    let (from, to) = (place(&mut app, "test: exit"), end_of(&mut app, "45m"));
    let below = (from.0, from.1 + 1);
    assert_eq!(to.1, below.1, "it is wrapped once");
    assert_eq!(drag(&mut app, from, to), Some(reason.clone()));

    // The rows below begin where the reason does.
    let screen = draw(&mut app);
    let row = screen.lines().nth(below.1.into()).unwrap();
    let row: String = row.chars().skip(below.0.into()).collect();
    let row = &row[..row.find("45m").unwrap() + 3];
    assert!(reason.ends_with(&format!(" {row}")), "{row:?}");
    let left = app.hits.text(Place::Text).unwrap().x;
    // What is left of them is no text, up to the last empty column.
    for x in [left, below.0 - 1, below.0] {
        let over = drag(&mut app, (x, below.1), to);
        assert_eq!(over.as_deref(), Some(row), "from {x}");
    }
    let second = (below.0 + 1, below.1);
    assert_eq!(drag(&mut app, second, to).as_deref(), Some(&row[1..]));
}

#[test]
fn a_double_click_takes_a_word_also_over_the_end_of_a_row() {
    let columns = {
        let app = talking("");
        usize::from(app.hits.text(Place::Agent).unwrap().width)
    };
    let fill = "x ".repeat(columns / 2 - 2);
    let output = format!("see (src/main.rs:12) 「読む」\r\n{fill}wrapped-word 検索 end");
    let mut app = talking(&output);
    for (part, word) in [
        ("main", "src/main.rs"),
        ("wra", "wrapped-word"),
        ("rd 検", "wrapped-word"),
        ("検索", "検索"),
        ("む", "読む"),
        ("(", "("),
    ] {
        let at = place(&mut app, part);
        app.clock += Duration::from_secs(1);
        click(&mut app, at);
        assert_eq!(copied(&mut app), None, "one click copies nothing");
        click(&mut app, at);
        assert_eq!(copied(&mut app).as_deref(), Some(word), "{part}");
    }

    // Too late for a double click.
    let at = place(&mut app, "end");
    click(&mut app, at);
    app.clock += super::AGAIN;
    click(&mut app, at);
    assert_eq!(copied(&mut app), None);
}

#[test]
fn no_character_is_cut_wherever_a_drag_begins_and_ends() {
    for (language, line) in LANGUAGES {
        let all: Vec<&str> = line.graphemes(true).collect();
        for mut app in [reading(&format!("{line}\n")), talking(line)] {
            let start = place(&mut app, all[0]);
            let end = u16::try_from(width(line)).unwrap().min(40);
            for from in 0..end {
                for to in (0..end).step_by(3).filter(|to| *to != from) {
                    let at = |x| (start.0 + x, start.1);
                    let Some(copied) = drag(&mut app, at(from), at(to)) else {
                        continue;
                    };
                    let parts: Vec<&str> = copied.graphemes(true).collect();
                    let is_whole = all.windows(parts.len()).any(|part| part == parts);
                    assert!(is_whole, "{language}: {copied:?} from {from} to {to}");
                }
            }
            let copied = drag(&mut app, start, (SIZE.0 - 1, SIZE.1 - 1));
            assert_eq!(copied.as_deref(), Some(line), "{language}");
        }
    }
}

#[test]
fn a_drag_beyond_an_edge_scrolls_and_all_of_it_is_copied() {
    let lines: Vec<String> = (1..=200).map(|line| format!("line {line:03}")).collect();
    let mut log = reading(&format!("{}\n", lines.join("\n")));
    let mut agent = talking(&lines.join("\r\n"));
    // Up through what has scrolled away, and down through the log.
    for (app, first, beyond) in [
        (&mut log, "line 00", SIZE.1 - 1),
        (&mut agent, "line 200", 0),
    ] {
        if app.details.is_some() {
            app.event(Event::Key(KeyCode::Char('l').into()));
            app.event(Event::Key(KeyCode::Char('g').into()));
        }
        let from = place(app, first);
        hold(app, from, (from.0, beyond));
        assert!(app.selects_again_in().is_some());
        let start = app.clock;
        for step in 1..=100 {
            // Each drawing sets the clock of the app.
            app.clock = start + super::STEP * step;
            app.go_on_selecting();
            draw(app);
        }
        assert_eq!(app.clipboard.take(), None);
        let end = if beyond == 0 { from.0 } else { from.0 + 20 };
        mouse(app, MouseEventKind::Drag(LEFT), (end, beyond));
        mouse(app, MouseEventKind::Up(LEFT), (end, beyond));

        let copied = copied(app).unwrap();
        assert!(copied.starts_with("line 001\nline 002\n"), "{copied}");
        let whole: Vec<&str> = copied.lines().filter(|line| line.len() == 8).collect();
        assert!(whole.len() >= 199, "{copied}");
        assert!(
            whole
                .iter()
                .zip(&lines)
                .all(|(copied, line)| copied == line)
        );
        assert_eq!(app.selects_again_in(), None);
    }
}

/// Where the cells are that are selected, without color.
fn marked_cells(app: &mut App) -> Vec<(u16, u16)> {
    let buffer = render(app, SIZE.0, SIZE.1);
    let marked = Modifier::REVERSED | Modifier::UNDERLINED;
    let cells = buffer.area.positions();
    let cells = cells.filter(|at| buffer[*at].modifier.contains(marked));
    cells.map(|at| (at.x, at.y)).collect()
}

#[test]
fn the_wheel_scrolls_while_the_button_is_held_and_the_place_stays_after_the_release() {
    let lines: Vec<String> = (1..=200).map(|line| format!("line {line:03}")).collect();
    let mut agent = talking(&lines.join("\r\n"));
    let at = place(&mut agent, "line 190");
    let pointer = (at.0 + 3, at.1);
    hold(&mut agent, at, pointer);
    for _ in 0..3 {
        mouse(&mut agent, MouseEventKind::ScrollUp, pointer);
    }
    mouse(&mut agent, MouseEventKind::ScrollDown, pointer);
    // The text has moved down by 6 rows below the pointer.
    let first = place(&mut agent, "line 184");
    assert_eq!(first, at);
    let marked = marked_cells(&mut agent);
    assert_eq!(marked.first(), Some(&pointer));
    assert_eq!(marked.last(), Some(&(at.0, at.1 + 6)));
    mouse(&mut agent, MouseEventKind::Up(LEFT), pointer);
    let expected = format!("{}\nl", &lines[183..189].join("\n")[3..]);
    assert_eq!(copied(&mut agent), Some(expected));
    assert_eq!(place(&mut agent, "line 184"), at);
    assert_eq!(marked_cells(&mut agent), []);

    let mut app = talking_like_the_design(Scheme::Plain, SIZE);
    app.clipboard.copies = true;
    draw(&mut app);
    let (from, to) = (
        place(&mut app, "## Failed"),
        end_of(&mut app, "15 minutes."),
    );
    hold(&mut app, from, to);
    mouse(&mut app, MouseEventKind::ScrollDown, to);
    draw(&mut app);
    mouse(&mut app, MouseEventKind::ScrollUp, to);
    mouse(&mut app, MouseEventKind::ScrollDown, to);
    let held = draw(&mut app);
    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    let copied = copied(&mut app).unwrap();
    assert!(
        copied.starts_with("## Failed logins\n \n+After 5 failed"),
        "{copied}"
    );
    assert!(
        copied.contains("the address is refused\n+for 15 minutes.\n"),
        "{copied}"
    );
    assert!(!held.contains("## Failed"), "{held}");
    assert!(
        !draw(&mut app).contains("## Failed"),
        "it does not jump back"
    );
}

#[test]
fn the_text_moves_faster_the_further_away_the_pointer_is_but_only_once_in_a_while() {
    let lines: Vec<String> = (1..=200).map(|line| format!("line {line:03}")).collect();
    let mut app = reading(&lines.join("\n"));
    for key in ['l', 'g'] {
        app.event(Event::Key(KeyCode::Char(key).into()));
    }
    let from = place(&mut app, "line 001");
    let bottom = app.hits.text(Place::Text).unwrap().bottom();
    let top = |app: &mut App| {
        app.selection
            .as_mut()
            .unwrap()
            .still
            .under((0, 0), (80, 20))
    };
    hold(&mut app, from, (from.0, bottom));
    assert_eq!(top(&mut app).start.line, 1);
    app.clock += super::STEP / 2;
    app.go_on_selecting();
    assert_eq!(top(&mut app).start.line, 1, "it is too early");
    app.clock += super::STEP / 2;
    app.go_on_selecting();
    assert_eq!(top(&mut app).start.line, 2);
    app.clock += super::STEP;
    mouse(&mut app, MouseEventKind::Drag(LEFT), (from.0, bottom + 2));
    assert_eq!(top(&mut app).start.line, 5);
    // Back in the text, nothing moves.
    mouse(&mut app, MouseEventKind::Drag(LEFT), (from.0, bottom - 1));
    app.clock += super::STEP;
    app.go_on_selecting();
    assert_eq!(top(&mut app).start.line, 5);
    assert_eq!(app.selects_again_in(), None);
}

#[test]
fn a_press_in_the_empty_column_beside_the_text_selects_and_one_further_out_does_not() {
    let mut app = reading("some text\n");
    let from = place(&mut app, "some");
    let body = app.hits.text(Place::Text).unwrap();
    for (x, can) in [
        (body.x - 2, false),
        (body.x - 1, true),
        (body.right(), true),
        (body.right() + 1, false),
    ] {
        // To the other side of the text.
        let to = if x < from.0 { body.right() } else { body.x };
        let copied = drag(&mut app, (x, from.1), (to, from.1));
        assert_eq!(copied.as_deref(), can.then_some("some text"), "{x}");
    }
}

#[test]
fn what_is_copied_is_what_was_shown_although_the_text_changes_meanwhile() {
    let mut app = talking("one\r\ntwo\r\nthree");
    let (from, to) = (place(&mut app, "one"), end_of(&mut app, "three"));
    hold(&mut app, from, to);
    let shown = draw(&mut app);
    print(
        &mut app,
        &format!("\x1b[2J\x1b[H{}", "other\r\n".repeat(100)),
    );
    assert!(draw(&mut app).contains("two"), "{shown}");
    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    assert_eq!(copied(&mut app).as_deref(), Some("one\ntwo\nthree"));
    assert!(!draw(&mut app).contains("two"));

    let mut app = reading("one\ntwo\nthree\n");
    let (from, to) = (place(&mut app, "one"), end_of(&mut app, "three"));
    hold(&mut app, from, to);
    let reading = app.wanted().unwrap().reading;
    let piece = |text: &str| Piece {
        restarts: true,
        bytes: text.as_bytes().to_vec(),
    };
    let text = Ok([piece("another\nlog\n"), piece("")]);
    app.read(Read::Text { reading, text });
    assert!(draw(&mut app).contains("two"));
    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    assert_eq!(copied(&mut app).as_deref(), Some("one\ntwo\nthree"));
    assert!(draw(&mut app).contains("another"));
}

#[test]
fn an_agent_that_asked_for_the_mouse_gets_the_drag() {
    let mut app = talking("some text\x1b[?1002h\x1b[?1006h");
    let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));

    assert_eq!(drag(&mut app, from, to), None);

    let typed: Vec<u8> = app
        .to_session
        .drain(..)
        .filter_map(|command| match command {
            Command::Type(bytes) => Some(bytes),
            _ => None,
        })
        .flatten()
        .collect();
    let typed = String::from_utf8(typed).unwrap();
    assert_eq!(typed, "\x1b[<0;1;1M\x1b[<32;9;1M\x1b[<0;9;1m");
}

/// Protects `docs/security-model.md#what-nook-protects`, "Output cannot control your terminal."
#[test]
fn an_agent_writes_the_clipboard_only_once_after_the_mouse_was_released_in_it() {
    let write = |text: &str| format!("\x1b]52;c;{}\x07", STANDARD.encode(text));
    let mut app = talking("some text\x1b[?1002h\x1b[?1006h");
    let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));

    print(&mut app, &write("without any input"));
    app.event(Event::Key(KeyCode::Char('y').into()));
    print(&mut app, &write("after a key"));
    hold(&mut app, from, to);
    print(&mut app, &write("while the button is held"));
    assert_eq!(app.clipboard.take(), None);

    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    print(&mut app, "\x1b]52;c;?\x07");
    assert_eq!(app.clipboard.take(), None, "it may not read the clipboard");
    assert!(app.to_session.iter().all(|command| {
        !matches!(command, Command::Type(bytes) if bytes.windows(3).any(|it| it == b"]52"))
    }));
    let both = [write("a\x1b]0;x\x07b\nc"), write("second")].concat();
    print(&mut app, &both);
    assert_eq!(copied(&mut app).as_deref(), Some("ab\nc"));
    assert!(draw(&mut app).contains("Sent 2 lines to the clipboard"));
    print(&mut app, &write("third"));
    assert_eq!(app.clipboard.take(), None, "once for each release");

    click(&mut app, to);
    app.event(Event::Key(KeyCode::Char('y').into()));
    print(&mut app, &write("after the mouse and then a key"));
    click(&mut app, to);
    app.clock += Duration::from_secs(1);
    print(&mut app, &write("too late"));
    assert_eq!(app.clipboard.take(), None);
}

#[test]
fn nothing_is_selected_or_copied_if_it_is_turned_off() {
    let mut app = reading("some text\n");
    app.clipboard.copies = false;
    let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));
    click(&mut app, from);
    let before = draw(&mut app);
    hold(&mut app, from, to);
    assert!(app.selection.is_none());
    assert_eq!(draw(&mut app), before);
    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    assert_eq!(app.clipboard.take(), None);

    let mut app = talking("some text\x1b[?1000h\x1b[?1006h");
    app.clipboard.copies = false;
    let at = place(&mut app, "some");
    click(&mut app, at);
    print(&mut app, "\x1b]52;c;YWI=\x07");
    assert_eq!(app.clipboard.take(), None);
    assert_eq!(app.bottom, Bottom::Keys);
}

#[test]
fn esc_ends_a_selection_and_copies_nothing() {
    let mut app = reading("some text\n");
    let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));
    hold(&mut app, from, to);
    app.event(Event::Key(KeyCode::Esc.into()));
    assert!(app.details.is_some(), "the details stay open");
    mouse(&mut app, MouseEventKind::Up(LEFT), to);
    assert_eq!(app.clipboard.take(), None);

    // Neither does one whose text is somewhere else now.
    hold(&mut app, from, to);
    render(&mut app, 100, 30);
    assert!(app.selection.is_none());
    draw(&mut app);

    // Any other key does what it always does.
    hold(&mut app, from, to);
    app.event(Event::Key(KeyCode::Char('?').into()));
    assert!(app.help.is_some() && app.selection.is_none());
}

#[test]
fn a_selection_stays_in_the_area_where_it_began() {
    let mut app = reading("some text\n");
    let from = end_of(&mut app, "some");
    assert_eq!(drag(&mut app, from, (0, from.1)).as_deref(), Some("some"));
}
