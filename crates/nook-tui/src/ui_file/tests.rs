use std::cell::RefCell;

use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;
use nook_words::{Language, with_language};

use super::{Watch, watch};
use crate::Message;
use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::motion::Motion;
use crate::theme::Scheme;
use crate::ui_settings::{Look, Setting, UI_FILE, look};

use ratatui::crossterm::event::KeyCode;

fn file(text: &str) -> Look {
    Look::Text(text.to_owned())
}

fn started(look: &Look) -> App {
    let mut app = blank_app(Scheme::Plain);
    app.begin_with_settings(look);
    app
}

thread_local! {
    static SPOKEN: RefCell<Vec<Language>> = const { RefCell::new(Vec::new()) };
}

/// `docs/terminal-ui/settings.md#the-language`
#[test]
fn the_language_of_the_file_is_spoken_at_the_start_and_when_it_changes() {
    let look = |tag: &str| file(&format!("[screen]\nlanguage = \"{tag}\"\n"));
    let mut app = blank_app(Scheme::Plain);
    app.speaks = |language| SPOKEN.with_borrow_mut(|all| all.push(language));
    app.begin_with_settings(&look("ja"));
    app.settings_changed(&look("de"));
    // A mistake changes nothing.
    app.settings_changed(&look("xx"));
    let spoken = SPOKEN.with_borrow(Vec::clone);
    assert_eq!(
        spoken,
        [Language::Japanese, Language::German, Language::German]
    );
}

/// What is said about the file is found again by this.
#[test]
fn in_every_language_a_message_about_the_file_begins_with_its_name() {
    for language in Language::ALL {
        with_language(language, || {
            let mut app = started(&file("[notify]\nsound = false\n"));
            for now in [
                file("[notify]\n"),
                file("[notify]\nsound = 1\n"),
                file("[notify]\nsound = false\n"),
                file(""),
                Look::Missing,
            ] {
                app.settings_changed(&now);
                let (Bottom::Wrong(text) | Bottom::Done { text, .. }) = &app.bottom else {
                    panic!("nothing is said in {language:?}");
                };
                assert!(text.starts_with(UI_FILE), "{language:?}: {text}");
            }
        });
    }
}

/// The notification, the bell, the clipboard, the mark that turns, and the row of keys.
fn does(app: &App) -> [bool; 5] {
    let Motion { is_on: turns, .. } = app.motion();
    let notify = app.notifier.settings;
    [
        notify.desktop,
        notify.sound,
        app.clipboard.copies,
        turns,
        app.look().has_hints,
    ]
}

const OFF: [(Setting, &str); 5] = [
    (Setting::Desktop, "[notify]\ndesktop = false\n"),
    (Setting::Sound, "[notify]\nsound = false\n"),
    (Setting::Copy, "[clipboard]\ncopy = false\n"),
    (Setting::Motion, "[screen]\nmotion = false\n"),
    (Setting::Hints, "[screen]\nhints = false\n"),
];

/// `docs/terminal-ui/settings.md#the-file`
#[test]
fn each_setting_counts_at_the_start_and_when_the_file_changes() {
    for (index, (setting, off)) in OFF.into_iter().enumerate() {
        let mut expected = [true; 5];
        expected[index] = false;
        let mut app = started(&file(off));
        assert_eq!(does(&app), expected, "{setting}");
        assert_eq!(app.bottom, Bottom::Keys, "{setting}");

        app.settings_changed(&file("# all on\n"));
        assert_eq!(does(&app), [true; 5], "{setting}");
        let says = format!("~/.nook/ui.toml has changed: {setting} = true.");
        assert_eq!(app.bottom, Bottom::done(says));

        app.settings_changed(&file(off));
        assert_eq!(does(&app), expected, "{setting}");
        let says = format!("~/.nook/ui.toml has changed: {setting} = false.");
        assert_eq!(app.bottom, Bottom::done(says));
    }
}

#[test]
fn what_is_wrong_at_the_start_is_said_in_one_row() {
    for (wrong, says) in [
        (
            "[notify]\nsound = 1\n",
            "~/.nook/ui.toml, line 2: notify.sound: expected a boolean, found integer.",
        ),
        (
            "\"two\\nrows\" = 1\n",
            "~/.nook/ui.toml, line 1: two rows: unknown name, expected one of: notify, clipboard, \
             screen, keys, tui, gui.",
        ),
    ] {
        let app = started(&file(wrong));
        assert_eq!(app.bottom, Bottom::Wrong(says.to_owned()));
    }
}

