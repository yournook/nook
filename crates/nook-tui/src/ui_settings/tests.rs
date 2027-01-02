use std::fs;
use std::os::unix::fs::symlink;

use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;
use nook_words::Language;

use super::Setting::{Copy, Desktop, Hints, Motion, Sound};
use super::Value::On;
use super::{InUse, Look, Said, Setting, Source, Value, check, look, system_says};

fn text(text: &str) -> Look {
    Look::Text(text.to_owned())
}

fn begin(file: &str) -> InUse {
    InUse::begin(&text(file)).0
}

fn off(settings: &InUse) -> Vec<Setting> {
    let all = settings.all();
    all.filter(|(_, used)| used.value == On(false))
        .map(|(setting, _)| setting)
        .collect()
}

fn sources(settings: &InUse) -> Vec<String> {
    let all = settings.all();
    all.map(|(setting, used)| format!("{setting} = {}: {}", used.value, used.source))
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
        ("notify.sound = false", Sound),
        ("screen = { hints = false }", Hints),
    ] {
        assert_eq!(off(&begin(file)), [setting], "{file}");
        assert_eq!(problems(file), [""; 0], "{file}");
        assert_eq!(off(&begin(&file.replace("false", "true"))), [], "{file}");
    }
}

#[test]
fn the_first_variable_that_says_something_is_the_language_of_the_system() {
    let says = |all: &[(&str, &str)]| {
        system_says(|name| {
            let found = all.iter().find(|(it, _)| *it == name);
            found.map(|(_, said)| (*said).to_owned())
        })
    };
    let lang = ("LANG", "de_DE.UTF-8");
    assert_eq!(says(&[]), None);
    assert_eq!(says(&[("LC_ALL", ""), lang]).unwrap(), lang.1);
    let messages = ("LC_MESSAGES", "ja_JP.UTF-8");
    assert_eq!(says(&[lang, messages]).unwrap(), messages.1);
    assert_eq!(says(&[lang, messages, ("LC_ALL", "C")]).unwrap(), "C");
}

/// `docs/terminal-ui/settings.md#the-language`
#[test]
fn the_language_is_one_that_nook_has_or_that_of_the_system() {
    let chosen = |file: &str| {
        let all: Vec<_> = begin(file).all().collect();
        all[Setting::Language as usize].1.value
    };
    let line = |value: &str| format!("[screen]\nlanguage = {value}\n");
    assert_eq!(chosen(""), Value::Language(None));
    assert_eq!(chosen(&line("\"system\"")), Value::Language(None));
    for language in Language::ALL {
        let file = line(&format!("{:?}", language.tag()));
        assert_eq!(chosen(&file), Value::Language(Some(language)));
        assert_eq!(begin(&file).language(), language);
        assert_eq!(problems(&file), [""; 0]);
    }
    for (value, why) in [
        (
            "\"it\"",
            "unknown name, expected one of: system, en, ja, es, fr, de",
        ),
        ("true", "expected a string, found boolean"),
    ] {
        let file = line(value);
        assert_eq!(chosen(&file), Value::Language(None));
        let problem = format!("~/.nook/ui.toml, line 2: screen.language: {why}");
        assert_eq!(problems(&file), [problem]);
    }
    let said = begin("").change(&text(&line("\"ja\"")));
    let took = said.took.iter();
    let took: Vec<_> = took.map(|(it, now)| format!("{it} = {now}")).collect();
    assert_eq!(took, ["screen.language = \"ja\""]);
}

#[test]
fn a_value_comes_from_the_file_then_from_the_default() {
    let file = text("[notify]\nsound = true\n\n[screen]\nhints = false\n");
    let (settings, wrong) = InUse::begin(&file);
    assert_eq!(wrong, [""; 0]);
    assert_eq!(
        sources(&settings),
        [
            "notify.desktop = true: the default",
            "notify.sound = true: ~/.nook/ui.toml, line 2",
            "clipboard.copy = true: the default",
            "screen.motion = true: the default",
            "screen.hints = false: ~/.nook/ui.toml, line 5",
            "screen.language = \"system\": the default",
        ]
    );
    assert_eq!(InUse::begin(&Look::Missing), (InUse::default(), Vec::new()));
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
    let (settings, wrong) = InUse::begin(&text(file));
    assert_eq!(wrong, expected);
    assert_eq!(off(&settings), [Desktop, Hints]);
}

