//! Tests of `nook ui`, and of the settings of the screen on a pseudo-terminal.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_test_support::{TempHome, Terminal, TerminalOptions, stderr_of, stdout_of};

struct Fixture {
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        fs::create_dir_all(home.nook_dir()).unwrap();
        Self { home }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.nook_dir().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.file(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap()
    }

    /// Replaces the file at once, as most editors do.
    fn replace(&self, name: &str, text: &str) {
        self.write("new", text);
        fs::rename(self.file("new"), self.file(name)).unwrap();
    }

    fn output(&self, args: &[&str]) -> Output {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let command = command.args(args).current_dir(self.home.path());
        command.output().expect("nook should run")
    }

    /// Whether `nook` succeeds with `args`, and what it prints to each output.
    fn nook(&self, args: &[&str]) -> (bool, String, String) {
        let output = self.output(args);
        (
            output.status.success(),
            stdout_of(&output),
            stderr_of(&output),
        )
    }

    fn daemon(&self) -> StopDaemon<'_> {
        assert!(self.output(&["daemon", "start"]).status.success());
        StopDaemon(&self.home)
    }

    fn terminal(&self) -> Terminal {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command.current_dir(self.home.path());
        Terminal::spawn(command, &TerminalOptions::default().size(30, 140))
    }
}

/// `docs/terminal-ui/settings.md#look-at-the-settings`
#[test]
fn the_settings_are_listed_with_where_each_comes_from() {
    let fixture = Fixture::new();
    let defaults = "\
        notify.desktop = true  the default\n\
        notify.sound = true    the default\n\
        clipboard.copy = true  the default\n\
        screen.motion = true   the default\n\
        screen.hints = true    the default\n";
    // The keys come after the settings.
    let ui = |args: &[&str]| {
        let (is_fine, says, wrong) = fixture.nook(args);
        let (settings, keys) = says.split_once("\n\n").unwrap();
        (
            (is_fine, format!("{settings}\n"), wrong),
            keys.lines()
                .map(|it| it.split_once("  ").unwrap())
                .map(|(value, source)| format!("{value}: {}", source.trim_start()))
                .collect::<Vec<_>>(),
        )
    };
    let (settings, keys) = ui(&["ui"]);
    assert_eq!(settings, (true, defaults.to_owned(), String::new()));
    let default = |value: &str| format!("keys.board.{value}: the default");
    let next = default("next_project = [\"ctrl+j\", \"ctrl+down\"]");
    assert!(keys.contains(&default("approve = \"a\"")) && keys.contains(&next));

    fixture.write("nook.toml", "[clipboard]\ncopy = false\n");
    fixture.write(
        "ui.toml",
        "[notify]\nsound = false\n[screen]\nmotion = 1\n[keys.board]\napprove = \"r\"\n\
         [keys.lead]\ndown = \"e\"\nclear = \"x\"\n[tui.screen]\nhints = false\n\
         [gui.screen]\nmotion = false\n[tui.keys.board]\ntalk = \"w\"\n",
    );
    let used = "\
        notify.desktop = true   the default\n\
        notify.sound = false    ~/.nook/ui.toml, line 2\n\
        clipboard.copy = false  ~/.nook/nook.toml, the old place\n\
        screen.motion = true    the default\n\
        screen.hints = false    ~/.nook/ui.toml, line 11\n";
    let wrong = "\
        ~/.nook/ui.toml, line 4: screen.motion: expected a boolean, found integer\n\
        ~/.nook/ui.toml, line 6: keys.board.approve: it has r now, so keys.board.reject has no key\n\
        Run `nook ui --move`: ~/.nook/nook.toml still has [clipboard], now for ~/.nook/ui.toml.\n";
    // It is about this machine with a host too, and does not log in there.
    for args in [&["ui"][..], &["--host", "nowhere.invalid", "ui"]] {
        let expected = (true, used.to_owned(), wrong.to_owned());
        let (settings, keys) = ui(args);
        assert_eq!(settings, expected, "{args:?}");
        let approve = "keys.board.approve = \"r\": ~/.nook/ui.toml, line 6".to_owned();
        assert!(keys.contains(&approve) && keys.contains(&default("reject = []")));
        // A window has a row of its own only for what differs there, after the one for all.
        let mut rows = keys.iter().filter(|it| it.contains(".down = "));
        assert_eq!(
            rows.next(),
            Some(&default("down = [\"j\", \"down\"]")),
            "{keys:?}"
        );
        let of_lead = "keys.lead.down = \"e\": ~/.nook/ui.toml, line 8".to_owned();
        assert_eq!((rows.next(), rows.next()), (Some(&of_lead), None));
        let clear = "keys.lead.clear = \"x\": ~/.nook/ui.toml, line 9".to_owned();
        assert!(keys.contains(&clear));
        // It follows the key of `talk`.
        assert!(
            keys.contains(&default("talk_to_task = \"w t\"")),
            "{keys:?}"
        );
    }
    // Nothing of this needs a daemon.
    assert!(!fixture.file("daemon.sock").exists());
}

