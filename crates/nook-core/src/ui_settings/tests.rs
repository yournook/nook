use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::TempHome;

use super::Setting::{Copy, Desktop, Hints, Motion, Sound};
use super::{InUse, Look, OldPlace, Said, Setting, Source, check, look, old_place};
use crate::paths::NookDir;

fn text(text: &str) -> Look {
    Look::Text(text.to_owned())
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "it stands for a file that was read"
)]
fn old(values: &[(Setting, bool)]) -> OldPlace {
    Ok(values.iter().copied().collect())
}

fn begin(file: &str) -> InUse {
    InUse::begin(&text(file), old(&[])).0
}

/// The settings that are off.
fn off(settings: &InUse) -> Vec<Setting> {
    let all = Setting::ALL.into_iter();
    all.filter(|&setting| !settings.is_on(setting)).collect()
}

fn sources(settings: &InUse) -> Vec<String> {
    let all = settings.all();
    all.map(|(setting, used)| format!("{setting} = {}: {}", used.is_on, used.source))
        .collect()
}

fn problems(text: &str) -> Vec<String> {
    check(text).iter().map(ToString::to_string).collect()
}

/// `docs/terminal-ui/settings.md#the-file`
#[test]
fn each_setting_is_on_until_its_own_line_turns_it_off() {
    assert_eq!(off(&begin("")), []);
    for (file, setting) in [
        ("[notify]\ndesktop = false", Desktop),
        ("[notify]\nsound = false", Sound),
        ("[clipboard]\ncopy = false", Copy),
        ("[screen]\nmotion = false", Motion),
        ("[screen]\nhints = false", Hints),
        // The other ways of TOML to write a table.
        ("notify.sound = false", Sound),
        ("screen = { hints = false }", Hints),
    ] {
        assert_eq!(off(&begin(file)), [setting], "{file}");
        assert_eq!(problems(file), [""; 0], "{file}");
        assert_eq!(off(&begin(&file.replace("false", "true"))), [], "{file}");
    }
}

/// `docs/terminal-ui/settings.md#the-old-place`: a value in `ui.toml` wins.
#[test]
fn a_value_comes_from_the_file_then_from_the_old_place_then_from_the_default() {
    let file = text("[notify]\nsound = true\n\n[screen]\nhints = false\n");
    let before = old(&[(Sound, false), (Copy, false), (Motion, true)]);
    let (settings, wrong) = InUse::begin(&file, before);
    assert_eq!(wrong, [""; 0]);
    assert_eq!(
        sources(&settings),
        [
            "notify.desktop = true: the default",
            "notify.sound = true: ~/.nook/ui.toml, line 2",
            "clipboard.copy = false: ~/.nook/nook.toml, the old place",
            "screen.motion = true: ~/.nook/nook.toml, the old place",
            "screen.hints = false: ~/.nook/ui.toml, line 5",
        ]
    );
    // Without the file, everything is as before there was one.
    let (settings, wrong) = InUse::begin(&Look::Missing, old(&[(Sound, false)]));
    assert_eq!((off(&settings), wrong), (vec![Sound], Vec::new()));
}

#[test]
fn a_line_that_is_wrong_is_named_and_left_out_and_the_others_count() {
    let file = "\
        [keys]\napprove = \"x\"\n\
        [notify]\nsound = 1\nvolume = 3\ndesktop = false\n\
        [tui.notfy]\nsound = false\n\
        [gui.keys]\nnew = \"cmd+n\"\n\
        [colors]\n\
        [[clipboard]]\ncopy = false\n\
        [screen]\nhints = false\n";
    let expected = [
        "~/.nook/ui.toml, line 2: keys.approve: unknown name, expected one of: board, details, \
         closed, talk, lead, projects",
        "~/.nook/ui.toml, line 4: notify.sound: expected a boolean, found integer",
        "~/.nook/ui.toml, line 5: notify.volume: unknown name, expected one of: desktop, sound",
        "~/.nook/ui.toml, line 7: tui.notfy: unknown name, expected one of: notify, clipboard, \
         screen, keys",
        "~/.nook/ui.toml, line 10: gui.keys.new: unknown name, expected one of: board, details, \
         closed, talk, lead, projects",
        "~/.nook/ui.toml, line 11: colors: unknown name, expected one of: notify, clipboard, \
         screen, keys, tui, gui",
        "~/.nook/ui.toml, line 12: clipboard: expected a table, found array",
    ];
    assert_eq!(problems(file), expected);
    // What is wrong is as if it was not there, so the old place counts for it.
    let (settings, wrong) = InUse::begin(&text(file), old(&[(Sound, false), (Motion, true)]));
    assert_eq!(wrong, expected);
    assert_eq!(off(&settings), [Desktop, Sound, Hints]);
}