#[test]
fn a_file_that_is_no_toml_names_the_line_and_leaves_what_there_is_without_it() {
    let file = "[notify]\nsound = false\ndesktop = = false\n";
    let (settings, wrong) = InUse::begin(&text(file));
    assert_eq!(off(&settings), []);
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
    let said = settings.change(&text("[screen]\nhints = false\nmotion = false\n"));
    let took = vec![(Sound, On(true)), (Motion, On(false))];
    assert_eq!(
        said,
        Said {
            took,
            ..Said::default()
        }
    );
    assert_eq!(off(&settings), [Motion, Hints]);
    let said = settings.change(&text(
        "# a comment\n[screen]\nhints = false\nmotion = false\n",
    ));
    assert_eq!(said, Said::default());
    let hints = Source::File(3);
    assert_eq!(
        settings
            .all()
            .nth(Hints as usize)
            .map(|(_, used)| used.source),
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
        let said = settings.change(&now);
        assert_eq!(said.took, []);
        assert!(!said.is_right_again);
        let [wrong] = &said.wrong[..] else {
            panic!("{said:?}");
        };
        assert!(wrong.starts_with(why), "{wrong}");
        assert!(wrong.ends_with(". The settings in use stay"), "{wrong}");
        assert_eq!(off(&settings), [Sound]);

        let said = settings.change(&text("[notify]\nsound = false\n"));
        let is_right_again = true;
        assert_eq!(
            said,
            Said {
                is_right_again,
                ..Said::default()
            }
        );
        let said = settings.change(&text("[notify]\nsound = false\n\n"));
        assert_eq!(said, Said::default());
    }
}

#[test]
fn a_file_of_which_nothing_was_in_use_can_go_without_a_word() {
    for now in [Look::Missing, text("")] {
        let mut settings = begin("# nothing yet\n");
        assert_eq!(settings.change(&now), Said::default());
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
        let said = settings.change(&text(&with_copy));
        assert_eq!(
            said.took,
            [(Copy, On(false)), (Motion, On(true))],
            "{sound}"
        );
        assert_eq!(said.wrong.len(), 1, "{sound}");
        assert_eq!(off(&settings), [Sound, Copy], "{sound}");
        let said = settings.change(&text("[clipboard]\ncopy = false\n"));
        assert_eq!(said.took, [(Sound, On(true))], "{sound}");
    }
    let mut settings = begin("[notify]\nsound = false\n");
    let said = settings.change(&text("[keys.board]\naprove = \"x\"\n"));
    assert_eq!(said.took, [(Sound, On(true))]);

    let mut settings = begin("[notify]\nsound = false\n");
    for name in ["suond", "sonud"] {
        let said = settings.change(&text(&format!("[notify]\n{name} = false\n")));
        assert_eq!((said.wrong.len(), said.is_right_again), (1, false));
        assert_eq!(off(&settings), [Sound]);
    }
    let said = settings.change(&text("[notify]\nsound = false\n"));
    assert_eq!((said.took, said.is_right_again), (vec![], true));
}

/// `docs/terminal-ui/settings.md#for-only-one-of-the-two`
#[test]
fn a_value_for_the_terminal_ui_alone_wins_and_one_for_the_gui_is_only_checked() {
    let common = "[notify]\nsound = false\ndesktop = false\n[screen]\nhints = true\n";
    let own = "[tui.notify]\nsound = true\n[tui.screen]\nhints = false\n[tui.clipboard]\n\
               copy = false\n";
    let gui = "[gui.notify]\nsound = true\n[gui.clipboard]\ncopy = true\n[gui.screen]\n\
               motion = false\n";
    for file in [[common, own, gui].concat(), [gui, own, common].concat()] {
        assert_eq!(problems(&file), [""; 0]);
        assert_eq!(off(&begin(&file)), [Desktop, Copy, Hints], "{file}");
    }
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
             hints, language",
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
    assert_eq!(used, [0, 0, 0]);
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
            let said = settings.change(&text(&[common, mistake].concat()));
            assert_eq!((said.took, said.wrong.len()), (vec![], 1), "{mistake}");
            assert_eq!(off(&settings), [Sound], "{mistake}");
        }
        assert_eq!(off(&begin(&[common, mistake].concat())), [], "{mistake}");
        let said = settings.change(&text(common));
        assert_eq!(said.took, [(Sound, On(true))], "{mistake}");
        let other = "[notify]\nsound = false\nvolume = 1\n";
        let said = settings.change(&text(other));
        assert_eq!(said.took, [(Sound, On(false))], "{mistake}");
    }
    for mistake in ["[screen]\nmotoin = false\n", "[clipboard]\ncopy = 0\n"] {
        let mut settings = begin(own);
        let said = settings.change(&text(&[common, mistake].concat()));
        assert_eq!(said.took, [(Sound, On(true))], "{mistake}");
    }
    let mut settings = begin(own);
    let said = settings.change(&text("[gui.notify]\nsuond = false\n"));
    assert_eq!(said.took, [(Sound, On(true))]);
}

#[test]
fn what_nobody_has_heard_is_said_together_with_what_comes_next() {
    let of_the_file = |line| format!("~/.nook/ui.toml, line {line}: wrong");
    let first = Said {
        took: vec![(Sound, On(false)), (Copy, On(false))],
        wrong: vec![of_the_file(1), of_the_file(3)],
        ..Said::default()
    };
    let next = Said {
        took: vec![(Sound, On(true)), (Motion, On(false))],
        wrong: vec![of_the_file(2)],
        ..Said::default()
    };
    let both = first.and_then(next);
    assert_eq!(
        both.took,
        [(Copy, On(false)), (Sound, On(true)), (Motion, On(false))]
    );
    assert_eq!(both.wrong, [of_the_file(2)]);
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
