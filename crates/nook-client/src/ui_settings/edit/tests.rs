use super::{has, with};

const FILE: &str = r#"# my settings, in my order
[screen]   # the screen
  hints = false # no keys

# the bell is for both
[notify]
sound = true   # the bell

[keys.board]
next_project = [
  "ctrl+n", # one
  "ctrl+down",
]

[tui.notify]
sound = false
"#;

fn set(text: &str, path: &str, value: &str) -> String {
    let path: Vec<_> = path.split('.').collect();
    with(text, &path, Some(value)).unwrap()
}

fn without(text: &str, path: &str) -> String {
    let path: Vec<_> = path.split('.').collect();
    with(text, &path, None).unwrap()
}

#[test]
fn a_change_leaves_every_other_byte_as_it_is() {
    for (path, value, old, new) in [
        ("screen.hints", "true", "hints = false", "hints = true"),
        ("notify.sound", "false", "sound = true ", "sound = false "),
        (
            "tui.notify.sound",
            "true",
            "sound = false\n",
            "sound = true\n",
        ),
        (
            "keys.board.next_project",
            "\"x\"",
            "[\n  \"ctrl+n\", # one\n  \"ctrl+down\",\n]",
            "\"x\"",
        ),
        // A new one goes below the last one of its table.
        (
            "screen.language",
            "\"ja\"",
            "# no keys\n",
            "# no keys\n  language = \"ja\"\n",
        ),
        (
            "notify.desktop",
            "false",
            "# the bell\n",
            "# the bell\ndesktop = false\n",
        ),
        (
            "keys.board.approve",
            "\"w\"",
            "  \"ctrl+down\",\n]\n",
            "  \"ctrl+down\",\n]\napprove = \"w\"\n",
        ),
    ] {
        let expected = FILE.replace(old, new);
        assert_ne!(expected, FILE, "{path}");
        assert_eq!(set(FILE, path, value), expected, "{path}");
    }
    let expected = format!("{FILE}\n[gui.screen]\nmotion = false\n");
    assert_eq!(set(FILE, "gui.screen.motion", "false"), expected);
}

#[test]
fn a_line_goes_with_its_comment_and_an_empty_table_with_its_header() {
    for (path, old, new) in [
        ("screen.hints", "  hints = false # no keys\n", ""),
        ("notify.sound", "sound = true   # the bell\n", ""),
        ("tui.notify.sound", "\n[tui.notify]\nsound = false\n", ""),
        (
            "keys.board.next_project",
            "[keys.board]\nnext_project = [\n  \"ctrl+n\", # one\n  \"ctrl+down\",\n]\n\n",
            "",
        ),
        ("keys.board.approve", "", ""),
        ("gui.notify.sound", "", ""),
    ] {
        assert_eq!(without(FILE, path), FILE.replace(old, new), "{path}");
    }
}

/// A screen that puts something there and takes it back leaves nothing.
#[test]
fn what_goes_again_leaves_the_file_as_it_was() {
    for text in [FILE, "", "# nothing yet\n", "[screen]\nhints = true\n"] {
        for path in [
            "gui.screen.motion",
            "menu_bar.keep",
            "gui.keys.talk.decided",
        ] {
            let changed = set(text, path, "false");
            assert!(has(&changed, &path.split('.').collect::<Vec<_>>()));
            assert_eq!(without(&changed, path), text, "{path}");
        }
    }
}

#[test]
fn every_form_of_a_table_can_be_changed() {
    for (text, path, expected) in [
        ("", "screen.hints", "[screen]\nhints = 1\n"),
        ("\n", "screen.hints", "\n[screen]\nhints = 1\n"),
        ("[screen]", "screen.hints", "[screen]\nhints = 1\n"),
        ("[screen] # s", "screen.hints", "[screen] # s\nhints = 1\n"),
        ("a = 1", "screen.hints", "a = 1\n\n[screen]\nhints = 1\n"),
        (
            "screen.motion = true\n[notify]\n",
            "screen.hints",
            "screen.motion = true\nscreen.hints = 1\n[notify]\n",
        ),
        (
            "screen = { motion = true }\n",
            "screen.hints",
            "screen = { motion = true, hints = 1 }\n",
        ),
        (
            "screen = { hints = true, motion = true }\n",
            "screen.hints",
            "screen = { hints = 1, motion = true }\n",
        ),
        (
            "[keys]\nboard.talk = \"t\"\ntalk.fix = \"f\"\n",
            "keys.board.fix",
            "[keys]\nboard.talk = \"t\"\nboard.fix = 1\ntalk.fix = \"f\"\n",
        ),
        (
            "[keys.board]\r\ntalk = \"t\" # é\r\n\r\n[notify]\r\n",
            "keys.board.fix",
            "[keys.board]\r\ntalk = \"t\" # é\r\nfix = 1\r\n\r\n[notify]\r\n",
        ),
        (
            "[notify]\r\nsound = true\r\n",
            "screen.hints",
            "[notify]\r\nsound = true\r\n\r\n[screen]\r\nhints = 1\r\n",
        ),
        (
            "[tui]\n[tui.notify]\nsound = true\n",
            "tui.screen.hints",
            "[tui]\n[tui.notify]\nsound = true\n\n[tui.screen]\nhints = 1\n",
        ),
    ] {
        assert_eq!(set(text, path, "1"), expected, "{text:?}");
    }
    for (text, path, expected) in [
        (
            "screen = { hints = true, motion = true }\n",
            "screen.hints",
            "screen = { motion = true }\n",
        ),
        (
            "screen = { motion = true, hints = true }\n",
            "screen.hints",
            "screen = { motion = true }\n",
        ),
        ("screen = { hints = true }\n", "screen.hints", ""),
        (
            "tui = { screen = { hints = true }, notify = { sound = true } }\n",
            "tui.screen.hints",
            "tui = { screen = {  }, notify = { sound = true } }\n",
        ),
        (
            "screen.hints = true\nscreen.motion = true\n",
            "screen.hints",
            "screen.motion = true\n",
        ),
        // What a person wrote about the table stays, and so does the table.
        (
            "# for the app\n[gui.screen]\nhints = true\n",
            "gui.screen.hints",
            "# for the app\n[gui.screen]\n",
        ),
        (
            "[gui.screen] # the app\nhints = true\n",
            "gui.screen.hints",
            "[gui.screen] # the app\n",
        ),
        (
            "[gui.screen]\nhints = true\n# not yet\n# motion = false\n",
            "gui.screen.hints",
            "[gui.screen]\n# not yet\n# motion = false\n",
        ),
        (
            "[notify]\nsound = true\n[gui.screen]\nhints = true\n",
            "gui.screen.hints",
            "[notify]\nsound = true\n",
        ),
    ] {
        assert_eq!(without(text, path), expected, "{text:?}");
    }
}

#[test]
fn what_is_no_toml_or_has_no_room_is_not_changed() {
    for text in ["[notify\n", "notify = 1\n"] {
        assert_eq!(with(text, &["notify", "sound"], Some("1")), None, "{text}");
    }
    let inline = "tui = { notify = { sound = true } }\n";
    assert_eq!(with(inline, &["tui", "screen", "hints"], Some("1")), None);
}
