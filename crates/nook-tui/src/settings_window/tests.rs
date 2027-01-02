use std::path::Path;

use nook_client::at_login::AtLogin;
use nook_client::ui_settings::{
    Change, KeyAction, Keys, Look, Part, Setting, Settings, Switches, Value, What,
};
use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;
use nook_words::{Language, with_language};

use super::Over;
use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::golden::golden_screens;
use crate::parts::control;
use crate::theme::Scheme;
use crate::ui::Does;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};

const SMALL: (u16, u16) = (80, 24);

/// The app has other values than the terminal, and one line is wrong.
const MIXED: &str = "[notify]\nsound = false\nvolume = 3\n\n[tui.notify]\nsound = true\n\n\
                     [gui.screen]\nmotion = false\n\n[keys.board]\napprove = \"w\"\n\n\
                     [keys.details]\nreject = \"e\"\n\n[gui.keys.board]\nusage = \"x\"\n";

fn switches_in(home: &Path) -> Switches {
    let nook = NookDir::new(home);
    Switches {
        at_login: Ok(AtLogin::of(Path::new("/opt/nook"), home, &nook)),
        nook,
    }
}

fn file(text: &str) -> Look {
    Look::Text(text.to_owned())
}

/// On the board, before the window is open.
fn with_file(scheme: Scheme, size: (u16, u16), text: &str) -> App {
    let mut app = app(scheme, like_the_design().0);
    app.begin_with_settings(&file(text));
    app.bottom = Bottom::Keys;
    render(&mut app, size.0, size.1);
    app
}

fn opened(scheme: Scheme, size: (u16, u16), text: &str, keys: &str) -> App {
    let mut app = with_file(scheme, size, text);
    press_keys(&mut app, ",");
    app.settle_switches(&switches_in(TempHome::new().path()));
    press_keys(&mut app, keys);
    render(&mut app, size.0, size.1);
    app
}

fn plain(text: &str, keys: &str) -> App {
    opened(Scheme::Plain, SMALL, text, keys)
}

fn changes(app: &mut App) -> Vec<Change> {
    std::mem::take(&mut app.settings_window.changes)
}

fn shown(app: &mut App) -> String {
    text(&render(app, SMALL.0, SMALL.1))
}

/// To the row with this name, as somebody does who reads the screen.
fn go_to(app: &mut App, name: &str) {
    press_keys(app, "g");
    for _ in 0..200 {
        let open = app.settings_window.open.as_ref().unwrap();
        if matches!(open.chosen(), Some(super::Item::Row(row)) if row.name == name) {
            return;
        }
        press_keys(app, "j");
    }
    panic!("there is no {name}");
}

fn screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let with = |text, keys| opened(scheme, size, text, keys);
    let mut refused = with("", "\t\t\t\n");
    press_keys(&mut refused, "1");
    let mut failed = with("", "j\n");
    let why = "~/.nook/ui.toml cannot be written: Permission denied (os error 13)";
    failed.settings_saved(Err(why.to_owned()));
    vec![
        ("settings", with("", "")),
        ("settings-differ", with(MIXED, "\tj")),
        ("settings-language", with("", "\n")),
        ("settings-failed", failed),
        ("settings-keys", with(MIXED, "\t\t\t")),
        ("settings-keys-found", with(MIXED, "\t\t\t/project")),
        ("settings-press", refused),
        ("settings-taken", {
            let mut app = with("", "\t\t\t");
            go_to(&mut app, "Approve");
            press_keys(&mut app, "\nf");
            app
        }),
        ("settings-take-over", with(MIXED, "G\n")),
        ("settings-nothing-differs", with("", "G\n")),
    ]
}

