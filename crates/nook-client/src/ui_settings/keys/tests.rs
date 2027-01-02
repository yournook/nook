use super::super::{InUse, Interface, Look, Source, check};
use super::{
    Code, FIXED, Key, KeyAction, KeyName, Keys, ROWS, Reader, Screen, Window, keys_of_the_app,
    parse,
};

fn problems(file: &str) -> Vec<String> {
    let all = check(file);
    let all = all.iter().map(ToString::to_string);
    all.map(|it| it.replace("~/.nook/ui.toml, line ", ""))
        .collect()
}

fn keys(file: &str) -> Keys {
    let look = Look::Text(file.to_owned());
    InUse::begin(&look, Interface::Terminal).0.keys().clone()
}

fn changed(file: &str) -> Vec<String> {
    let all = Keys::default().changed(&keys(file));
    all.iter()
        .map(|(name, keys)| format!("{name} = {keys}"))
        .map(|line| line.replace("keys.board.", "").replace("keys.", ""))
        .collect()
}

fn of(keys: &Keys, window: Window, action: KeyAction) -> Vec<String> {
    let keys = keys.on(window);
    keys.of(action).iter().map(ToString::to_string).collect()
}

fn key(text: &str) -> Key {
    parse(text, Reader::Terminal).unwrap()
}

/// `docs/terminal-ui/keys.md#what-cannot-be-used`
#[test]
fn no_default_is_wrong_or_does_two_things_on_one_screen() {
    let mut lines = vec!["[keys.board]".to_owned()];
    for (KeyName { action, .. }, written, source) in Keys::default().all() {
        assert_eq!(source, Source::Default);
        let row = &ROWS[action as usize];
        assert_eq!(
            Keys::default().of(action).len(),
            row.keys.len(),
            "{}: a default is no key",
            action.verb()
        );
        assert_eq!(KeyAction::named(row.verb), Some(action));
        lines.push(format!("{} = {written}", action.verb()));
    }
    assert_eq!(lines.len(), 1 + KeyAction::ALL.len());
    let file = lines.join("\n");
    // As lines, all of them are checked against each other and the keys of each screen.
    assert_eq!(problems(&file), [""; 0]);
    assert_eq!(changed(&file), [""; 0]);
}

#[test]
fn the_keys_of_a_screen_are_written_as_a_key_is_shown() {
    for (screen, own) in FIXED {
        for name in own.split(' ') {
            assert_eq!(key(name).to_string(), name, "{screen}");
        }
    }
}

#[test]
fn a_key_is_read_and_shown_in_one_way() {
    let plain = |code| Key {
        code,
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
    };
    for (text, expected, shown) in [
        ("a", plain(Code::Char('a')), "a"),
        ("shift+a", plain(Code::Char('A')), "A"),
        ("space", plain(Code::Char(' ')), "space"),
        ("+", plain(Code::Char('+')), "+"),
        ("f", plain(Code::Char('f')), "f"),
        ("f1", plain(Code::F(1)), "f1"),
        ("f12", plain(Code::F(12)), "f12"),
        ("pageup", plain(Code::Named("pageup")), "pageup"),
        (
            "ctrl+space",
            Key {
                ctrl: true,
                ..plain(Code::Char(' '))
            },
            "ctrl+space",
        ),
        (
            "alt+x",
            Key {
                alt: true,
                ..plain(Code::Char('x'))
            },
            "alt+x",
        ),
        (
            "shift+tab",
            Key {
                shift: true,
                ..plain(Code::Named("tab"))
            },
            "shift+tab",
        ),
    ] {
        assert_eq!(parse(text, Reader::Terminal), Ok(expected), "{text}");
        assert_eq!(expected.to_string(), shown);
    }
    let of_gui = parse("cmd+ctrl++", Reader::App).unwrap();
    assert_eq!(of_gui.to_string(), "ctrl+cmd++");
}

