use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;
use nook_words::{Language, with_language};

use super::super::keys::{Code, Key, KeyAction, KeyName, Window};
use super::super::{Change, InUse, Interface, Look, Setting, UI_FILE, Value, What, look};
use super::{Part, Pressed, Row, Settings};

use Interface::{App, Terminal};

fn settings(text: &str, of: Interface) -> Settings {
    Settings::new(&Look::Text(text.to_owned()), &InUse::new(of))
}

fn lines(rows: &[Row]) -> Vec<String> {
    let line = |row: &Row| {
        let other = row.other.iter().map(|it| format!(" ({it})"));
        let only = row.is_only_here.then(|| " only here".to_owned());
        let more: String = other.chain(only).collect();
        format!("{}: {}{more}", row.name, row.value)
    };
    rows.iter().map(line).collect()
}

fn key(text: &str) -> Key {
    let file = Look::Text(format!("[gui.keys.board]\nmenu = {text:?}\n"));
    InUse::begin(&file, App).0.keys().of(KeyAction::Menu)[0].first
}

fn on(window: Window, action: KeyAction) -> KeyName {
    KeyName { window, action }
}

/// `docs/terminal-ui/settings.md#change-them-on-a-screen`
#[test]
fn each_part_has_its_settings_and_says_what_the_other_one_has() {
    let text = "[notify]\nsound = false\n[tui.notify]\nsound = true\n[screen]\nlanguage = \"ja\"\n\
                [gui.screen]\nappearance = \"dark\"\n";
    let rows = |of, part| lines(&settings(text, of).rows(part));
    assert_eq!(
        rows(Terminal, Part::General),
        [
            "Language: 日本語",
            "Appearance: As the terminal",
            "Moving marks: On",
            "The row of keys: On",
        ]
    );
    assert_eq!(
        rows(App, Part::General),
        [
            "Language: 日本語",
            "Appearance: Dark only here",
            "Stay in the menu bar: On",
            "Moving marks: On",
        ]
    );
    assert_eq!(
        rows(Terminal, Part::Notifications),
        ["On the desktop: On", "Sound: On (App: Off) only here"]
    );
    assert_eq!(
        rows(App, Part::Notifications),
        ["On the desktop: On", "Sound: Off (Terminal: On)"]
    );
    assert_eq!(
        rows(App, Part::Copying),
        ["Copy what the mouse selects: On"]
    );
    let appearance = settings(text, Terminal).row(What::Setting(Setting::Appearance));
    assert!(appearance.is_fixed);
    assert_eq!(
        appearance.about.as_deref(),
        Some("The terminal has its own colors")
    );
    let copy = |of| settings(text, of).row(What::Setting(Setting::Copy)).about;
    assert_ne!(copy(App), copy(Terminal));
}

#[test]
fn a_row_is_for_one_or_for_both_as_long_as_both_have_it() {
    let text = "[tui.notify]\nsound = false\n[gui.screen]\nmotion = true\nappearance = \"dark\"\n";
    let app = settings(text, App);
    let next = |it| app.row(What::Setting(it)).for_one_or_both();
    let is_apart = |it| app.row(What::Setting(it)).is_apart();
    for apart in [Setting::Sound, Setting::Motion] {
        assert!(is_apart(apart));
        assert_eq!(next(apart), Some(Change::UseTheSame(What::Setting(apart))));
    }
    assert!(!is_apart(Setting::Desktop));
    let desktop = What::Setting(Setting::Desktop);
    assert_eq!(next(Setting::Desktop), Some(Change::OnlyHere(desktop)));
    // The terminal has none of these.
    assert_eq!(next(Setting::Appearance), None);
    assert_eq!(next(Setting::MenuBar), None);
    let hints = settings(text, Terminal).row(What::Setting(Setting::Hints));
    assert_eq!(hints.for_one_or_both(), None);
}