/// The lowest row but one.
#[test]
fn the_merge_by_nook_is_turned_on_in_the_file_of_the_daemon() {
    let home = TempHome::new();
    let switches = switches_in(home.path());
    let nook = &switches.nook;
    let mut app = with_file(Scheme::Plain, SMALL, "");
    app.settle_switches(&switches);
    press_keys(&mut app, ",Gk");
    app.settle_switches(&switches);
    let row = |app: &mut App| {
        let screen = shown(app);
        let row = screen.lines().find(|row| row.contains("Merge by itself"));
        row.unwrap_or_else(|| panic!("{screen}")).to_owned()
    };
    assert!(row(&mut app).contains("Off"));
    for (value, written) in [("On", "true"), ("Off", "false")] {
        press(&mut app, KeyCode::Enter);
        app.settle_switches(&switches);
        assert!(row(&mut app).contains(value));
        let file = std::fs::read_to_string(nook.config_file()).unwrap();
        assert_eq!(file, format!("[pull_request]\nauto_merge = {written}\n"));
    }
    assert!(changes(&mut app).is_empty() && !nook.ui_file().exists());

    std::fs::write(nook.config_file(), "[pull_request\n").unwrap();
    press(&mut app, KeyCode::Enter);
    app.settle_switches(&switches);
    let mistake = "~/.nook/nook.toml has a mistake. Correct it with an editor first.";
    assert!(shown(&mut app).contains(mistake));
    // The window says it also if it opens with the mistake.
    press(&mut app, KeyCode::Esc);
    press_keys(&mut app, ",Gk");
    app.settle_switches(&switches);
    assert!(shown(&mut app).contains(mistake) && row(&mut app).contains('?'));
    press(&mut app, KeyCode::Enter);
    app.settle_switches(&switches);
    let file = std::fs::read_to_string(nook.config_file()).unwrap();
    assert_eq!(file, "[pull_request\n");
}

/// launchd takes a file, and nothing else is asked. What systemd does is in the tests of
/// [`AtLogin`].
#[cfg(target_os = "macos")]
#[test]
fn the_daemon_starts_at_login_once_the_person_turns_it_on() {
    use nook_client::ui_settings::Switch;

    let home = TempHome::new();
    let switches = switches_in(home.path());
    let file = switches.at_login.as_ref().unwrap().file();
    let mut app = with_file(Scheme::Plain, SMALL, "");
    press_keys(&mut app, ",Gkk");
    app.settle_switches(&switches);
    for is_on in [true, false] {
        press(&mut app, KeyCode::Enter);
        app.settle_switches(&switches);
        assert_eq!(file.exists(), is_on);
        let open = app.settings_window.open.as_ref().unwrap();
        assert_eq!(
            open.switches[&Switch::AtLogin].as_ref().unwrap().is_on,
            is_on
        );
    }
}

/// `docs/terminal-ui/settings.md#change-them-on-a-screen`
#[test]
fn the_window_has_its_place_in_both_sizes() {
    golden_screens(screens);
}

/// A character of Japanese takes two columns, and German has the longest words.
#[test]
fn a_language_keeps_the_columns_of_the_settings() {
    for language in [Language::Japanese, Language::German] {
        with_language(language, || {
            let named = |name: &str| format!("{name}-{}", language.tag());
            for (name, keys) in [("settings-differ", "\tj"), ("settings-keys", "\t\t\t")] {
                let make = |size| opened(Scheme::Dark, size, MIXED, keys);
                crate::golden::golden_of(&named(name), &[SMALL, (120, 34)], make);
            }
        });
    }
}

#[test]
fn every_name_value_and_button_can_be_read_whole_in_every_language() {
    let mut cut = Vec::new();
    for language in Language::ALL {
        with_language(language, || {
            for part in 0..4 {
                let keys = "\t".repeat(part);
                let mut app = opened(Scheme::Plain, SMALL, MIXED, &keys);
                let count = app.settings_window.open.as_ref().unwrap().items().len();
                for _ in 0..count {
                    let shown = shown(&mut app);
                    let open = app.settings_window.open.as_ref().unwrap();
                    let mut wanted = vec!["esc".to_owned()];
                    if let Some(super::Item::Switch(switch)) = open.chosen() {
                        let now = open.switches[&switch].as_ref().unwrap();
                        let said = [switch.name(), now.about];
                        let words = said.into_iter().flat_map(|said| said.split(' '));
                        wanted.extend(words.map(str::to_owned));
                    }
                    if let Some(super::Item::Row(row)) = open.chosen() {
                        wanted.extend([row.name.clone(), row.value.clone()]);
                        wanted.extend(row.other);
                        let about = row.about.unwrap_or_default();
                        wanted.extend(about.split(' ').map(str::to_owned));
                        if !row.is_fixed {
                            wanted.push(" o ".to_owned());
                        }
                    }
                    wanted.extend(Part::ALL.map(|part| part.name().to_owned()));
                    // A long text goes on in the next row, where Japanese has no space.
                    let bare = |it: &str| it.replace([' ', '\n', '│'], "");
                    let whole = bare(&shown);
                    wanted.retain(|it| !shown.contains(it.as_str()) && !whole.contains(&bare(it)));
                    cut.extend({ wanted.iter() }.map(|it| format!("{it}:\n{shown}")));
                    press_keys(&mut app, "j");
                }
            }
        });
    }
    assert!(cut.is_empty(), "{}", cut.join("\n"));
}

