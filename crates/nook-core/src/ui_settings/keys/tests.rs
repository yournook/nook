use super::super::{InUse, Look, Source, check};
use super::{Code, Key, KeyAction, Keys, OWN, ROWS, Reader, Screen, parse};

fn problems(file: &str) -> Vec<String> {
    let all = check(file);
    let all = all.iter().map(ToString::to_string);
    all.map(|it| it.replace("~/.nook/ui.toml, line ", ""))
        .collect()
}

fn keys(file: &str) -> Keys {
    let look = Look::Text(file.to_owned());
    InUse::begin(&look, Ok([].into())).0.keys().clone()
}

/// The actions whose keys are not their defaults, as the file has them.
fn changed(file: &str) -> Vec<String> {
    let all = Keys::default().changed(&keys(file));
    all.iter()
        .map(|(action, keys)| format!("{} = {keys}", action.verb()))
        .collect()
}

fn key(text: &str) -> Key {
    parse(text, Reader::Terminal).unwrap()
}

/// `docs/terminal-ui/keys.md#what-cannot-be-used`
#[test]
fn no_default_is_wrong_or_does_two_things_on_one_screen() {
    let mut lines = vec!["[keys.board]".to_owned()];
    for (action, written, source) in Keys::default().all() {
        assert_eq!(source, Source::Default);
        let row = &ROWS[action as usize];
        assert_eq!(
            Keys::default().of(action).len(),
            row.keys.len(),
            "{action}: a default is no key"
        );
        assert_eq!(KeyAction::named(row.verb), Some(action));
        lines.push(format!("{} = {written}", action.verb()));
    }
    let file = lines.join("\n");
    // As lines, all of them are checked against each other and the keys of each screen.
    assert_eq!(problems(&file), [""; 0]);
    assert_eq!(changed(&file), [""; 0]);
}