/// `docs/terminal-ui/keys.md#what-cannot-be-used`
#[test]
fn each_way_in_which_a_key_can_be_wrong_is_said_with_its_line_and_the_default_stays() {
    let no_key = "is no key, expected one such as a, ctrl+a, enter, or f5";
    let not_apart = "not every terminal sends it as a key of its own";
    let kept = "macOS keeps it for itself, so the action needs another key too";
    for (value, expected) in [
        ("\"\"", format!("`` {no_key}")),
        ("\" \"", format!("` ` {no_key}")),
        ("\"é\"", format!("`é` {no_key}")),
        ("\"entre\"", format!("`entre` {no_key}")),
        ("\"f0\"", format!("`f0` {no_key}")),
        ("\"f13\"", format!("`f13` {no_key}")),
        ("\"super+a\"", format!("`super+a` {no_key}")),
        ("\"ctrl+\"", format!("`ctrl+` {no_key}")),
        (
            "\"x y z\"",
            "`x y z`: an action has one key, or two one after the other".to_owned(),
        ),
        ("\"x entre\"", format!("`entre` {no_key}")),
        ("\"entre x\"", format!("`entre` {no_key}")),
        (
            "\"x esc\"",
            "`esc`: esc always goes back, and cannot be changed".to_owned(),
        ),
        ("\"x ctrl+up\"", format!("\"x ctrl+up\": {kept}")),
        ("\"ctrl+up x\"", format!("\"ctrl+up x\": {kept}")),
        ("\"7 x\"", "7 does something else on the board".to_owned()),
        (
            "[\"x\", \"x y\"]",
            "x y begins with x, which does it already".to_owned(),
        ),
        (
            "\"cmd+a\"",
            "`cmd+a`: a terminal never sends cmd".to_owned(),
        ),
        (
            "\"shift+1\"",
            "`shift+1`: write the character that shift makes".to_owned(),
        ),
        (
            "\"ctrl+i\"",
            "`ctrl+i`: a terminal sends the same for it and tab".to_owned(),
        ),
        (
            "\"ctrl+m\"",
            "`ctrl+m`: a terminal sends the same for it and enter".to_owned(),
        ),
        (
            "\"ctrl+[\"",
            "`ctrl+[`: a terminal sends the same for it and esc".to_owned(),
        ),
        ("\"ctrl+1\"", format!("`ctrl+1`: {not_apart}")),
        ("\"ctrl+shift+x\"", format!("`ctrl+shift+x`: {not_apart}")),
        ("\"ctrl+enter\"", format!("`ctrl+enter`: {not_apart}")),
        ("\"shift+up\"", format!("`shift+up`: {not_apart}")),
        ("\"alt+O\"", format!("`alt+O`: {not_apart}")),
        ("\"ctrl+alt+x\"", format!("`ctrl+alt+x`: {not_apart}")),
        (
            "\"esc\"",
            "`esc`: esc always goes back, and cannot be changed".to_owned(),
        ),
        (
            "[\"w\", \"ctrl+c\"]",
            "`ctrl+c`: ctrl+c twice always leaves nook, and cannot be changed".to_owned(),
        ),
        ("\"ctrl+up\"", format!("\"ctrl+up\": {kept}")),
        ("\"ctrl+left\"", format!("\"ctrl+left\": {kept}")),
        ("\"ctrl+right\"", format!("\"ctrl+right\": {kept}")),
        (
            "[\"ctrl+up\", \"ctrl+down\"]",
            format!("[\"ctrl+up\", \"ctrl+down\"]: {kept}"),
        ),
        (
            "1",
            "expected a key or a list of keys, found integer".to_owned(),
        ),
        (
            "[\"w\", 1]",
            "expected a key or a list of keys, found integer".to_owned(),
        ),
        ("\"7\"", "7 does something else on the board".to_owned()),
    ] {
        let file = format!("[keys.board]\nmerge = \"w\"\napprove = {value}\n");
        let file = file.replace("merge = \"w\"", "merge = \"Z\"");
        assert_eq!(
            problems(&file),
            [format!("3: keys.board.approve: {expected}")],
            "{value}"
        );
        assert_eq!(changed(&file), ["merge = \"Z\""], "{value}");
    }
}

#[test]
fn a_name_or_a_table_that_is_unknown_is_said_and_the_rest_applies() {
    let file = "\
        [keys]\n\
        approve = \"x\"\n\
        [keys.board]\n\
        aprove = \"x\"\n\
        reject = \"R\"\n\
        [keys.detail]\n\
        back = \"x\"\n\
        [tui.notify]\n\
        sound = false\n\
        [gui]\n\
        keys = 1\n\
        [tui.keys]\n\
        lead = \"x\"\n\
        [keys.details]\n\
        aprove = \"x\"\n\
        fold = \"x\"\n";
    let known =
        "unknown name, expected one of: board, details, closed, talk, lead, terminal, projects";
    let all = "unknown name. `nook ui` lists all of them";
    assert_eq!(
        problems(file),
        [
            format!("2: keys.approve: {known}"),
            format!("4: keys.board.aprove: {all}"),
            format!("6: keys.detail: {known}"),
            "11: gui.keys: expected a table, found integer".to_owned(),
            "13: tui.keys.lead: expected a table, found string".to_owned(),
            format!("15: keys.details.aprove: {all}"),
            "16: keys.details.fold: it does nothing in the details of a task".to_owned(),
        ]
    );
    assert_eq!(changed(file), ["reject = \"R\""]);
    assert_eq!(
        problems("tui = 1\n"),
        ["1: tui: expected a table, found integer"]
    );
}

/// `docs/terminal-ui/keys.md#one-key-for-two-actions`
#[test]
fn of_two_lines_with_one_key_the_second_is_left_out() {
    let file = "[keys.board]\nreject = \"x\"\napprove = [\"w\", \"x\"]\n";
    assert_eq!(
        problems(file),
        ["3: keys.board.approve: x is the key of keys.board.reject in line 2"]
    );
    assert_eq!(changed(file), ["reject = \"x\""]);
}