#[test]
fn what_is_on_or_off_turns_at_once_and_a_word_is_chosen() {
    let set = |setting, value| [Change::Set(setting, value)];
    for key in ["\n", " "] {
        let mut app = plain("", &format!("\tj{key}"));
        assert_eq!(changes(&mut app), set(Setting::Sound, Value::On(false)));
    }
    let german = set(Setting::Language, Value::Language(Some(Language::German)));
    let mut app = plain("", "\nG\n");
    assert_eq!(changes(&mut app), german);
    // The one that is chosen already is no change, and `esc` is none either.
    for keys in ["\n\n", "\nj\u{1b}", "\njq"] {
        let mut app = plain("", "");
        for key in keys.chars() {
            let code = if key == '\u{1b}' {
                KeyCode::Esc
            } else if key == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(key)
            };
            app.event(Event::Key(code.into()));
        }
        assert_eq!(changes(&mut app), [], "{keys:?}");
        assert!(app.settings_window.open.as_ref().unwrap().over.is_none());
    }
    // The colors are those of the terminal.
    assert_eq!(changes(&mut plain("", "j\no")), []);
}

/// Also if nobody can read the language that is chosen.
#[test]
fn a_wrong_language_can_be_changed_back_by_the_names() {
    for language in Language::ALL {
        with_language(language, || {
            let text = format!("[screen]\nlanguage = {:?}\n", language.tag());
            let mut app = plain(&text, "");
            assert!(shown(&mut app).contains(language.name()));
            press_keys(&mut app, "\n");
            let shown = shown(&mut app);
            for name in ["English", "日本語", "Español", "Français", "Deutsch"] {
                assert!(shown.contains(name), "{name}:\n{shown}");
            }
        });
    }
}

#[test]
fn a_row_is_for_only_one_or_for_both_again() {
    let sound = What::Setting(Setting::Sound);
    let mut app = plain("", "\tjo");
    assert_eq!(changes(&mut app), [Change::OnlyHere(sound)]);
    let mut app = plain(MIXED, "\tjo");
    assert_eq!(changes(&mut app), [Change::UseTheSame(sound)]);
    // The other one has the line of its own.
    let mut app = plain("[gui.notify]\nsound = false\n", "\tjo");
    assert_eq!(changes(&mut app), [Change::UseTheSame(sound)]);
}

#[test]
fn a_key_is_waited_for_and_every_other_one_is_only_that_key() {
    let approve = KeyAction::Approve.into();
    let wait = |keys: &str| {
        let mut app = plain("", "\t\t\t");
        go_to(&mut app, "Approve");
        press_keys(&mut app, keys);
        app
    };
    for (keys, expected) in [("\nq", "q"), ("\n,", ","), ("+w", "a, w")] {
        let mut app = wait(keys);
        let open = app.settings_window.open.as_ref().unwrap();
        if let Some(Over::Taken { .. }) = open.over {
            press_keys(&mut app, "\n");
        }
        let all = changes(&mut app);
        let [Change::Keys { name, keys, .. }] = &all[..] else {
            panic!("{keys}: {all:?}");
        };
        let keys: Vec<_> = keys.iter().map(ToString::to_string).collect();
        assert_eq!((*name, keys.join(", ").as_str()), (approve, expected));
    }
    let mut app = wait("\n");
    app.event(Event::Key(KeyCode::Esc.into()));
    assert_eq!(changes(&mut app), []);
    assert!(app.settings_window.open.as_ref().unwrap().over.is_none());
    // What cannot be says why, and the next key counts.
    let mut app = wait("\n1");
    assert!(shown(&mut app).contains("1 does something else on the board."));
    press_keys(&mut app, "w");
    assert_eq!(changes(&mut app).len(), 1);
}