#[test]
fn a_file_that_is_no_toml_names_the_line_and_leaves_what_there_is_without_it() {
    let file = "[notify]\nsound = false\ndesktop = = false\n";
    let (settings, wrong) = InUse::begin(&text(file), old(&[(Copy, false)]));
    assert_eq!(off(&settings), [Copy]);
    assert_eq!(wrong, problems(file));
    assert_eq!(wrong.len(), 1);
    assert!(
        wrong[0].starts_with("~/.nook/ui.toml, line 3: "),
        "{wrong:?}"
    );
}

#[test]
fn a_change_says_only_what_has_another_value_now() {
    let mut settings = begin("[notify]\nsound = false\n[screen]\nhints = false\n");
    let said = settings.change(&text("[screen]\nhints = false\nmotion = false\n"), old(&[]));
    let took = vec![(Sound, true), (Motion, false)];
    assert_eq!(
        said,
        Said {
            took,
            ..Said::default()
        }
    );
    assert_eq!(off(&settings), [Motion, Hints]);
    // Another place for the same value is nothing to tell.
    let said = settings.change(
        &text("# a comment\n[screen]\nhints = false\nmotion = false\n"),
        old(&[]),
    );
    assert_eq!(said, Said::default());
    let hints = Source::File(3);
    assert_eq!(
        settings.all().last().map(|(_, used)| used.source),
        Some(hints)
    );
}

/// The settings in use stay, and what is wrong is said (#478).
#[test]
fn a_file_without_anything_to_use_changes_nothing() {
    let directory = TempHome::new();
    let nook = NookDir::new(directory.path());
    fs::create_dir(nook.ui_file()).unwrap();
    for (now, why) in [
        (
            Look::Missing,
            "~/.nook/ui.toml is gone. The settings in use stay",
        ),
        (
            text(""),
            "~/.nook/ui.toml is empty. The settings in use stay",
        ),
        (
            text(" \n\n"),
            "~/.nook/ui.toml is empty. The settings in use stay",
        ),
        (text("[notify\n"), "~/.nook/ui.toml, line 1: "),
        (look(&nook), "~/.nook/ui.toml cannot be read: "),
    ] {
        let mut settings = begin("[notify]\nsound = false\n");
        let said = settings.change(&now, old(&[(Copy, false)]));
        assert_eq!(said.took, []);
        assert!(!said.is_right_again);
        let [wrong] = &said.wrong[..] else {
            panic!("{said:?}");
        };
        assert!(wrong.starts_with(why), "{wrong}");
        assert!(wrong.ends_with(". The settings in use stay"), "{wrong}");
        assert_eq!(off(&settings), [Sound]);

        // The same file again has nothing new, but it says that all is well.
        let said = settings.change(&text("[notify]\nsound = false\n"), old(&[]));
        let is_right_again = true;
        assert_eq!(
            said,
            Said {
                is_right_again,
                ..Said::default()
            }
        );
        let said = settings.change(&text("[notify]\nsound = false\n\n"), old(&[]));
        assert_eq!(said, Said::default());
    }
}

#[test]
fn a_file_of_which_nothing_was_in_use_can_go_without_a_word() {
    for now in [Look::Missing, text("")] {
        let (mut settings, _) = InUse::begin(&text("# nothing yet\n"), old(&[(Sound, false)]));
        assert_eq!(settings.change(&now, old(&[])), Said::default());
        assert_eq!(off(&settings), [Sound]);
    }
}