#[test]
fn only_the_terminal_has_the_actions_that_the_app_does_not_know() {
    let names = |of| -> Vec<_> {
        let rows = settings("", of).rows(Part::Keys).into_iter();
        rows.map(|row| row.what).collect()
    };
    let (app, terminal) = (names(App), names(Terminal));
    let is_only_there = |what: &&What| !app.contains(what);
    let only_there: Vec<_> = { terminal.iter().filter(is_only_there) }
        .map(|what| match what {
            What::Keys(name) => name.action.verb(),
            What::Setting(_) => panic!("{what:?}"),
        })
        .collect();
    assert!(app.iter().all(|what| terminal.contains(what)));
    let wanted = [
        KeyAction::Command,
        KeyAction::IssueFromNote,
        KeyAction::OtherOutput,
        KeyAction::NoteLine,
        KeyAction::SettleNote,
        KeyAction::AllDetails,
        KeyAction::OtherPart,
        KeyAction::EditProject,
        KeyAction::RemoveProject,
    ];
    assert_eq!(only_there.len(), wanted.len());
    assert!(wanted.iter().all(|it| only_there.contains(&it.verb())));
}

/// Whoever chose a wrong language reads only the names of the languages.
#[test]
fn a_language_is_always_in_its_own_words() {
    for language in Language::ALL {
        with_language(language, || {
            let all = Setting::Language.choices();
            let all: Vec<_> = all.into_iter().map(Value::shown).collect();
            let [system, names @ ..] = &all[..] else {
                panic!("there is a choice");
            };
            assert_eq!(
                names,
                ["English", "日本語", "Español", "Français", "Deutsch"]
            );
            assert_eq!(
                *system == "Follow the system",
                language == Language::English
            );
        });
    }
}

#[test]
fn what_is_on_can_be_turned_off_and_back() {
    let sound = |text: &str| settings(text, App).turned(Setting::Sound);
    let to = |is_on| Some(Change::Set(Setting::Sound, Value::On(is_on)));
    assert_eq!(sound(""), to(false));
    assert_eq!(sound("[notify]\nsound = false\n"), to(true));
    assert_eq!(settings("", App).turned(Setting::Language), None);
    assert_eq!(
        Setting::Sound.choices(),
        [Value::On(true), Value::On(false)]
    );
}

#[test]
fn the_keys_are_in_the_order_of_their_windows_and_can_be_found() {
    let text = "[keys.details]\napprove = \"y\"\n";
    let settings = settings(text, Terminal);
    let rows = settings.rows(Part::Keys);
    let windows: Vec<_> = rows
        .iter()
        .map(|row| match row.what {
            What::Keys(name) => name.window as usize,
            What::Setting(_) => panic!("it is no key"),
        })
        .collect();
    assert!(windows.is_sorted());
    assert_eq!(rows.len(), KeyAction::ALL.len() + 1);
    let found = |text: &str| lines(&settings.find(text));
    assert_eq!(found(" appro"), ["Approve: a", "Approve: y"]);
    // `y` is in many names, and the key of one.
    let in_names = lines(&settings.find("Y"));
    assert!(in_names.len() > 5, "{in_names:?}");
    let mut with_key = found("y");
    with_key.retain(|it| !in_names.contains(it));
    assert_eq!(with_key, ["Approve: y"]);
    assert_eq!(found("ctrl+f"), ["Find: /, ctrl+f"]);
    let is_default = |row: &Row| row.is_default;
    let changed: Vec<_> = rows.iter().filter(|row| !is_default(row)).collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].value, "y");
}