#[test]
fn two_actions_can_change_places() {
    let file = "[keys.board]\napprove = \"r\"\nreject = \"a\"\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(changed(file), ["approve = \"r\"", "reject = \"a\""]);
}

/// `docs/terminal-ui/keys.md#one-key-for-two-actions`
#[test]
fn the_file_wins_over_a_default_and_says_what_has_no_key_then() {
    let file = "[keys.board]\napprove = \"r\"\n";
    assert_eq!(
        problems(file),
        ["2: keys.board.approve: it has r now, so keys.board.reject has no key"]
    );
    assert_eq!(changed(file), ["approve = \"r\"", "reject = []"]);

    let file = "[keys.board]\nclosed = \"tab\"\n";
    assert_eq!(changed(file), ["next_needing = []", "closed = \"tab\""]);
    let file = "[keys.board]\nopen = \"down\"\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(changed(file), ["open = \"down\"", "down = \"j\""]);

    let file = "[keys.board]\napprove = \"r\"\nreject = []\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(changed(file), ["approve = \"r\"", "reject = []"]);
}

/// Who used `ctrl+f` before `find` had it keeps it.
#[test]
fn a_line_takes_one_key_of_find_and_it_keeps_the_other() {
    for (lines, its_keys) in [
        ("usage = \"ctrl+f\"", "/"),
        ("half_down = \"ctrl+f\"", "/"),
        ("usage = \"ctrl+f u\"", "/"),
        ("usage = \"/\"", "ctrl+f"),
    ] {
        let file = format!("[keys.board]\n{lines}\n");
        assert_eq!(problems(&file), [""; 0], "{lines}");
        let used = of(&keys(&file), Window::Board, KeyAction::Find);
        assert_eq!(used, [its_keys], "{lines}");
    }
    let file = "[keys.board]\nusage = \"/\"\nhalf_down = \"ctrl+f\"\n";
    let lost = "keys.board.usage: it has / now, so keys.board.find has no key";
    assert_eq!(problems(file), [format!("2: {lost}")]);
}

/// `docs/terminal-ui/keys.md#two-keys-one-after-the-other`
#[test]
fn a_key_is_not_an_action_and_the_beginning_of_two_in_one_window() {
    let refused = |lines: &str, why: &str| {
        let file = format!("[keys.board]\n{lines}\n");
        assert_eq!(problems(&file), [format!("3: keys.board.{why}")], "{lines}");
        assert_eq!(changed(&file).len(), 1, "{lines}: {:?}", changed(&file));
    };
    let of = |action| format!("of keys.board.{action} in line 2");
    refused(
        "reject = \"x\"\napprove = \"x y\"",
        &format!("approve: x y begins with x, the key {}", of("reject")),
    );
    refused(
        "reject = \"x y\"\napprove = \"x\"",
        &format!("approve: x is where x y begins, the keys {}", of("reject")),
    );
    refused(
        "reject = \"x y\"\napprove = \"x y\"",
        &format!("approve: x y is the key {}", of("reject")),
    );
    // They take turns only with the same keys: during a search, `x` would never wait.
    refused(
        "new = \"x\"\nnext_match = \"x y\"",
        &format!("next_match: x y begins with x, the key {}", of("new")),
    );

    let file = "[keys.board]\napprove = \"x a\"\nreject = [\"x r\", \"a x\"]\n";
    assert_eq!(problems(file), [""; 0]);
    let used = keys(file);
    let after = |text| used.after(Screen::Board, key(text), false);
    assert_eq!(
        after("x"),
        [
            (key("a"), KeyAction::Approve),
            (key("r"), KeyAction::Reject)
        ]
    );
    let alone = |text| used.action(Screen::Board, key(text), false);
    assert_eq!((alone("x"), alone("a")), (None, None));
    assert_eq!((after("r"), after("j")), (vec![], vec![]));
    assert_eq!(used.after(Screen::Projects, key("x"), false), []);

    let file = "[keys.details]\nother_output = \"x y\"\n[keys.projects]\nfold = \"x\"\n";
    assert_eq!(problems(file), [""; 0]);
}

/// `docs/terminal-ui/keys.md#two-keys-one-after-the-other`
#[test]
fn a_beginning_takes_the_default_of_another_action_and_that_is_said() {
    let file = "[keys.board]\nretry = \"f x\"\n";
    let lost = "it has f x now, so keys.board.fix has no key";
    assert_eq!(
        problems(file),
        [format!("2: keys.board.retry: {lost}")],
        "{file}"
    );
    assert_eq!(changed(file), ["fix = []", "retry = \"f x\""]);
    let file = "[keys.board]\nopen = \"g g\"\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(changed(file), ["open = \"g g\"", "first = \"home\""]);
    let file = "[keys.board]\nnext_match = \"x n\"\n";
    let after = |searches| keys(file).after(Screen::Board, key("x"), searches);
    assert_eq!(after(true), [(key("n"), KeyAction::NextMatch)]);
    assert_eq!(after(false), []);
}