#[test]
fn a_key_that_is_taken_is_taken_only_after_a_yes() {
    let mut app = plain("", "\t\t\t");
    go_to(&mut app, "Approve");
    press_keys(&mut app, "\nf");
    assert!(shown(&mut app).contains("It is the key for: let the agent fix it"));
    assert_eq!(changes(&mut app), []);
    let mut other = app.clone();
    other.event(Event::Key(KeyCode::Esc.into()));
    assert_eq!(changes(&mut other), []);
    press_keys(&mut app, "\n");
    let all = changes(&mut app);
    assert!(
        matches!(&all[..], [Change::Keys { from, .. }] if *from == [KeyAction::Fix.into()]),
        "{all:?}"
    );
}

/// Whom to talk to has two keys, of which the first one is that of every conversation.
#[test]
fn two_keys_are_pressed_one_after_the_other() {
    let after = |keys: &str| {
        let mut app = plain("", "\t\t\t");
        go_to(&mut app, "Talk to the lead of the project");
        press_keys(&mut app, keys);
        app
    };
    let mut app = after("\ni");
    assert_eq!(changes(&mut app), []);
    assert!(shown(&mut app).contains("Press the second key after i, or enter for i alone"));
    press_keys(&mut app, "l");
    let all = changes(&mut app);
    assert!(
        matches!(&all[..], [Change::Keys { keys, .. }] if keys[0].to_string() == "i l"),
        "{all:?}"
    );
    let app = after("\ni\n");
    let open = app.settings_window.open.as_ref().unwrap();
    assert!(matches!(open.over, Some(Over::Taken { .. })), "talk has it");
    // The first one is forgotten after two that cannot be.
    let mut app = after("\ni");
    app.event(Event::Key(control(';')));
    assert_eq!(changes(&mut app), []);
    press_keys(&mut app, "L");
    let all = changes(&mut app);
    assert!(
        matches!(&all[..], [Change::Keys { keys, .. }] if keys[0].to_string() == "L"),
        "{all:?}"
    );
}

#[test]
fn a_key_goes_back_to_its_default_only_if_it_has_another_one() {
    let mut app = plain(MIXED, "\t\t\t");
    go_to(&mut app, "Approve");
    press_keys(&mut app, "d");
    let back = Change::ToDefault(KeyAction::Approve.into());
    assert_eq!(changes(&mut app), [back]);
    go_to(&mut app, "Merge the pull request");
    press_keys(&mut app, "d");
    assert_eq!(changes(&mut app), []);

    press_keys(&mut app, "G\n");
    let first = shown(&mut app);
    assert!(
        first.contains("This changes in the app and in the terminal:"),
        "{first}"
    );
    assert!(first.contains("w → a"), "{first}");
    assert_eq!(changes(&mut app), []);
    press_keys(&mut app, "\n");
    assert_eq!(changes(&mut app), [Change::AllKeysToDefault]);
}

#[test]
fn taking_over_shows_old_and_new_first_and_does_nothing_if_nothing_differs() {
    let mut app = plain(MIXED, "G\n");
    let first = shown(&mut app);
    for line in ["On → Off", "u → x"] {
        assert!(first.contains(line), "{first}");
    }
    assert_eq!(changes(&mut app), []);
    press_keys(&mut app, "\n");
    assert_eq!(changes(&mut app), [Change::TakeOver]);

    let mut app = plain("[notify]\nsound = false\n", "G\n");
    assert!(shown(&mut app).contains("The app and the terminal have the same settings."));
    press_keys(&mut app, "\n");
    assert_eq!(changes(&mut app), []);
}