#[test]
fn a_setting_without_a_line_stays_while_the_file_has_a_mistake_and_the_others_change() {
    for sound in [
        "[notify]\nsound = \"off\"",
        "[notify]\nsuond = false",
        "[notfy]\nsound = false",
        "notify = false",
    ] {
        let mut settings = begin("[notify]\nsound = false\n[screen]\nmotion = false\n");
        let with_copy = format!("{sound}\n[screen]\nmotion = true\n[clipboard]\ncopy = false\n");
        let said = settings.change(&text(&with_copy), old(&[]));
        assert_eq!(said.took, [(Copy, false), (Motion, true)], "{sound}");
        assert_eq!(said.wrong.len(), 1, "{sound}");
        assert_eq!(off(&settings), [Sound, Copy], "{sound}");
        // Once it is right, what the file does not have is not off anymore.
        let said = settings.change(&text("[clipboard]\ncopy = false\n"), old(&[]));
        assert_eq!(said.took, [(Sound, true)], "{sound}");
    }
    // A mistake in the keys is not about a setting, which can still go.
    let mut settings = begin("[notify]\nsound = false\n");
    let said = settings.change(&text("[keys.board]\naprove = \"x\"\n"), old(&[]));
    assert_eq!(said.took, [(Sound, true)]);

    // Somebody moves one by hand and mistypes it. A default has no line that could be mistyped.
    let (mut settings, _) = InUse::begin(&Look::Missing, old(&[(Sound, false)]));
    for name in ["suond", "sonud"] {
        let now = text(&format!("[notify]\n{name} = false\n"));
        let said = settings.change(&now, old(&[(Copy, false)]));
        assert_eq!((said.wrong.len(), said.is_right_again), (1, false));
        assert_eq!(off(&settings), [Sound, Copy]);
    }
    let said = settings.change(&text("[notify]\nsound = false\n"), old(&[]));
    assert_eq!((said.took, said.is_right_again), (vec![(Copy, true)], true));
}

/// `docs/terminal-ui/settings.md#for-only-one-of-the-two`
#[test]
fn a_value_for_the_terminal_ui_alone_wins_and_one_for_the_gui_is_only_checked() {
    let common = "[notify]\nsound = false\ndesktop = false\n[screen]\nhints = true\n";
    let own = "[tui.notify]\nsound = true\n[tui.screen]\nhints = false\n[tui.clipboard]\n\
               copy = false\n";
    let gui = "[gui.notify]\nsound = true\n[gui.clipboard]\ncopy = true\n[gui.screen]\n\
               motion = false\n";
    // Which table comes first in the file says nothing about who wins.
    for file in [[common, own, gui].concat(), [gui, own, common].concat()] {
        assert_eq!(problems(&file), [""; 0]);
        // The old place is for both, so it counts only without any line.
        let (settings, _) = InUse::begin(&text(&file), old(&[(Sound, false), (Motion, false)]));
        assert_eq!(off(&settings), [Desktop, Copy, Motion, Hints], "{file}");
    }
    // Where it comes from is its own line.
    let sources = sources(&begin(&[common, own].concat()));
    let line = |setting, line| format!("{setting}: ~/.nook/ui.toml, line {line}");
    assert_eq!(sources[Sound as usize], line("notify.sound = true", 7));
    assert_eq!(sources[Desktop as usize], line("notify.desktop = false", 3));

    let wrong = "\
        [tui.notify]\nsound = 1\nvolume = 2\n\
        [tui]\nscreen = 3\n\
        [gui.screen]\nhint = true\nmotion = \"no\"\n\
        [gui.colors]\n";
    assert_eq!(
        problems(wrong),
        [
            "~/.nook/ui.toml, line 2: tui.notify.sound: expected a boolean, found integer",
            "~/.nook/ui.toml, line 3: tui.notify.volume: unknown name, expected one of: desktop, \
             sound",
            "~/.nook/ui.toml, line 5: tui.screen: expected a table, found integer",
            "~/.nook/ui.toml, line 7: gui.screen.hint: unknown name, expected one of: motion, \
             hints",
            "~/.nook/ui.toml, line 8: gui.screen.motion: expected a boolean, found string",
            "~/.nook/ui.toml, line 9: gui.colors: unknown name, expected one of: notify, \
             clipboard, screen, keys",
        ]
    );
}