#[test]
fn the_keys_of_a_screen_are_written_as_a_key_is_shown() {
    for (screen, own) in OWN {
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
    let of_gui = parse("cmd+ctrl++", Reader::Gui).unwrap();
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
            "\"i t\"",
            "`i t`: two keys one after the other cannot be used yet".to_owned(),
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
        // `e` of the details.
        (
            "\"e\"",
            "e does something else in the details of a task".to_owned(),
        ),
        ("\"7\"", "7 does something else on the board".to_owned()),
    ] {
        let file = format!("[keys.board]\nmerge = \"w\"\napprove = {value}\n");
        let file = file.replace("merge = \"w\"", "merge = \"M\"");
        assert_eq!(
            problems(&file),
            [format!("3: keys.board.approve: {expected}")],
            "{value}"
        );
        assert_eq!(changed(&file), ["merge = \"M\""], "{value}");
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
        [keys.details]\n\
        back = \"x\"\n\
        [tui.notify]\n\
        sound = false\n\
        [gui]\n\
        keys = 1\n";
    let only = "only the table [keys.board] can have keys yet";
    assert_eq!(
        problems(file),
        [
            format!("2: keys.approve: {only}"),
            "4: keys.board.aprove: unknown name. `nook ui` lists all of them".to_owned(),
            format!("6: keys.details: {only}"),
            "8: tui.notify: only keys can be for the terminal UI or the GUI alone yet".to_owned(),
            "11: gui.keys: expected a table, found integer".to_owned(),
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

    // Another default is left, so there is nothing to say.
    let file = "[keys.board]\nclosed = \"tab\"\n";
    assert_eq!(changed(file), ["next_needing = []", "closed = \"tab\""]);
    let file = "[keys.board]\nopen = \"down\"\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(changed(file), ["open = \"down\"", "down = \"j\""]);

    // Somebody who wants no key says so.
    let file = "[keys.board]\napprove = \"r\"\nreject = []\n";
    assert_eq!(problems(file), [""; 0]);
    assert_eq!(changed(file), ["approve = \"r\"", "reject = []"]);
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
    // An agent has no key of these while it works.
    let file = "[keys.board]\nreject = \"a\"\napprove = \"r\"\n";
    assert_eq!(problems(file), [""; 0]);
    // These can be done while it works.
    for action in ["stop", "close_pull_request"] {
        let file = format!("[keys.board]\n{action} = \"a\"\napprove = \"w\"\n");
        let why = "a does something else in the conversation with an agent";
        assert_eq!(problems(&file), [format!("2: keys.board.{action}: {why}")]);
    }
}

/// `docs/terminal-ui/keys.md#for-only-one-of-the-two`
#[test]
fn a_key_of_the_terminal_ui_alone_wins_and_one_of_the_gui_is_only_checked() {
    let file = "\
        [keys.board]\n\
        approve = \"w\"\n\
        reject = \"x\"\n\
        [tui.keys.board]\n\
        approve = \"x\"\n\
        [gui.keys.board]\n\
        approve = \"cmd+enter\"\n\
        reject = \"i t u\"\n\
        nothing = \"a\"\n";
    assert_eq!(
        problems(file),
        [
            "3: keys.board.reject: x is the key of keys.board.approve in line 5",
            "8: gui.keys.board.reject: `i t u`: two keys one after the other cannot be used yet",
            "9: gui.keys.board.nothing: unknown name. `nook ui` lists all of them",
        ]
    );
    assert_eq!(changed(file), ["approve = \"x\""]);
    // Without a right line of its own, the one for both counts.
    let file = "[tui.keys.board]\napprove = \"cmd+a\"\n[keys.board]\napprove = \"w\"\n";
    assert_eq!(changed(file), ["approve = \"w\""]);
    // One before the other in the file says nothing about who wins.
    let file = "[tui.keys.board]\napprove = \"x\"\n[keys.board]\napprove = \"w\"\n";
    assert_eq!(changed(file), ["approve = \"x\""]);
}

#[test]
fn a_default_that_is_left_and_that_macos_keeps_is_said() {
    let file = "[keys.board]\ndown = \"ctrl+j\"\n";
    let left = "keys.board.next_project has only \"ctrl+down\", which macOS keeps for itself";
    let says = format!("2: keys.board.down: it has ctrl+j now, so {left}");
    assert_eq!(problems(file), [says]);
    // It works where nothing keeps it.
    let next = keys(file).of(KeyAction::NextProject).to_vec();
    assert_eq!(next, [key("ctrl+down")]);
    // The one that macOS keeps is taken, and the other one is left.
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
        .find(|(action, ..)| *action == KeyAction::NextProject)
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
    let mut settings = InUse::begin(&look(""), Ok([].into())).0;
    let mut change = |text: &str| settings.change(&look(text), Ok([].into()));
    let approve = |keys: &str| vec![(KeyAction::Approve, keys.to_owned())];

    let first = change("[keys.board]\napprove = \"w\"\n");
    assert_eq!(first.took_keys, approve("\"w\""));
    // Another place of the same line.
    assert_eq!(
        change("\n[keys.board]\napprove = \"w\"\n").took_keys,
        approve("")[..0]
    );
    for gone in ["", "[keys.board\n"] {
        let said = change(gone);
        assert_eq!(said.took_keys, approve("")[..0]);
        assert!(said.wrong[0].ends_with("The settings in use stay"));
    }
    // A mistake in it gives the default back at once, and says nothing about another setting.
    let second = change("[keys.board]\napprove = \"ctrl+i\"\n");
    assert_eq!(second.took_keys, approve("\"a\""));
    assert_eq!(second.wrong.len(), 1);

    // Nobody has read the first one yet.
    let mut other = first.clone();
    other.took_keys.push((KeyAction::Drop, "\"d\"".to_owned()));
    let both = other.and_then(second);
    let expected = vec![
        (KeyAction::Drop, "\"d\"".to_owned()),
        (KeyAction::Approve, "\"a\"".to_owned()),
    ];
    assert_eq!(both.took_keys, expected);
}

/// `docs/terminal-ui/keys.md#every-name`
#[test]
fn the_documentation_has_every_name_with_its_keys_and_what_it_does() {
    let page = include_str!("../../../../../docs/terminal-ui/keys.md");
    let rows: Vec<_> = page
        .lines()
        .filter(|line| line.starts_with("| `"))
        .collect();
    let expected: Vec<_> = Keys::default()
        .all()
        .map(|(action, ..)| {
            let keys = Keys::default().of(action).to_vec();
            let keys: Vec<_> = keys.iter().map(|key| format!("`{key}`")).collect();
            format!(
                "| `{}` | {} | {} |",
                action.verb(),
                keys.join(", "),
                action.label()
            )
        })
        .collect();
    assert_eq!(rows, expected);
}
