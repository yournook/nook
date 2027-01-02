use super::super::edit;
use super::super::keys::{KeyAction, KeyName, Keys, Window};
use super::super::{Appearance, For, InUse, Interface, Look, Setting, Value, check};
use super::{Change, Text, What, preview};

use Interface::{App, Terminal};

fn after(text: &str, of: Interface, change: &Change) -> String {
    Text::new(text, of).after(change).unwrap()
}

fn read(text: &str, of: Interface) -> InUse {
    InUse::begin(&Look::Text(text.to_owned()), of).0
}

fn name(text: &str) -> KeyName {
    let (window, verb) = text.split_once('.').unwrap();
    let mut windows = Window::ALL.into_iter();
    KeyName {
        window: windows.find(|it| it.name() == window).unwrap(),
        action: KeyAction::named(verb).unwrap(),
    }
}

/// As a person writes them, such as `a, i t`.
fn keys(change: &str) -> Vec<super::Sequence> {
    let list: Vec<_> = { change.split(", ") }.map(|it| format!("{it:?}")).collect();
    let file = format!(
        "[keys.board]\nmenu = [{}]\n[gui.keys.board]\n",
        list.join(", ")
    );
    read(&file, Terminal).keys().of(KeyAction::Menu).to_vec()
}

fn of(text: &str, interface: Interface, key: &str) -> String {
    What::Keys(name(key)).value(&read(text, interface))
}

const SOUND: What = What::Setting(Setting::Sound);
const OFF: Value = Value::On(false);

#[test]
fn a_change_holds_for_both_unless_this_one_has_a_line_of_its_own() {
    let change = Change::Set(Setting::Sound, OFF);
    let both = "[notify]\nsound = false\n";
    for of in [App, Terminal] {
        assert_eq!(after("", of, &change), both);
    }
    let own = "[notify]\nsound = true # both\n\n[tui.notify]\nsound = true\n";
    let expected = own.replace("true\n", "false\n");
    assert_eq!(after(own, Terminal, &change), expected);
    let expected = own.replace("true #", "false #");
    assert_eq!(after(own, App, &change), expected);

    let language = Value::Language(Some(nook_words::Language::German));
    let changed = after(both, App, &Change::Set(Setting::Language, language));
    assert_eq!(changed, format!("{both}\n[screen]\nlanguage = \"de\"\n"));
    let dark = Value::Appearance(Appearance::Dark);
    let changed = after(&changed, App, &Change::Set(Setting::Appearance, dark));
    assert!(changed.ends_with("language = \"de\"\nappearance = \"dark\"\n"));
    assert_eq!(check(&changed), []);
}

#[test]
fn every_name_can_be_changed_for_both_and_for_only_one() {
    let all: Vec<_> = What::all().collect();
    assert!(all.len() > Setting::ALL.len() + KeyAction::ALL.len());
    for what in all {
        let value = match what {
            What::Setting(setting) => Value::to_string(setting.choices().last().unwrap()),
            What::Keys(_) => "[]".to_owned(),
        };
        for of in [For::Both, For::Only(Terminal), For::Only(App)] {
            let text = edit::with("", &what.path(of), Some(&value)).unwrap();
            assert_eq!(check(&text), [], "{text}");
            let [terminal, app] = [Terminal, App].map(|it| what.value(&read(&text, it)) == value);
            let expected = [of != For::Only(App), of != For::Only(Terminal)];
            assert_eq!([terminal, app], expected, "{text}");
        }
    }
}

#[test]
fn what_is_for_only_one_can_be_shared_again() {
    let text = "# mine\n[notify]\nsound = true\n";
    let only = after(text, App, &Change::OnlyHere(SOUND));
    assert_eq!(only, format!("{text}\n[gui.notify]\nsound = true\n"));
    let off = after(&only, App, &Change::Set(Setting::Sound, OFF));
    assert_eq!(off, format!("{text}\n[gui.notify]\nsound = false\n"));
    // Each of them can give the other one its value.
    let same = Change::UseTheSame(SOUND);
    assert_eq!(after(&off, App, &same), text.replace("true", "false"));
    assert_eq!(after(&off, Terminal, &same), text);
    // Without a line for both, the default needs none.
    let only = "[tui.notify]\nsound = false\n";
    assert_eq!(after(only, App, &same), "");
    assert_eq!(after(only, Terminal, &same), "[notify]\nsound = false\n");
}