/// `docs/terminal-ui/keys.md#who-to-talk-to-and-where-to-open-a-terminal`
#[test]
fn where_to_open_a_terminal_follows_the_key_of_terminal_as_well() {
    let of_each = |file: &str| {
        let used = keys(file);
        [KeyAction::TerminalOfTask, KeyAction::TerminalOfProject]
            .map(|action| of(&used, Window::Board, action).join(", "))
    };
    for (lines, expected) in [
        ("", ["! t", "! p"]),
        ("terminal = \"x\"", ["x t", "x p"]),
        ("terminal = []", ["", ""]),
        ("terminal_of_project = \"i x\"", ["! t", "i x"]),
        // Each of the two keeps its own.
        ("talk = \"!\"\nterminal = \"i\"", ["i t", "i p"]),
    ] {
        let file = format!("[keys.board]\n{lines}\n");
        assert_eq!(problems(&file), [""; 0], "{lines}");
        assert_eq!(of_each(&file), expected, "{lines}");
    }
    let file = "[keys.board]\nterminal = \"x y\"\n";
    let why = "it needs a single key here, because on the board another one follows it";
    let why = format!("2: keys.board.terminal: `x y`: {why}");
    assert_eq!(problems(file), [why]);
}

/// `docs/terminal-ui/keys.md#who-to-talk-to-and-where-to-open-a-terminal`
#[test]
fn who_to_talk_to_follows_the_key_of_talk_unless_it_has_a_line() {
    let of_each = |file: &str| {
        let used = keys(file);
        [
            KeyAction::TalkToTask,
            KeyAction::TalkToProject,
            KeyAction::TalkToGroup,
        ]
        .map(|action| of(&used, Window::Board, action).join(", "))
    };
    assert_eq!(of_each(""), ["i t", "i p", "i g"]);
    for (lines, expected) in [
        ("talk = \"w\"", ["w t", "w p", "w g"]),
        (
            "talk = [\"i\", \"w\"]",
            ["i t, w t", "i p, w p", "i g, w g"],
        ),
        ("talk = []", ["", "", ""]),
        (
            "talk_to_task = \"i r\"\ntalk_to_project = \"L\"",
            ["i r", "L", "i g"],
        ),
        // On the board, `talk` only waits, so that others can follow it too.
        ("waiting_issues = \"i w\"", ["i t", "i p", "i g"]),
    ] {
        let file = format!("[keys.board]\n{lines}\n");
        assert_eq!(problems(&file), [""; 0], "{lines}");
        assert_eq!(of_each(&file), expected, "{lines}");
    }
    let file = "[keys.details]\ntalk = \"w x\"\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(of_each(file), ["i t", "i p", "i g"]);

    let file = "[keys.board]\ntalk = \"w x\"\n";
    let why = "it needs a single key here, because on the board another one follows it";
    assert_eq!(
        problems(file),
        [format!("2: keys.board.talk: `w x`: {why}")]
    );
    let file = "[keys.board]\ntalk_to_project = \"i t\"\n";
    let lost = "it has i t now, so keys.board.talk_to_task has no key";
    assert_eq!(
        problems(file),
        [format!("2: keys.board.talk_to_project: {lost}")]
    );
    // In other windows, `talk` does something by itself, so it cannot keep `i`. Those after it can.
    let file = "[keys.board]\napprove = \"i a\"\n";
    let lost = "it has i a now, so keys.board.talk has no key";
    assert_eq!(problems(file), [format!("2: keys.board.approve: {lost}")]);
    assert_eq!(of_each(file), ["i t", "i p", "i g"]);
    let file = "[keys.board]\napprove = \"i\"\n";
    let lost = ["talk", "talk_to_group", "talk_to_project", "talk_to_task"].map(|name| {
        format!("2: keys.board.approve: it has i now, so keys.board.{name} has no key")
    });
    assert_eq!(problems(file), lost);
    assert_eq!(of_each(file), ["", "", ""]);
    let file = "[keys.board]\ntalk = \"w\"\ntalk_to_task = \"w\"\n";
    let why = "w is the key of keys.board.talk in line 2";
    assert_eq!(
        problems(file),
        [format!("3: keys.board.talk_to_task: {why}")]
    );
}

#[test]
fn a_new_task_and_the_next_match_can_share_a_key_and_take_turns() {
    let does = |keys: &Keys, text, searches| keys.action(Screen::Board, key(text), searches);
    let shared = keys("");
    assert_eq!(does(&shared, "n", false), Some(KeyAction::New));
    assert_eq!(does(&shared, "n", true), Some(KeyAction::NextMatch));
    for file in [
        "new = \"w\"\nnext_match = \"w\"",
        "next_match = \"w\"\nnew = \"w\"",
    ] {
        let file = format!("[keys.board]\n{file}\n");
        assert_eq!(problems(&file), [""; 0]);
        assert_eq!(does(&keys(&file), "w", false), Some(KeyAction::New));
        assert_eq!(does(&keys(&file), "w", true), Some(KeyAction::NextMatch));
        assert_eq!(does(&keys(&file), "n", false), None);
    }
    let apart = keys("[keys.board]\nnew = \"w\"\n");
    assert_eq!(does(&apart, "n", false), None);
    assert_eq!(does(&apart, "n", true), Some(KeyAction::NextMatch));
}