#[test]
fn the_examples_of_the_documentation_can_be_used() {
    let page = include_str!("../../../../docs/terminal-ui/settings.md");
    let examples = page.split("```toml\n").skip(1);
    let used: Vec<_> = examples
        .map(|after| after.split("```").next().unwrap())
        .map(|example| {
            assert_eq!(problems(example), [""; 0], "{example}");
            off(&begin(example)).len()
        })
        .collect();
    // All defaults, and a bell that only the terminal UI rings.
    assert_eq!(used, [0, 0]);
    let example = page.rsplit("```toml\n").next().unwrap();
    let common = example.split("[tui.").next().unwrap();
    assert_eq!(off(&begin(common)), [Sound]);
}

/// `docs/terminal-ui/settings.md#for-only-one-of-the-two`
#[test]
fn a_mistake_in_the_line_for_the_terminal_ui_alone_leaves_what_it_had() {
    let common = "[notify]\nsound = true\n";
    let own = "[tui.notify]\nsound = false\n";
    for mistake in [
        "[tui.notify]\nsound = 0\n",
        "[tui.notify]\nsuond = false\n",
        "[tiu.notify]\nsound = false\n",
    ] {
        let mut settings = begin(&[common, own].concat());
        for _ in 0..2 {
            let said = settings.change(&text(&[common, mistake].concat()), old(&[]));
            assert_eq!((said.took, said.wrong.len()), (vec![], 1), "{mistake}");
            assert_eq!(off(&settings), [Sound], "{mistake}");
        }
        // At the start, nobody knows what it had.
        assert_eq!(off(&begin(&[common, mistake].concat())), [], "{mistake}");
        // Without the line and without a mistake, the one for both counts.
        let said = settings.change(&text(common), old(&[]));
        assert_eq!(said.took, [(Sound, true)], "{mistake}");
        // It is that line now, which a mistake elsewhere does not hold.
        let other = "[notify]\nsound = false\nvolume = 1\n";
        let said = settings.change(&text(other), old(&[]));
        assert_eq!(said.took, [(Sound, false)], "{mistake}");
    }
    // A mistake in a table for both is about no line for the terminal UI alone.
    for mistake in ["[screen]\nmotoin = false\n", "[clipboard]\ncopy = 0\n"] {
        let mut settings = begin(own);
        let said = settings.change(&text(&[common, mistake].concat()), old(&[]));
        assert_eq!(said.took, [(Sound, true)], "{mistake}");
    }
    // One for the GUI holds nothing here.
    let mut settings = begin(own);
    let said = settings.change(&text("[gui.notify]\nsuond = false\n"), old(&[]));
    assert_eq!(said.took, [(Sound, true)]);
}

#[test]
fn what_nobody_has_heard_is_said_together_with_what_comes_next() {
    let of_the_file = |line| format!("~/.nook/ui.toml, line {line}: wrong");
    let of_the_old_place = "~/.nook/nook.toml is not valid".to_owned();
    let first = Said {
        took: vec![(Sound, false), (Copy, false)],
        wrong: vec![of_the_file(1), of_the_old_place.clone()],
        ..Said::default()
    };
    let next = Said {
        took: vec![(Sound, true), (Motion, false)],
        wrong: vec![of_the_file(2)],
        ..Said::default()
    };
    let both = first.and_then(next);
    assert_eq!(both.took, [(Copy, false), (Sound, true), (Motion, false)]);
    assert_eq!(both.wrong, [of_the_file(2), of_the_old_place]);
    assert!(!both.is_right_again);
    for [first, next] in [[true, false], [false, true]] {
        let [first, next] = [first, next].map(|is_right_again| Said {
            is_right_again,
            ..Said::default()
        });
        assert!(first.and_then(next).is_right_again);
    }
}