#[test]
fn a_key_is_taken_from_what_has_it() {
    let take = |from: &[&str]| Change::Keys {
        name: name("board.approve"),
        keys: keys("down"),
        from: from.iter().map(|it| name(it)).collect(),
    };
    let text = after("", Terminal, &take(&["board.down"]));
    assert_eq!(text, "[keys.board]\ndown = \"j\"\napprove = \"down\"\n");
    assert_eq!(check(&text), []);
    // Nobody agreed that another one loses its key.
    let only = "[keys.board]\ndown = \"down\"\n";
    let refused = Text::new(only, Terminal).after(&take(&[])).unwrap_err();
    assert_eq!(
        refused,
        "~/.nook/ui.toml, line 3: keys.board.approve: down is the key of keys.board.down in line 2"
    );
    // What the other interface has for itself counts too.
    let of_the_app = "[gui.keys.board]\nusage = \"K\"\n";
    let give = Change::Keys {
        name: name("board.approve"),
        keys: keys("K"),
        from: Vec::new(),
    };
    let refused = Text::new(of_the_app, Terminal).after(&give).unwrap_err();
    assert!(
        refused.contains("K is the key of keys.board.usage"),
        "{refused}"
    );
}

#[test]
fn a_key_that_is_taken_for_only_one_stays_as_it_was_in_the_other_one() {
    for one in [App, Terminal] {
        let own = one.table();
        // What loses the key has a line for both, and then only its default.
        for shared in ["usage = \"K\"\n", ""] {
            let text = format!("[keys.board]\n{shared}[{own}.keys.board]\nclosed = \"y\"\n");
            let key = if shared.is_empty() { "u" } else { "K" };
            let take = Change::Keys {
                name: name("board.closed"),
                keys: keys(key),
                from: vec![name("board.usage")],
            };
            let now = after(&text, one, &take);
            assert_eq!(of(&now, one, "board.usage"), "[]");
            assert_eq!(of(&now, one, "board.closed"), format!("{key:?}"));
            let other = one.other();
            assert_eq!(read(&now, other).keys(), read(&text, other).keys());
            assert_eq!(check(&now), []);
        }
    }
}

/// As `docs/terminal-ui/keys.md#where-they-count` allows it.
#[test]
fn an_action_of_one_window_can_have_its_line_in_the_table_for_all() {
    let text = "[gui.keys.board]\nclear = \"y\"\n";
    let change = Change::Keys {
        name: name("lead.clear"),
        keys: keys("z"),
        from: Vec::new(),
    };
    let now = after(text, App, &change);
    assert_eq!(now, "[gui.keys.board]\nclear = \"z\"\n");
    assert_eq!(of(&now, App, "lead.clear"), "\"z\"");
    assert_eq!(after(&now, App, &Change::ToDefault(name("lead.clear"))), "");
    let all = Change::AllKeysToDefault;
    assert_eq!(preview(&Text::new(text, App), &all).unwrap().len(), 1);
    assert_eq!(after(text, App, &all), "");
}

#[test]
fn what_was_in_use_before_a_file_was_gone_goes_on_with_a_change() {
    let text = "[notify]\nsound = false\n[keys.board]\napprove = \"H\"\n[keys.details]\n\
                fix = [\"y\", \"z\"]\n[gui.screen]\nmotion = false\n\
                [gui.keys.board]\nusage = \"cmd+u\"\nstop = []\n";
    let before = read(text, App);
    for now in ["", "\n"] {
        let now = Text::with_in_use(now, &before);
        assert!(now.has_line(For::Only(App), What::Setting(Setting::Motion)));
        assert!(now.has_line(For::Both, SOUND));
        let now = now.after(&Change::Set(Setting::Copy, OFF)).unwrap();
        assert_eq!(check(&now), []);
        let now = read(&now, App);
        assert_eq!(now.value(Setting::Copy), OFF);
        for what in What::all().filter(|it| *it != What::Setting(Setting::Copy)) {
            assert_eq!(what.value(&now), what.value(&before), "{what:?}");
        }
    }
    // A file with something in it says everything.
    let other = Text::with_in_use("# mine\n", &before);
    assert_eq!(other.text, "# mine\n");
}