#[test]
fn what_is_never_on_one_screen_can_have_one_key() {
    // The list of projects has `n`, and `new` does not work there.
    assert!(!KeyAction::New.works(Screen::Projects));
    // Nothing can be decided while an agent works, so `decided` keeps its key.
    let file = "[keys.board]\nreject = \"a\"\napprove = \"r\"\n";
    assert_eq!(problems(file), [""; 0]);
    let talks = keys(file);
    let does = |screen| talks.action(screen, key("a"), false);
    assert_eq!(does(Screen::Talk), Some(KeyAction::Decided));
    assert_eq!(does(Screen::Ended), Some(KeyAction::Reject));
    for action in ["stop", "close_pull_request"] {
        let file = format!("[keys.board]\n{action} = \"a\"\napprove = \"w\"\n");
        let why = "it has a now, so keys.talk.decided has no key";
        assert_eq!(problems(&file), [format!("2: keys.board.{action}: {why}")]);
    }
    let file = "[keys.board]\napprove = \"z\"\n";
    assert_eq!(problems(file), [""; 0]);
    let fold = of(&keys(file), Window::Projects, KeyAction::Fold);
    assert_eq!(fold, ["z"]);
    let file = "[keys.board]\napprove = \"x\"\nfold = \"x\"\n";
    assert_eq!(problems(file), [""; 0]);
    let file = "[keys.details]\nother_output = \"x\"\n[keys.projects]\nfold = \"x\"\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(
        changed(file),
        ["details.other_output = \"x\"", "projects.fold = \"x\""]
    );
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn a_key_of_a_window_wins_there_and_nowhere_else() {
    let file = "\
        [keys.board]\n\
        approve = \"w\"\n\
        fold = \"y\"\n\
        [keys.details]\n\
        approve = \"e\"\n\
        other_output = \"a\"\n\
        [keys.closed]\n\
        approve = []\n";
    assert_eq!(problems(file), [""; 0]);
    let used = keys(file);
    let approve = |window| of(&used, window, KeyAction::Approve);
    assert_eq!(approve(Window::Board), ["w"]);
    assert_eq!(approve(Window::Details), ["e"]);
    assert_eq!(approve(Window::Closed), [""; 0]);
    assert_eq!(approve(Window::Talk), ["w"]);
    assert_eq!(approve(Window::Lead), ["w"]);
    for window in Window::ALL {
        assert_eq!(of(&used, window, KeyAction::Fold), ["y"], "{window}");
        let other = of(&used, window, KeyAction::OtherOutput);
        assert_eq!(other, ["a"], "{window}");
    }
    let on = |screen, text| used.action(screen, key(text), false);
    assert_eq!(on(Screen::Details, "e"), Some(KeyAction::Approve));
    assert_eq!(on(Screen::Details, "a"), Some(KeyAction::OtherOutput));
    assert_eq!(on(Screen::Details, "w"), None);
    assert_eq!(on(Screen::Board, "w"), Some(KeyAction::Approve));
    assert_eq!(on(Screen::Closed, "w"), None);

    let rows: Vec<_> = { used.all() }
        .filter(|(.., source)| *source != Source::Default)
        .map(|(name, keys, source)| format!("{name} = {keys} {source}"))
        .collect();
    let line = |text: &str, line| format!("{text} ~/.nook/ui.toml, line {line}");
    assert_eq!(
        rows,
        [
            line("keys.board.approve = \"w\"", 2),
            line("keys.details.approve = \"e\"", 5),
            line("keys.closed.approve = []", 8),
            line("keys.details.other_output = \"a\"", 6),
            line("keys.projects.fold = \"y\"", 3),
        ]
    );
}

/// `docs/terminal-ui/keys.md#one-key-for-two-actions`
#[test]
fn a_key_for_all_windows_does_not_count_where_a_window_has_it_for_something_else() {
    let file = "\
        [keys.board]\n\
        down = \"x\"\n\
        [keys.details]\n\
        other_output = \"x\"\n";
    let has = "x is the key of keys.details.other_output in line 4";
    let there = "so it does not count in the details of a task";
    assert_eq!(
        problems(file),
        [format!("2: keys.board.down: {has}, {there}")]
    );
    let used = keys(file);
    let down = |window| of(&used, window, KeyAction::Down);
    assert_eq!(down(Window::Board), ["x"]);
    assert_eq!(down(Window::Lead), ["x"]);
    assert_eq!(down(Window::Details), ["j", "down"]);

    let file = "[keys.details]\nother_output = \"x\"\napprove = \"x\"\n";
    let has = "x is the key of keys.details.other_output in line 2";
    assert_eq!(problems(file), [format!("3: keys.details.approve: {has}")]);
    assert_eq!(changed(file), ["details.other_output = \"x\""]);
}