#[test]
fn a_mistake_in_the_file_is_said_with_its_line_and_with_what_was_taken() {
    let mut app = started(&file("[notify]\nsound = false\n"));
    let line_2 = "~/.nook/ui.toml, line 2: notify.sound: expected a boolean, found integer.";
    for (now, says) in [
        ("[notify]\nsound = 1\n", line_2.to_owned()),
        (
            "[notify]\nsound = 1\ndesktop = false\n",
            format!("{line_2} New: notify.desktop = false."),
        ),
        (
            "[notify]\nsound = 1\ndesktop = false\nvolume = 1\n[colors]\n",
            format!("{line_2} `nook ui` lists 2 more."),
        ),
    ] {
        app.settings_changed(&file(now));
        assert_eq!(app.bottom, Bottom::Wrong(says));
        assert!(!app.notifier.settings.sound);
    }

    let right = file("[notify]\nsound = false\ndesktop = false\n");
    app.settings_changed(&right);
    let says = "~/.nook/ui.toml has no mistake anymore.";
    assert_eq!(app.bottom, Bottom::done(says));
}

#[test]
fn a_change_does_not_close_what_the_user_types() {
    let mut app = started(&Look::Missing);
    press(&mut app, KeyCode::Char('/'));
    let field = app.bottom.clone();
    assert!(matches!(field, Bottom::Find(_)));
    app.settings_changed(&file("[notify]\nsound = false\n"));
    assert_eq!(app.bottom, field);
    assert!(!app.notifier.settings.sound);
    press(&mut app, KeyCode::Esc);
    let says = "~/.nook/ui.toml has changed: notify.sound = false.";
    assert_eq!(app.bottom, Bottom::done(says));
}

/// `docs/terminal-ui/board.md#messages`: they stay until the next key.
#[test]
fn a_change_does_not_take_away_what_nobody_has_read() {
    let mut app = started(&Look::Missing);
    let failed = Bottom::Wrong("The push failed.".to_owned());
    let waits = Bottom::Message("The agent is back.".to_owned());
    app.bottom = failed.clone();
    app.later = Some(waits.clone());
    app.settings_changed(&file("[notify]\nsound = false\n"));
    assert!(!app.notifier.settings.sound);
    let both_off = "[notify]\nsound = false\n[clipboard]\ncopy = false\n";
    app.settings_changed(&file(both_off));
    assert_eq!(app.bottom, failed);
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.bottom, waits);
    press(&mut app, KeyCode::Char('j'));
    let says = "~/.nook/ui.toml has changed: notify.sound = false, clipboard.copy = false.";
    assert_eq!(app.bottom, Bottom::done(says));
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.bottom, Bottom::Keys);

    let stopped = Bottom::done("Stopped task 1.");
    app.bottom = stopped.clone();
    app.settings_changed(&file("[notify]\nsound = true\n"));
    assert_eq!(app.bottom, stopped);
}

#[test]
fn a_file_counts_once_two_looks_find_the_same() {
    let (a, b) = (file("a"), file("b"));
    let mut watch = Watch {
        told: a.clone(),
        last: a.clone(),
    };
    for (now, told) in [
        (&a, false),
        (&b, false),
        (&b, true),
        (&b, false),
        // It is empty only while somebody writes it.
        (&file(""), false),
        (&b, false),
        (&b, false),
        (&Look::Missing, false),
        (&a, false),
        (&a, true),
    ] {
        let expected = told.then(|| now.clone());
        assert_eq!(watch.next(now.clone()), expected, "{now:?}");
    }
}

#[test]
fn the_watch_tells_the_file_and_ends_with_the_ui() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    std::fs::write(home.path().join("ui.toml"), "[screen]\nhints = false\n").unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let watching = scope.spawn(|| watch(&nook, Look::Missing, &sender));
        let Ok(Message::Settings(now)) = receiver.recv() else {
            panic!("the settings are told");
        };
        assert_eq!(now, look(&nook));
        drop(receiver);
        std::fs::remove_file(home.path().join("ui.toml")).unwrap();
        watching.join().unwrap();
    });
}

fn rows(app: &mut App, (width, height): (u16, u16)) -> Vec<String> {
    let screen = text(&render(app, width, height));
    screen.lines().map(str::to_owned).collect()
}

fn place_of_said(rows: &[String], is_window: bool) -> (usize, usize) {
    let found = rows.iter().enumerate();
    let mut found = found.filter_map(|(y, row)| Some((y, row.split_once(SAID)?.0)));
    let (y, before) = found.next().expect("it is said");
    let edge = before.trim_end().chars().count();
    (y, if is_window { edge - 1 } else { 0 })
}

fn inside(rows: &[String], side: usize) -> Vec<String> {
    let rows = rows.iter().map(|row| {
        let all = row.chars().count();
        row.chars().skip(side).take(all - 2 * side).collect()
    });
    rows.collect()
}