#[test]
fn what_an_older_app_kept_is_for_only_the_app_and_takes_no_line_away() {
    let japanese = Value::Language(Some(nook_words::Language::Japanese));
    let dark = Value::Appearance(Appearance::Dark);
    let kept = [(Setting::Language, japanese), (Setting::Appearance, dark)];
    let with = |text: &str| Text::new(text, App).with_kept(&kept).unwrap();
    let now = with("");
    assert_eq!(read(&now, App).value(Setting::Language), japanese);
    assert_eq!(read(&now, App).appearance(), Appearance::Dark);
    assert_eq!(read(&now, Terminal).language(), None);
    assert_eq!(check(&now), []);
    // Also a wrong one is what the person wrote.
    for table in ["screen", "gui.screen"] {
        let text = format!("[{table}]\nlanguage = \"jp\"\n");
        let now = with(&text);
        assert!(now.starts_with(&text), "{now}");
        assert_eq!(now.matches("language").count(), 1);
        assert_eq!(read(&now, App).appearance(), Appearance::Dark);
    }
    assert!(Text::new("[screen\n", App).with_kept(&kept).is_err());
}

/// A mistake that is there already does not keep anybody from changing something else.
#[test]
fn only_a_new_problem_keeps_the_file_as_it_is() {
    let text = "[notify]\nvolume = 3\n[keys.board]\nstop = \"K\"\ndrop = \"K\"\n";
    let change = Change::Set(Setting::Sound, OFF);
    let changed = after(text, App, &change);
    assert!(changed.starts_with("[notify]\nvolume = 3\nsound = false\n"));
    assert_eq!(check(text).len(), check(&changed).len());

    let broken = Text::new("[notify\n", App).after(&change).unwrap_err();
    assert!(broken.starts_with("~/.nook/ui.toml, line 1: "), "{broken}");
    let inline = Text::new("tui = { notify = { sound = true } }\n", Terminal);
    let what = What::Setting(Setting::Motion);
    assert_eq!(
        inline.after(&Change::OnlyHere(what)).unwrap_err(),
        "nook cannot change tui.screen.motion in the form that ~/.nook/ui.toml has. Change it there"
    );
}

#[test]
fn a_problem_is_new_if_it_says_something_else_and_not_if_its_line_moved() {
    let before = ["line 3: a is wrong".to_owned()];
    let now = |all: &[&str]| super::first_new(&before, all.iter().map(|&it| it.into()).collect());
    assert_eq!(now(&["line 4: a is wrong"]), None);
    let new = "line 5: b is wrong";
    assert_eq!(now(&["line 4: a is wrong", new]).as_deref(), Some(new));
    assert_eq!(now(&[new]).as_deref(), Some(new));
}

#[test]
fn a_key_goes_back_to_its_default_alone_or_with_all_others() {
    let text = "[keys.board]\napprove = \"H\"\nfix = \"K\"\n\n[keys.details]\napprove = \"e\"\n\n\
                [gui.keys.board]\nfix = \"y\"\n";
    let back = |it: &str, of| after(text, of, &Change::ToDefault(name(it)));
    assert_eq!(
        back("board.approve", Terminal),
        text.replace("approve = \"H\"\n", "")
    );
    // That of a window follows the one for all of them.
    let without = back("details.approve", Terminal);
    assert!(!without.contains("[keys.details]"));
    assert_eq!(of(&without, Terminal, "details.approve"), "\"H\"");
    // Here the line for both has something else.
    let own = back("board.fix", App);
    assert_eq!(of(&own, App, "board.fix"), "\"f\"");
    assert_eq!(of(&own, Terminal, "board.fix"), "\"K\"");

    let all = after(text, Terminal, &Change::AllKeysToDefault);
    assert_eq!(all, "[gui.keys.board]\nfix = \"y\"\n");
    assert_eq!(after(text, App, &Change::AllKeysToDefault), "");
}