#[test]
fn a_pressed_key_is_free_or_taken_or_cannot_be() {
    let board = on(Window::Board, KeyAction::Approve);
    let text = "[keys.details]\nfix = \"e\"\n";
    let here = settings(text, Terminal);
    let press = |name, text: &str, also| here.press(name, key(text).into(), also);

    let Pressed::Free(change) = press(board, "H", false) else {
        panic!("nothing has it");
    };
    let shows = |change: &Change| {
        let all = here.preview(change).unwrap();
        let all = all.iter();
        all.map(|it| format!("{}: {} → {}", it.name, it.old, it.new))
            .collect::<Vec<_>>()
    };
    assert_eq!(shows(&change), ["Approve: a → H"]);
    let Pressed::Free(change) = press(board, "H", true) else {
        panic!("nothing has it");
    };
    assert_eq!(shows(&change), ["Approve: a → a, H"]);

    let taken = |name, text: &str| match press(name, text, false) {
        Pressed::Taken { says, change } => (says, shows(&change)),
        other => panic!("{other:?}"),
    };
    let (says, changes) = taken(board, "down");
    assert_eq!(says, "It is the key for: one down");
    assert_eq!(changes, ["One down: j, down → j", "Approve: a → down"]);
    let (says, changes) = taken(board, "f");
    assert_eq!(says, "It is the key for: let the agent fix it");
    assert_eq!(
        changes,
        ["Approve: a → f", "Let the agent fix it: f → No key"]
    );

    let not = |key: Key| match here.press(board, key.into(), false) {
        Pressed::Not(why) => why,
        other => panic!("{other:?}"),
    };
    let number = Key {
        code: Code::Char('1'),
        ..key("a")
    };
    assert_eq!(not(number), "1 does something else on the board");
    assert_eq!(not(key("cmd+k")), "`cmd+k`: a terminal never sends cmd");
}

#[test]
fn a_default_key_that_something_else_has_now_is_taken_from_it() {
    let usage = on(Window::Board, KeyAction::Usage);
    let back = |text: &str| {
        let here = settings(text, Terminal);
        let (is_taken, change) = match here.to_default(usage) {
            Pressed::Free(change) => (false, change),
            Pressed::Taken { change, .. } => (true, change),
            Pressed::Not(why) => panic!("{why}"),
        };
        let all = here.preview(&change).unwrap().into_iter();
        let all = all.map(|it| format!("{}: {} → {}", it.name, it.old, it.new));
        (is_taken, all.collect::<Vec<_>>())
    };
    let usage = "The usage of your plan: K → u";
    let (is_taken, changes) = back("[keys.board]\nusage = \"K\"\n");
    assert_eq!((is_taken, changes), (false, vec![usage.to_owned()]));
    let (is_taken, changes) = back("[keys.board]\nusage = \"K\"\nclosed = \"u\"\n");
    assert!(is_taken);
    assert_eq!(changes, ["The closed tasks: u → No key", usage]);
}

#[test]
fn what_copying_means_is_said_for_each_of_them() {
    let about = |of| settings("", of).row(What::Setting(Setting::Copy)).about;
    let in_app = "The terminal of an agent copies what you select in it with the mouse";
    assert_eq!(about(App).as_deref(), Some(in_app));
    let in_terminal = "Without it, nook never writes the clipboard, also not for an agent";
    assert_eq!(about(Terminal).as_deref(), Some(in_terminal));
}

/// In the details, `f` does not ask for a fix anymore there, so it is free for something else.
#[test]
fn a_key_is_taken_only_by_what_has_it_in_the_same_window() {
    let here = settings("[keys.details]\nfix = \"e\"\n", Terminal);
    let details = on(Window::Details, KeyAction::Approve);
    let press = |text: &str| here.press(details, key(text).into(), false);
    assert!(matches!(press("f"), Pressed::Free(_)), "{:?}", press("f"));
    let Pressed::Taken { says, .. } = press("e") else {
        panic!("{:?}", press("e"));
    };
    assert_eq!(
        says,
        "It is the key for: let the agent fix it in the details of a task"
    );

    // Without that line, the one of all windows counts there.
    let pressed = settings("", Terminal).press(details, key("f").into(), false);
    assert!(matches!(pressed, Pressed::Taken { .. }), "{pressed:?}");
}

#[test]
fn a_second_key_follows_only_what_is_on_the_board_alone() {
    let here = settings("", Terminal);
    let talk = here.here.keys().of(KeyAction::Talk)[0].first;
    let needs = |action| here.needs_second(on(Window::Board, action), talk);
    assert!(needs(KeyAction::WaitingIssues));
    // It works in the details too, where `talk` is one key.
    assert!(!needs(KeyAction::Approve));
}