const SAID: &str = "Something was said.";

type Make = fn((u16, u16), bool) -> App;

fn set_hints(app: &mut App, is_on: bool) {
    let look = file(&format!("[screen]\nhints = {is_on}\n"));
    app.begin_with_settings(&look);
}

fn board((width, height): (u16, u16), has_hints: bool) -> App {
    let (tasks, results) = like_the_design();
    let mut app = app(Scheme::Plain, tasks);
    set_hints(&mut app, has_hints);
    app.here().usage = Some(usage([5, 49]));
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(&mut app, width, height);
    give_results(&mut app, results);
    app
}

fn many(_: (u16, u16), has_hints: bool) -> App {
    let tasks = (1..=60).map(|id| {
        task(
            id,
            nook_protocol::task::TaskState::NeedsReview,
            "changed",
            60,
        )
    });
    let mut app = app(Scheme::Plain, tasks.collect());
    set_hints(&mut app, has_hints);
    app
}

fn after(app: App, keys: &str) -> App {
    let mut app = app;
    type_keys(&mut app, keys);
    app
}

fn talk(size: (u16, u16), has_hints: bool) -> App {
    let running = task(3, nook_protocol::task::TaskState::Running, "started", 60);
    let running = nook_protocol::task::Task {
        interactive: true,
        ..running
    };
    let mut app = app(Scheme::Plain, vec![running]);
    set_hints(&mut app, has_hints);
    render(&mut app, size.0, size.1);
    talk_to(&mut app, 3, size, numbered("line", 60).as_bytes());
    app
}

/// `docs/terminal-ui/settings.md#the-file`
#[test]
fn without_hints_every_screen_has_one_row_more_and_says_what_it_says_in_the_last() {
    let screens: [(&str, Make, bool); 7] = [
        ("board", board, false),
        ("list", |size, on| after(board(size, on), "\u{10}"), false),
        ("many", many, false),
        ("details", |size, on| after(board(size, on), "\n"), true),
        ("closed", |size, on| after(board(size, on), "v"), true),
        ("no closed", |size, on| after(many(size, on), "v"), true),
        ("talk", talk, true),
    ];
    for (name, make, is_window) in screens {
        for (width, height) in [(120, 34), (80, 24), (60, 20)] {
            let more = (width, height + 1);
            let mut with = make(more, true);
            with.bottom = Bottom::Message(SAID.to_owned());
            let with = rows(&mut with, more);
            let (said, side) = place_of_said(&with, is_window);
            let mut with = inside(&with, side);
            let keys = with.remove(said + 1);
            assert!(!keys.trim_matches(['│', ' ']).is_empty(), "{name}: {keys}");

            let mut without = make((width, height), false);
            without.bottom = Bottom::Message(SAID.to_owned());
            let without = inside(&rows(&mut without, (width, height)), side);
            // Below a window is the board, and the last row of that is not the same.
            let end = if is_window { said + 2 } else { said + 1 };
            let (with, without) = (with[..end].join("\n"), without[..end].join("\n"));
            assert_eq!(without, with, "{name} at {width} x {height}");
        }
    }
}

#[test]
fn without_hints_the_last_row_has_only_the_usage_until_something_is_said() {
    let size = (120, 34);
    let last = |app: &mut App| rows(app, size).pop().unwrap();
    let mut with = board(size, true);
    let mut without = board(size, false);
    let usage = last(&mut without);
    assert!(usage.contains("49%"), "{usage}");
    let keys = last(&mut with);
    let add = "  + Add a project    │";
    let shown = usage.strip_prefix(add).expect("the list is beside it");
    assert!(keys.ends_with(shown.trim_start()), "{keys}");
    assert!(keys.contains("space More") && !usage.contains("space More"));
    type_keys(&mut without, " ");
    assert!(without.menu.is_some());
    type_keys(&mut without, "\u{1b}");

    without.bottom = Bottom::Wrong(SAID.to_owned());
    let said = last(&mut without);
    assert!(said.contains(SAID) && !said.contains("49%"), "{said}");
    without.bottom = Bottom::Keys;

    type_keys(&mut without, "/find");
    let field = last(&mut without);
    assert!(field.starts_with(&format!("{add} /find")), "{field}");
    type_keys(&mut with, "/find");
    let field = last(&mut with);
    assert!(field.starts_with(" /find"), "{field}");

    let narrow = (60, 20);
    let mut app = after(board(narrow, false), "\u{10}");
    app.here().usage = Some(usage_of_both([100, 49], [100, 40]));
    let row = rows(&mut app, narrow).pop().unwrap();
    assert!(row.starts_with(add), "{row}");
}