/// `docs/terminal-ui/keys.md#one-key-for-two-actions`
#[test]
fn what_has_no_key_in_only_some_windows_is_said_with_them() {
    let file = "[keys.details]\nother_output = \"a\"\n";
    let lost = "it has a now, so keys.board.approve has no key";
    assert_eq!(
        problems(file),
        [format!(
            "2: keys.details.other_output: {lost} in the details of a task"
        )]
    );
    assert_eq!(
        changed(file),
        ["details.approve = []", "details.other_output = \"a\""]
    );
    let file = "[keys.board]\nusage = \"a\"\n";
    let lost = "it has a now, so keys.board.approve has no key";
    assert_eq!(problems(file), [format!("2: keys.board.usage: {lost}")]);
    assert_eq!(
        of(&keys(file), Window::Details, KeyAction::Approve),
        [""; 0]
    );
    let file = "[keys.board]\napprove = \"r\"\n[keys.details]\napprove = \"a\"\n";
    let lost = "2: keys.board.approve: it has r now, so keys.board.reject has no key";
    assert_eq!(
        problems(file),
        [
            format!("{lost} in the conversation with an agent"),
            format!("{lost} in the list of the closed tasks"),
            format!("{lost} on the board"),
        ]
    );
    assert_eq!(of(&keys(file), Window::Details, KeyAction::Reject), ["r"]);
    // The two states of a conversation have one table.
    let file = "[keys.talk]\nother_part = \"f\"\n";
    let lost = "2: keys.talk.other_part: it has f now, so";
    assert_eq!(
        problems(file),
        [
            format!("{lost} keys.board.fix has no key in the conversation with an agent"),
            format!("{lost} keys.talk.finish has no key"),
        ]
    );
}

/// `docs/terminal-ui/keys.md#for-only-one-of-the-two`
/// The conversation with an agent is the only window that has `decided`.
#[test]
fn a_line_for_all_windows_that_counts_in_none_takes_no_key_away() {
    let keys = |file: &str| {
        let (settings, wrong) = InUse::begin(&Look::Text(file.to_owned()), Interface::Terminal);
        (settings.keys().clone(), wrong)
    };
    let one = "[keys.board]\ndecided = \"s\"\n";
    let (found, wrong) = keys(one);
    assert_eq!(found.of(KeyAction::Stop), []);
    assert_eq!(wrong.len(), 1, "{wrong:?}");

    let (found, wrong) = keys(&format!("{one}[keys.talk]\ndecided = \"x\"\n"));
    assert_eq!(
        found.of(KeyAction::Stop),
        Keys::default().of(KeyAction::Stop)
    );
    assert_eq!(wrong, [""; 0]);
    let in_talk = found.on(Window::Talk);
    assert_eq!(in_talk.of(KeyAction::Decided)[0].to_string(), "x");
}