#[test]
fn the_keys_can_be_found_by_their_name() {
    let mut app = plain("", "\t\t\t/appr");
    let found = |app: &App| app.settings_window.open.as_ref().unwrap().items().len();
    assert_eq!(found(&app), 1);
    // A letter is text until `enter`, and then a key of the window again.
    press_keys(&mut app, "\n\n");
    let open = app.settings_window.open.as_ref().unwrap();
    assert!(matches!(open.over, Some(Over::Press { .. })));
    app.event(Event::Key(KeyCode::Esc.into()));
    app.event(Event::Key(KeyCode::Esc.into()));
    assert!(found(&app) > KeyAction::ALL.len(), "the search is over");
    app.event(Event::Key(KeyCode::Esc.into()));
    assert!(app.settings_window.open.is_none());

    let mut app = plain("", "\t\t\t/");
    app.event(Event::Paste("appr".to_owned()));
    assert_eq!(found(&app), 1);
    press_keys(&mut app, "x");
    assert!(shown(&mut app).contains("Nothing found."));
}

#[test]
fn without_the_file_what_was_in_use_goes_on_and_a_change_keeps_it() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let text = "[notify]\nsound = false\n[keys.board]\nusage = \"x\"\n";
    let mut app = plain(text, "\tj");
    app.settings_saved(Err("it is full".to_owned()));
    app.settings_changed(&Look::Missing);
    let screen = shown(&mut app);
    assert!(
        screen.contains("is gone. The settings in use stay") && !screen.contains("it is full"),
        "{screen}"
    );
    press_keys(&mut app, "\n");
    let on = Change::Set(Setting::Sound, Value::On(true));
    assert_eq!(changes(&mut app), std::slice::from_ref(&on));
    app.settings_saved(Settings::save(&nook, &app.settings, &on));
    assert!(app.settings.is_on(Setting::Sound));
    let usage = app.settings.keys().of(KeyAction::Usage)[0];
    assert_eq!(usage.to_string(), "x");
}

/// What a change makes of the file is on the screen after it, and no message tells of it.
#[test]
fn a_change_is_written_and_counts_at_once() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let mut app = plain("", "\tj\n");
    let write = |app: &mut App| {
        for change in changes(app) {
            app.settings_saved(Settings::save(&nook, &app.settings, &change));
        }
    };
    write(&mut app);
    assert!(!app.notifier.settings.sound);
    assert_eq!(app.bottom, Bottom::Keys);
    let first = shown(&mut app);
    assert!(
        first
            .lines()
            .any(|it| it.contains("Sound") && it.contains("Off"))
    );
    // The watch finds what was written, which is no news.
    app.settings_changed(&nook_client::ui_settings::look(&nook));
    assert_eq!(app.bottom, Bottom::Keys);

    // The keys of a screen behind it change too.
    press_keys(&mut app, "\t\t");
    go_to(&mut app, "A new task");
    press_keys(&mut app, "\nZ");
    write(&mut app);
    press_keys(&mut app, "qZ");
    assert!(app.form.is_some());

    app.form = None;
    app.settings_saved(Err("it is full".to_owned()));
    assert_eq!(app.bottom, Bottom::Wrong("it is full.".to_owned()));
}

#[test]
fn the_chosen_row_stays_if_the_file_changes_under_it() {
    let mut app = plain("", "\t\t\t");
    go_to(&mut app, "Add a project");
    app.settings_changed(&file("[keys.details]\napprove = \"w\"\n"));
    let open = app.settings_window.open.as_ref().unwrap();
    let Some(super::Item::Row(row)) = open.chosen() else {
        panic!("it is a row");
    };
    assert_eq!(row.name, "Add a project");
}

#[test]
fn what_would_change_is_shown_anew_if_the_file_changes_under_it() {
    let mut app = plain("[gui.notify]\nsound = false\n", "");
    press_keys(&mut app, "G\n");
    assert!(shown(&mut app).contains("Sound"));
    app.take_settings(&file("[gui.screen]\nmotion = false\n"));
    let screen = shown(&mut app);
    assert!(
        screen.contains("Moving marks") && !screen.contains("Sound"),
        "{screen}"
    );
}