/// `docs/terminal-ui/settings.md#look-at-the-settings`
#[test]
fn a_check_fails_only_if_something_in_the_file_is_wrong() {
    let fixture = Fixture::new();
    let check = || fixture.nook(&["ui", "--check"]);
    let fine = |says: &str| (true, format!("{says}\n"), String::new());
    assert_eq!(check(), fine("There is no ~/.nook/ui.toml, which is fine."));
    fixture.write("ui.toml", "[screen]\nhints = false\n");
    assert_eq!(check(), fine("~/.nook/ui.toml has no mistake."));

    fixture.write("ui.toml", "[screen]\nhint = false\nmotion = 1\n");
    let wrong = "\
        ~/.nook/ui.toml, line 2: screen.hint: unknown name, expected one of: motion, hints\n\
        ~/.nook/ui.toml, line 3: screen.motion: expected a boolean, found integer\n";
    assert_eq!(check(), (false, String::new(), wrong.to_owned()));
    fs::write(fixture.file("ui.toml"), b"\xff").unwrap();
    let wrong = "~/.nook/ui.toml, line 1: the text is not valid UTF-8\n";
    assert_eq!(check(), (false, String::new(), wrong.to_owned()));

    let (is_ok, _, said) = fixture.nook(&["ui", "--check", "--move"]);
    assert!(!is_ok && said.contains("cannot be used with"), "{said}");
}

/// `docs/terminal-ui/settings.md#the-old-place`
#[test]
fn the_settings_move_once_and_not_if_they_differ() {
    let fixture = Fixture::new();
    fixture.write("nook.toml", "max_parallel = 2\n\n[notify]\nsound = false\n");
    fixture.write("ui.toml", "[notify]\nsound = true\n");
    let (is_ok, printed, said) = fixture.nook(&["ui", "--move"]);
    assert!(!is_ok && printed.is_empty());
    let differ = "notify.sound is false in ~/.nook/nook.toml, line 4, but true in \
                  ~/.nook/ui.toml, line 2";
    assert!(said.contains(differ), "{said}");

    fs::remove_file(fixture.file("ui.toml")).unwrap();
    let (is_ok, printed, _) = fixture.nook(&["ui", "--move"]);
    let moved = "Moved notify.sound from ~/.nook/nook.toml to ~/.nook/ui.toml.\n";
    assert_eq!((is_ok, printed.as_str()), (true, moved));
    assert_eq!(fixture.read("ui.toml"), "[notify]\nsound = false\n");
    assert_eq!(fixture.read("nook.toml"), "max_parallel = 2\n\n");
    let (is_ok, printed, _) = fixture.nook(&["ui", "--move"]);
    let nothing = "Nothing to move: ~/.nook/nook.toml has no setting of the screen.\n";
    assert_eq!((is_ok, printed.as_str()), (true, nothing));
}

/// `docs/terminal-ui/settings.md#the-file`
#[test]
fn a_change_of_the_file_applies_while_the_terminal_ui_is_open() {
    let fixture = Fixture::new();
    fixture.write("nook.toml", "[notify]\nsound = false\n");
    let _stop = fixture.daemon();
    let terminal = fixture.terminal();
    let says = |text: &str, lists_keys: bool| {
        terminal.wait_for(LONG, |screen| {
            let screen = screen.contents();
            (screen.contains(text) && screen.contains("space keys") == lists_keys).then_some(())
        });
    };
    says(
        "Run `nook ui --move`: ~/.nook/nook.toml still has [notify]",
        true,
    );
    // What was said before stays until a key.
    terminal.send(b"j");
    fixture.replace("ui.toml", "[screen]\nhints = false\n");
    says("~/.nook/ui.toml has changed: screen.hints = false.", false);
    fixture.replace("ui.toml", "[screen]\nhints = maybe\n");
    says("~/.nook/ui.toml, line 2: ", false);
    fs::remove_file(fixture.file("ui.toml")).unwrap();
    says("~/.nook/ui.toml is gone. The settings in use stay.", false);
}