#[test]
fn an_old_place_that_cannot_be_read_is_said_once_and_keeps_its_values() {
    let broken = || Err("~/.nook/nook.toml is not valid".to_owned());
    let (settings, wrong) = InUse::begin(&text("[screen]\nhints = false\n"), broken());
    assert_eq!(wrong, ["~/.nook/nook.toml is not valid"]);
    assert_eq!(off(&settings), [Hints]);

    let mut settings = InUse::begin(&Look::Missing, old(&[(Sound, false)])).0;
    let said = settings.change(&text("[screen]\nhints = false\n"), broken());
    assert_eq!(said.wrong, ["~/.nook/nook.toml is not valid"]);
    assert_eq!(off(&settings), [Sound, Hints]);
    let said = settings.change(&text("[screen]\nhints = true\n"), broken());
    assert_eq!((said.wrong.len(), said.took), (0, vec![(Hints, true)]));
    // It can be read again, and breaks again.
    settings.change(&text("[screen]\nhints = false\n"), old(&[]));
    assert_eq!(off(&settings), [Hints]);
    let said = settings.change(&text("[screen]\n"), broken());
    assert_eq!(said.wrong, ["~/.nook/nook.toml is not valid"]);
}

/// `docs/terminal-ui/settings.md#the-old-place`
#[test]
fn the_tables_in_the_old_place_are_named_with_the_command_that_moves_them() {
    let about = |file: &str, values: &[(Setting, bool)]| {
        let (settings, _) = InUse::begin(&text(file), old(values));
        settings.about_the_old_place()
    };
    assert_eq!(about("[notify]\nsound = false", &[]), None);
    let expected = "Run `nook ui --move`: ~/.nook/nook.toml still has [notify], [screen], now \
                    for ~/.nook/ui.toml.";
    let values = [(Motion, true), (Sound, false), (Desktop, false)];
    assert_eq!(about("", &values).as_deref(), Some(expected));
    // They are there also if the file says something else.
    let expected = "Run `nook ui --move`: ~/.nook/nook.toml still has [clipboard], now for \
                    ~/.nook/ui.toml.";
    let about = about("[clipboard]\ncopy = true", &[(Copy, false)]);
    assert_eq!(about.as_deref(), Some(expected));
}

#[test]
fn a_look_tells_a_missing_file_from_one_that_cannot_be_read() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    assert_eq!(look(&nook), Look::Missing);
    fs::write(nook.ui_file(), "[notify]\n").unwrap();
    assert_eq!(look(&nook), text("[notify]\n"));

    fs::write(nook.ui_file(), b"[notify]\n# caf\xe9\n").unwrap();
    let Look::Unreadable(problem) = look(&nook) else {
        panic!("it is not UTF-8");
    };
    let expected = "~/.nook/ui.toml, line 2: the text is not valid UTF-8";
    assert_eq!(problem.to_string(), expected);

    fs::remove_file(nook.ui_file()).unwrap();
    symlink("nowhere", nook.ui_file()).unwrap();
    let Look::Unreadable(problem) = look(&nook) else {
        panic!("the link leads nowhere");
    };
    let problem = problem.to_string();
    assert!(
        problem.starts_with("~/.nook/ui.toml cannot be read: "),
        "{problem}"
    );
}

#[test]
fn the_old_place_is_the_file_of_the_home_directory() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    assert_eq!(old_place(&nook), Ok(BTreeMap::new()));
    fs::write(nook.config_file(), "[screen]\nmotion = false\n").unwrap();
    assert_eq!(old_place(&nook), old(&[(Motion, false)]));
    fs::write(
        nook.config_file(),
        "max_parallel = 0\n[screen]\nmotion = false\n",
    )
    .unwrap();
    let why = old_place(&nook).unwrap_err();
    assert!(why.contains("max_parallel: must be at least 1"), "{why}");
}