#[test]
fn a_click_and_the_wheel_do_what_the_keys_do() {
    let mut app = plain("", "");
    let at = |app: &mut App, does: Does| {
        shown(app);
        let place = app.hits.place(&does).unwrap_or_else(|| panic!("{does:?}"));
        click(app, (place.x, place.y));
    };
    at(&mut app, Does::Part(Part::Notifications));
    at(&mut app, Does::Pick(1));
    assert_eq!(
        changes(&mut app),
        [Change::Set(Setting::Sound, Value::On(false))]
    );
    at(&mut app, Does::Part(Part::General));
    at(&mut app, Does::Pick(0));
    at(&mut app, Does::Pick(1));
    assert_eq!(
        changes(&mut app),
        [Change::Set(
            Setting::Language,
            Value::Language(Some(Language::English))
        )]
    );
    at(&mut app, Does::Key(KeyEvent::from(KeyCode::Esc)));
    assert!(app.settings_window.open.is_none());
}

#[test]
fn the_keys_move_as_in_every_list() {
    let part = |app: &App| app.settings_window.open.as_ref().unwrap().part;
    let at = |app: &App| {
        let open = app.settings_window.open.as_ref().unwrap();
        open.at(open.items().len())
    };
    let mut app = plain("", "h");
    assert_eq!(part(&app), Part::Keys);
    press_keys(&mut app, "l");
    assert_eq!(part(&app), Part::General);
    app.event(Event::Key(KeyCode::BackTab.into()));
    press_keys(&mut app, "jjk");
    assert_eq!(at(&app), 1);
    app.event(Event::Key(control('d')));
    assert_eq!(at(&app), 11);
    app.event(Event::Key(control('u')));
    press_keys(&mut app, "k");
    assert_eq!(at(&app), 0);
    shown(&mut app);
    mouse(&mut app, MouseEventKind::ScrollDown, (40, 12));
    assert!(at(&app) > 0);
    press_keys(&mut app, "G");
    let last = at(&app);
    press_keys(&mut app, "j");
    assert_eq!(at(&app), last);

    // These are no letters of the window.
    press_keys(&mut app, "g");
    for key in [
        control('o'),
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::ALT),
    ] {
        app.event(Event::Key(key));
        assert_eq!(changes(&mut app), [], "{key:?}");
    }
    press_keys(&mut app, "あ");
    assert!(matches!(app.bottom, Bottom::Wrong(_)));

    app.event(Event::Key(control('f')));
    press_keys(&mut app, "appr");
    app.event(Event::Key(KeyCode::Down.into()));
    app.event(Event::Paste("no".to_owned()));
    press_keys(&mut app, "\n");
    let open = app.settings_window.open.as_ref().unwrap();
    assert!(matches!(open.over, Some(Over::Press { .. })));
}

/// More than the window has room for.
#[test]
fn a_long_list_of_what_changes_can_be_scrolled() {
    let keys = [
        "approve", "reject", "fix", "resume", "retry", "prompt", "update", "recheck",
    ];
    let more = [
        "merge", "stop", "drop", "asked", "page", "find", "closed", "usage",
    ];
    let all = keys.iter().chain(&more);
    let lines: Vec<_> = all.map(|name| format!("{name} = []\n")).collect();
    let mut app = plain(&format!("[keys.board]\n{}", lines.concat()), "\t\t\tG\n");
    let first = shown(&mut app);
    let last = "Merge the pull request";
    assert!(
        first.contains("No key → /") && !first.contains(last),
        "{first}"
    );
    press_keys(&mut app, "G");
    let end = shown(&mut app);
    assert!(end.contains(last) && !end.contains("No key → /"), "{end}");
    press_keys(&mut app, "k");
    assert_ne!(shown(&mut app), end);
}

/// Whoever has no key for it finds it in the list of keys.
#[test]
fn the_menu_opens_it_from_the_board_and_from_the_projects() {
    for first in ["", "\u{10}"] {
        let mut app = with_file(Scheme::Plain, (120, 34), "[keys.board]\nsettings = []\n");
        press_keys(&mut app, first);
        press_keys(&mut app, ",");
        assert!(app.settings_window.open.is_none());
        let entries = { app.sections().into_iter() }.flat_map(|it| it.entries);
        let entry = { entries.into_iter() }.find(|entry| entry.name == "Settings");
        app.choose_entry(entry.unwrap().key.unwrap());
        assert!(app.settings_window.open.is_some(), "{first:?}");
    }
    assert_eq!(Keys::default().of(KeyAction::Settings)[0].to_string(), ",");
}