#[test]
fn a_key_of_the_terminal_ui_alone_wins_over_one_of_a_window() {
    let file = "\
        [keys.details]\n\
        approve = \"w\"\n\
        reject = \"x\"\n\
        [tui.keys.board]\n\
        approve = \"y\"\n\
        fix = \"z\"\n\
        [tui.keys.details]\n\
        fix = \"R\"\n";
    assert_eq!(problems(file), [""; 0]);
    let used = keys(file);
    let details = |action| of(&used, Window::Details, action);
    assert_eq!(details(KeyAction::Approve), ["y"]);
    assert_eq!(details(KeyAction::Reject), ["x"]);
    assert_eq!(details(KeyAction::Fix), ["R"]);
    assert_eq!(of(&used, Window::Board, KeyAction::Fix), ["z"]);
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn what_is_fixed_in_a_window_is_free_in_the_others() {
    let refused = |file: &str| problems(file).pop().unwrap_or_default();
    for (table, action, text, where_it_is) in [
        (
            "board",
            "talk",
            "ctrl+g",
            "in the conversation with an agent",
        ),
        ("lead", "clear", "ctrl+g", "in the conversation with a lead"),
        (
            "talk",
            "finish",
            "ctrl+g",
            "in the conversation with an agent",
        ),
        (
            "talk",
            "approve",
            "ctrl+g",
            "in the conversation with an agent",
        ),
        ("projects", "fold", "0", "in the list of projects"),
        ("board", "find", "9", "on the board"),
    ] {
        let file = format!("[keys.{table}]\n{action} = \"{text}\"\n");
        let why = format!("{text} does something else {where_it_is}");
        assert_eq!(refused(&file), format!("2: keys.{table}.{action}: {why}"));
        assert_eq!(changed(&file), [""; 0]);
    }
    for (table, action, text) in [
        ("board", "usage", "ctrl+g"),
        ("details", "approve", "ctrl+g"),
        ("details", "approve", "7"),
    ] {
        let file = format!("[keys.{table}]\n{action} = \"{text}\"\n");
        assert_eq!(refused(&file), "");
        let found = KeyAction::named(action).unwrap();
        let window = Window::ALL.into_iter().find(|it| it.name() == table);
        assert_eq!(of(&keys(&file), window.unwrap(), found), [text]);
    }
}

/// `docs/terminal-ui/keys.md#for-only-one-of-the-two`
#[test]
fn a_key_for_only_one_wins_there_and_the_other_one_only_checks_it() {
    let file = "\
        [keys.board]\n\
        approve = \"w\"\n\
        reject = \"x\"\n\
        [tui.keys.board]\n\
        approve = \"x\"\n\
        [gui.keys.board]\n\
        approve = \"cmd+k\"\n\
        reject = \"i t u\"\n\
        nothing = \"a\"\n\
        fix = \"cmd+enter\"\n";
    assert_eq!(
        problems(file),
        [
            "3: keys.board.reject: x is the key of keys.board.approve in line 5",
            "8: gui.keys.board.reject: `i t u`: an action has one key, or two one after the other",
            "9: gui.keys.board.nothing: unknown name. `nook ui` lists all of them",
            "10: gui.keys.board.fix: the app keeps cmd+enter for itself: confirm",
        ]
    );
    assert_eq!(changed(file), ["approve = \"x\""]);
    let (app, _) = InUse::begin(&Look::Text(file.to_owned()), Interface::App);
    let of_the_app = |action| of(app.keys(), Window::Details, action);
    assert_eq!(of_the_app(KeyAction::Approve), ["cmd+k"]);
    assert_eq!(of_the_app(KeyAction::Reject), ["x"]);
    assert_eq!(of_the_app(KeyAction::Fix), ["f"]);
    let file = "[tui.keys.board]\napprove = \"cmd+a\"\n[keys.board]\napprove = \"w\"\n";
    assert_eq!(changed(file), ["approve = \"w\""]);
    let file = "[tui.keys.board]\napprove = \"x\"\n[keys.board]\napprove = \"w\"\n";
    assert_eq!(changed(file), ["approve = \"x\""]);
}

#[test]
fn a_default_that_is_left_and_that_macos_keeps_is_said() {
    let file = "[keys.board]\ndown = \"ctrl+j\"\n";
    let left = "keys.board.next_project has only \"ctrl+down\", which macOS keeps for itself";
    let says = format!("2: keys.board.down: it has ctrl+j now, so {left}");
    assert_eq!(problems(file), [says]);
    let next = keys(file).of(KeyAction::NextProject).to_vec();
    assert_eq!(next, [key("ctrl+down").into()]);
    let file = "[keys.board]\ndown = [\"x\", \"ctrl+down\"]\n";
    assert_eq!(problems(file), [""; 0]);
}

#[test]
fn a_key_that_macos_keeps_can_stand_beside_another_one() {
    let file = "[keys.board]\nnext_project = [\"ctrl+n\", \"ctrl+down\"]\n";
    assert_eq!(problems(file), [""; 0]);
    let used = keys(file);
    let (_, written, source) = used
        .all()
        .find(|(name, ..)| name.action == KeyAction::NextProject)
        .unwrap();
    assert_eq!(written, "[\"ctrl+n\", \"ctrl+down\"]");
    assert_eq!(source, Source::File(2));
}

#[test]
fn a_quote_is_written_as_the_file_needs_it() {
    let file = "[keys.board]\nfind = '\"'\ncommand = '\\'\n";
    let written = changed(file).join("\n");
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(
        changed(&format!("[keys.board]\n{written}\n")),
        changed(file)
    );
}

/// `docs/terminal-ui/settings.md#the-file`
#[test]
fn a_change_of_the_keys_is_said_and_they_stay_while_the_file_cannot_be_used() {
    let look = |text: &str| Look::Text(text.to_owned());
    let mut settings = InUse::begin(&look(""), Interface::Terminal).0;
    let mut change = |text: &str| settings.change(&look(text));
    let approve = |keys: &str| vec![(KeyName::from(KeyAction::Approve), keys.to_owned())];

    let first = change("[keys.board]\napprove = \"w\"\n");
    assert_eq!(first.took_keys, approve("\"w\""));
    assert_eq!(
        change("\n[keys.board]\napprove = \"w\"\n").took_keys,
        approve("")[..0]
    );
    for gone in ["", "[keys.board\n"] {
        let said = change(gone);
        assert_eq!(said.took_keys, approve("")[..0]);
        assert!(said.wrong[0].ends_with("The settings in use stay"));
    }
    let second = change("[keys.board]\napprove = \"ctrl+i\"\n");
    assert_eq!(second.took_keys, approve("\"a\""));
    assert_eq!(second.wrong.len(), 1);

    let of_details = |keys: &str| {
        let (window, action) = (Window::Details, KeyAction::Approve);
        vec![(KeyName { window, action }, keys.to_owned())]
    };
    let own = change("[keys.details]\napprove = \"y\"\n");
    assert_eq!(own.took_keys, of_details("\"y\""));
    let both = change("[keys.board]\napprove = \"w\"\n[keys.details]\napprove = \"y\"\n");
    assert_eq!(both.took_keys, approve("\"w\""));
    let gone = change("[keys.board]\napprove = \"w\"\n");
    assert_eq!(gone.took_keys, of_details("\"w\""));

    let mut other = first.clone();
    let dropped = (KeyName::from(KeyAction::Drop), "\"d\"".to_owned());
    other.took_keys.push(dropped.clone());
    other.took_keys.extend(of_details("\"y\""));
    let both = other.and_then(second);
    let mut expected = vec![dropped];
    expected.extend(of_details("\"y\""));
    expected.extend(approve("\"a\""));
    assert_eq!(both.took_keys, expected);
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn the_documentation_names_every_table_and_its_examples_can_be_used() {
    let page = include_str!("../../../../../docs/terminal-ui/keys.md");
    let tables: Vec<_> = page
        .lines()
        .filter_map(|line| line.strip_prefix("| `[keys."))
        .map(|line| line.split(']').next().unwrap())
        .collect();
    assert_eq!(tables, Window::ALL.map(Window::name));
    let examples: Vec<_> = page
        .split("```toml\n")
        .skip(1)
        .map(|after| after.split("```").next().unwrap())
        .collect();
    assert_eq!(examples.len(), 4);
    for example in examples {
        assert_eq!(problems(example), [""; 0], "{example}");
        assert_ne!(changed(example).len(), 0);
    }
}

/// `docs/terminal-ui/keys.md#every-name`
#[test]
fn the_documentation_has_every_name_with_its_keys_and_what_it_does() {
    let page = include_str!("../../../../../docs/terminal-ui/keys.md");
    let (_, page) = page.split_once("\n## Every name\n").unwrap();
    let rows: Vec<_> = page
        .lines()
        .filter(|line| line.starts_with("| `"))
        .collect();
    let expected: Vec<_> = Keys::default()
        .all()
        .map(|(KeyName { action, .. }, ..)| {
            let keys = Keys::default().of(action).to_vec();
            let keys: Vec<_> = keys.iter().map(|key| format!("`{key}`")).collect();
            let windows = action.windows();
            let windows = if windows == Window::ALL {
                "all".to_owned()
            } else {
                let names: Vec<_> = windows.into_iter().map(Window::name).collect();
                names.join(", ")
            };
            format!(
                "| `{}` | {} | {} | {windows} |",
                action.verb(),
                keys.join(", "),
                action.label()
            )
        })
        .collect();
    assert_eq!(rows, expected);
}

/// Otherwise nobody could be told what has them.
#[test]
fn the_keys_of_the_app_are_written_as_a_key_is_shown() {
    for (keys, does) in keys_of_the_app() {
        assert_eq!(
            parse(keys, Reader::App),
            Err(format!("the app keeps {keys} for itself: {does}"))
        );
    }
    assert_eq!(parse("cmd+k", Reader::App).unwrap().to_string(), "cmd+k");
}

#[test]
fn what_the_app_keeps_is_wrong_also_as_the_second_key_and_written_by_hand() {
    for key in ["esc", "ctrl+0", "ctrl+9", "cmd+w"] {
        for keys in [key.to_owned(), format!("i {key}")] {
            let file = format!("[gui.keys.details]\napprove = {keys:?}\n");
            let problem = problems(&file).concat();
            let why = format!("2: gui.keys.details.approve: the app keeps {key} for itself: ");
            assert!(problem.starts_with(&why), "{problem}");
        }
    }
    assert!(parse("shift+esc", Reader::App).is_ok());
}

/// A key that waits for a second one has to be free of everything else.
#[test]
fn what_the_app_has_besides_goes_where_an_action_has_the_key_or_begins_with_it() {
    let besides = |file: &str, window| -> Vec<String> {
        let (app, _) = InUse::begin(&Look::Text(file.to_owned()), Interface::App);
        let all = app.keys().on(window).besides().into_iter();
        all.map(|(key, _)| key.to_string()).collect()
    };
    let all = ["pagedown", "pageup", "w", "W"];
    assert_eq!(besides("", Window::Details), all);
    assert_eq!(besides("", Window::Talk), all[..2]);
    let file = "[keys.details]\napprove = \"w x\"\nfix = \"pageup\"\n";
    assert_eq!(besides(file, Window::Details), ["pagedown", "W"]);
    assert_eq!(besides(file, Window::Closed), all[..2]);
    // The app does not have this action, so the key does what it always does there.
    let file = "[keys.details]\nother_output = \"w\"\n";
    assert_eq!(besides(file, Window::Details), all);
}