#[test]
fn each_line_that_goes_away_with_all_keys_is_shown_before() {
    let text = "[notify]\nsound = false\n[keys.board]\napprove = \"H\"\nusage = \"u\"\n\
                command = \"z\"\nmenu = \"cmd+k\"\n[keys.details]\nfix = \"e\"\n\
                [tui.keys.board]\nother_output = \"y\"\napprove = \"K\"\n\
                [gui.keys.board]\nstop = \"cmd+u\"\n";
    for of in [App, Terminal] {
        let change = Change::AllKeysToDefault;
        let shown = preview(&Text::new(text, of), &change).unwrap();
        let (before, now) = (
            Text::new(text, of),
            Text::new(&after(text, of, &change), of),
        );
        let mut count = 0;
        for what in What::all() {
            let places = [For::Both, For::Only(App), For::Only(Terminal)];
            let mut gone = places.iter();
            if gone.any(|it| before.has_line(*it, what) && !now.has_line(*it, what)) {
                count += 1;
                let name = what.whole_name();
                assert!(shown.iter().any(|it| it.name.ends_with(&name)), "{name}");
            }
        }
        assert!(count >= 6, "{count}");
    }
    let shown = preview(&Text::new(text, App), &Change::AllKeysToDefault).unwrap();
    let shown: Vec<_> = { shown.iter() }
        .map(|it| format!("{}: {} → {}", it.name, it.old, it.new))
        .collect();
    assert!(shown.contains(&"Approve: H → a".to_owned()), "{shown:?}");
    // The terminal keeps its own line there.
    assert!(
        !shown.iter().any(|it| it.starts_with("Terminal: Approve")),
        "{shown:?}"
    );
    let only_there = |it: &String| it.starts_with("Terminal: ") && it.ends_with("z → :");
    assert!(shown.iter().any(only_there), "{shown:?}");
}

#[test]
fn taking_over_gives_both_the_same_and_shows_it_first() {
    let text = "# mine\n[notify]\nsound = true\n\n[keys.board]\napprove = \"H\"\n\n\
                [keys.details]\nfix = \"R\"\n\n\
                [tui.notify]\nsound = false\n\n[tui.keys.board]\nfix = \"y\"\nreject = \"H\"\n\
                approve = \"K\"\n\n\
                [gui.screen]\nmotion = false\n\n[gui.keys.board]\nusage = \"cmd+u\"\n\
                stop = []\n";
    let differs = |of| -> Vec<String> {
        let all = preview(&Text::new(text, of), &Change::TakeOver).unwrap();
        all.iter()
            .map(|it| format!("{}: {} → {}", it.name, it.old, it.new))
            .collect()
    };
    assert_eq!(
        differs(App),
        [
            "Sound: On → Off",
            "Moving marks: Off → On",
            "The usage of your plan: cmd+u → u",
            "Approve: H → K",
            "Reject: r → H",
            "Stop the run, or a planned resume: No key → s",
            "Let the agent fix it: f → y",
            "Let the agent fix it in the details of a task: R → y",
        ]
    );
    for of in [App, Terminal] {
        let taken = after(text, of, &Change::TakeOver);
        let [now, before] = [(of, &taken[..]), (of.other(), text)].map(|(it, text)| read(text, it));
        let other = read(&taken, of.other());
        for what in What::all() {
            let is_cmd = what.is_only_for_the_app(&before);
            assert_eq!(what.value(&other), what.value(&before), "{taken}");
            assert_eq!(what.value(&now) == what.value(&before), !is_cmd, "{what:?}");
            let own = Text::new(&taken, of);
            assert!(!own.has_line(For::Only(of), what), "{what:?}");
            // A window without a line of its own has that of the board.
            assert!(is_cmd || !own.has_line(For::Only(of.other()), what));
        }
        assert!(taken.starts_with("# mine\n"));
        // The second time, nothing differs.
        let again = preview(&Text::new(&taken, of), &Change::TakeOver).unwrap();
        assert_eq!(again, []);
        assert_eq!(after(&taken, of, &Change::TakeOver), taken);
    }
    assert_eq!(
        Keys::names().count() + Setting::ALL.len(),
        What::all().count()
    );
}