#[test]
fn a_setting_says_whether_it_has_its_default() {
    let here = settings("[notify]\nsound = false\n", Terminal);
    let is_default = |setting| here.row(What::Setting(setting)).is_default;
    assert!(is_default(Setting::Motion));
    assert!(!is_default(Setting::Sound));
}

#[test]
fn a_change_is_written_and_says_what_the_file_has_then() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let change = Change::Set(Setting::Sound, Value::On(false));
    let save = || Settings::save(&nook, &InUse::new(App), &change);
    let now = save().unwrap();
    assert_eq!(now, look(&nook));
    let now = Settings::new(&now, &InUse::new(App));
    assert!(!now.in_use().is_on(Setting::Sound));
    std::fs::write(nook.ui_file(), "[notify\n").unwrap();
    let refused = save().unwrap_err();
    assert!(refused.starts_with(UI_FILE), "{refused}");
    let wrong = Settings::new(&look(&nook), now.in_use());
    assert_eq!(
        wrong.wrong(),
        [format!("{refused}. The settings in use stay")]
    );
    assert!(!wrong.in_use().is_on(Setting::Sound));
}

/// What the rows say is what is in use, so turning one of them changes that.
#[test]
fn without_a_file_that_can_be_used_the_rows_have_what_was_in_use_before() {
    let before = settings(
        "[notify]\nsound = false\n[keys.board]\nusage = \"K\"\n",
        App,
    );
    let sound = What::Setting(Setting::Sound);
    for look in [
        Look::Missing,
        Look::Text("\n".to_owned()),
        Look::Text("[notify\n".to_owned()),
    ] {
        let now = Settings::new(&look, before.in_use());
        assert_eq!(now.row(sound).value, "Off");
        assert_eq!(now.row(sound).other, None);
        let usage = What::Keys(KeyAction::Usage.into());
        assert_eq!(now.row(usage).value, "K");
        let turns = Change::Set(Setting::Sound, Value::On(true));
        assert_eq!(now.turned(Setting::Sound), Some(turns));
        assert!(
            now.wrong()[0].ends_with("The settings in use stay"),
            "{now:?}"
        );
    }
    assert_eq!(
        Settings::new(&Look::Missing, &InUse::new(App)).wrong(),
        [""; 0]
    );
}

#[test]
fn the_app_says_what_it_does_itself_with_a_key() {
    let says = |text: &str, of, name: KeyName, pressed: &str| match settings(text, of).press(
        name,
        key(pressed).into(),
        false,
    ) {
        Pressed::Taken { says, change } => {
            let wanted = matches!(change, Change::Keys { from, .. } if from.is_empty());
            assert!(wanted);
            Some(says)
        }
        Pressed::Free(_) => None,
        Pressed::Not(why) => panic!("{why}"),
    };
    let (approve, usage) = (KeyAction::Approve.into(), KeyAction::Usage.into());
    assert_eq!(
        says("", App, approve, "W").as_deref(),
        Some("It is the key for: lines, or side by side")
    );
    assert_eq!(
        says("", App, usage, "pageup").as_deref(),
        Some("It is the key for: one page up")
    );
    // It is the key for something only in the details.
    assert_eq!(says("", App, usage, "W"), None);
    assert_eq!(says("", Terminal, approve, "W"), None);
    let gone = "[keys.details]\nfix = \"W\"\n";
    assert_eq!(says(gone, App, usage, "W"), None);
}

#[test]
fn what_all_keys_change_says_whether_the_other_one_has_it_too() {
    let change = Change::AllKeysToDefault;
    let says = |text: &str| {
        let here = settings(text, App);
        here.says_before(&change, &here.preview(&change).unwrap())
    };
    assert_eq!(says(""), "Every key is at its default.");
    let only = "[gui.keys.board]\nusage = \"K\"\n";
    assert_eq!(says(only), "This changes here:");
    let of_both = "This changes in the app and in the terminal:";
    assert_eq!(says("[keys.board]\nusage = \"K\"\n"), of_both);
    // The app has no such action.
    assert_eq!(says("[keys.board]\ncommand = \"z\"\n"), of_both);
}
