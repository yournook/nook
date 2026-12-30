//! Nothing that a person wrote may be lost here: `docs/terminal-ui/settings.md#the-old-place`.

use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::PathBuf;

use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;

use super::{Found, Move, OLD_FILE, Plan, loses_nothing, move_over, take_out};

const OLD: &str = "\
# For every project
max_parallel = 4

# My own screen
[notify] # since May
# too loud
sound = false # at night

[env]
A = \"# no comment\"

[screen]
motion = false
# more later
";

struct Fixture {
    home: TempHome,
    nook: NookDir,
}

impl Fixture {
    fn new(old: &str, new: Option<&str>) -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.path());
        fs::write(nook.config_file(), old).unwrap();
        if let Some(new) = new {
            fs::write(nook.ui_file(), new).unwrap();
        }
        Self { home, nook }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn read(&self) -> (String, Option<String>) {
        let old = fs::read_to_string(self.nook.config_file()).unwrap();
        (old, fs::read_to_string(self.nook.ui_file()).ok())
    }

    /// Fails unless the move is refused with a text that has `why`, and nothing is changed.
    #[track_caller]
    fn is_refused(&self, why: &str) {
        let before = (self.read(), self.names());
        let error = chain(&move_over(&self.nook).unwrap_err());
        assert!(error.contains(why), "{error}");
        assert_eq!((self.read(), self.names()), before);
    }

    /// What is in the directory, so that no file is left there.
    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(self.home.path()).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name());
        let mut names: Vec<_> = names.map(|name| name.into_string().unwrap()).collect();
        names.sort();
        names
    }
}

fn chain(error: &dyn std::error::Error) -> String {
    let source = error.source().map_or_default(chain);
    format!("{error}: {source}")
}

#[track_caller]
fn plan(from: &str, to: &str) -> Plan {
    Plan::new(from, to).unwrap()
}

#[test]
fn whole_tables_move_with_their_comments_and_the_rest_stays_as_it_is() {
    let fixture = Fixture::new(OLD, None);
    let names = fixture.names();
    let said = move_over(&fixture.nook).unwrap();
    let expected = "Moved notify.sound, screen.motion from ~/.nook/nook.toml to ~/.nook/ui.toml.";
    assert_eq!(said, [expected]);
    let old = "# For every project\nmax_parallel = 4\n\n[env]\nA = \"# no comment\"\n\n\
               # more later\n";
    let new = "# My own screen\n[notify] # since May\n# too loud\nsound = false # at night\n\n\
               [screen]\nmotion = false\n";
    assert_eq!(fixture.read(), (old.to_owned(), Some(new.to_owned())));
    assert_eq!(
        fixture.names(),
        [&names[..], &["ui.toml".to_owned()]].concat()
    );

    let said = move_over(&fixture.nook).unwrap();
    let expected = "Nothing to move: ~/.nook/nook.toml has no setting of the screen.";
    assert_eq!(said, [expected]);
    assert_eq!(fixture.read(), (old.to_owned(), Some(new.to_owned())));
}

/// The old place was for both interfaces, so its values are no other ones than those for one.
#[test]
fn a_value_for_one_interface_neither_stops_a_move_nor_takes_its_place() {
    let to = "[tui.notify]\nsound = true\n\n[gui.notify]\nsound = true\n";
    let plan = plan("[notify]\nsound = false\n", to);
    assert_eq!(plan.from, "");
    assert_eq!(plan.to, format!("{to}\n[notify]\nsound = false\n"));
    let said = "Moved notify.sound from ~/.nook/nook.toml to ~/.nook/ui.toml.";
    assert_eq!(plan.said, [said]);
}

/// What was wrong there would have said something else for both, or only for one.
#[test]
fn a_name_that_is_no_table_stops_a_move_only_if_it_is_for_both() {
    let old = "[notify]\nsound = false\n";
    let to = "[tui]\nnotify = 1\n";
    let expected = format!("{to}\n[notify]\nsound = false\n");
    assert_eq!(plan(old, to).to, expected);

    let error = Plan::new(old, "notify = 1\n").err().unwrap();
    let said = "notify.sound is false in ~/.nook/nook.toml, line 2, but not valid in \
                ~/.nook/ui.toml, line 1\n";
    assert!(chain(&error).contains(said), "{error}");
}

#[test]
fn a_table_that_is_there_gets_the_lines_that_it_does_not_have() {
    let from = "# mine\n[notify] # loud\n# a\nsound = false # b\n# c\ndesktop = true # d\n";
    let to = "[screen]\nhints = false\n\n[notify]\n# here\ndesktop = true\n";
    let plan = plan(from, to);
    assert_eq!(plan.from, "");
    let expected = "[screen]\nhints = false\n\n[notify]\n# mine\n# loud\n# a\nsound = false # b\n\
                    # c\n# d\n# here\ndesktop = true\n";
    assert_eq!(plan.to, expected);
    let said = [
        "Moved notify.sound from ~/.nook/nook.toml to ~/.nook/ui.toml.",
        "Took notify.desktop out of ~/.nook/nook.toml, because ~/.nook/ui.toml has the same.",
    ];
    assert_eq!(plan.said, said);
}

#[test]
fn the_ends_of_the_texts_and_several_tables_fit_together() {
    for (from, to, left, expected) in [
        // No line end at the end of either.
        (
            "[screen]\nmotion = false",
            "[screen]",
            "",
            "[screen]\nmotion = false\n",
        ),
        (
            "[screen]\nmotion = false",
            "[notify]\nsound = true",
            "",
            "[notify]\nsound = true\n\n[screen]\nmotion = false\n",
        ),
        // Two tables that are there, and one that is not.
        (
            "[screen]\nmotion = false\n[clipboard]\ncopy = true\n[notify]\nsound = false\n",
            "[notify]\ndesktop = true\n[screen]\nhints = true\n",
            "",
            "[notify]\nsound = false\ndesktop = true\n[screen]\nmotion = false\nhints = true\n\n\
             [clipboard]\ncopy = true\n",
        ),
        // Only an empty line too many goes.
        (
            "a_comment = 1\n[notify]\nsound = false\n\n[env]\n",
            "",
            "a_comment = 1\n\n[env]\n",
            "[notify]\nsound = false\n",
        ),
        (
            "[notify]\nsound = false\n\n[env]\n",
            "",
            "[env]\n",
            "[notify]\nsound = false\n",
        ),
        // A comment of a setting that moves goes with it, also if the same is there.
        (
            "[notify]\n# loud\nsound = false\n",
            "[notify]\n# loud\ndesktop = true\n",
            "",
            "[notify]\n# loud\nsound = false\n# loud\ndesktop = true\n",
        ),
        // Of a setting that is there already, only a comment that its table has is left out.
        (
            "[notify]\n# loud\n# at night\nsound = false\n",
            "[notify]\nsound = false # loud\n\n[screen]\n# at night\nhints = true\n",
            "",
            "[notify]\n# at night\nsound = false # loud\n\n[screen]\n# at night\nhints = true\n",
        ),
        (
            "[notify]\n# at night\nsound = false\n",
            "[notify]\nsound = false\n# at night\n[screen]\nhints = true\n",
            "",
            "[notify]\n# at night\nsound = false\n# at night\n[screen]\nhints = true\n",
        ),
        (
            "[notify]\n# loud\nsound = false\n",
            "[notify]\nsound = false # loud?\n",
            "",
            "[notify]\n# loud\nsound = false # loud?\n",
        ),
        // A table without a setting has nothing to move.
        (
            "[notify]\n# sound = false\n\n[screen]\nmotion = false\n",
            "",
            "[notify]\n# sound = false\n\n",
            "[screen]\nmotion = false\n",
        ),
        // Windows line ends stay.
        (
            "[notify]\r\nsound = false\r\n",
            "",
            "",
            "[notify]\r\nsound = false\r\n",
        ),
    ] {
        let from = from.replace("a_comment = 1", "max_parallel = 1");
        let left = left.replace("a_comment = 1", "max_parallel = 1");
        let plan = plan(&from, to);
        assert_eq!((plan.from, plan.to.as_str()), (left, expected), "{from}");
    }
}

#[test]
fn a_setting_with_another_value_in_each_file_is_refused_with_both_places() {
    let old = "[notify]\nsound = false\ndesktop = false\n[screen]\nmotion = false\n";
    let new = "[notify]\ndesktop = false\n\nsound = true\n[screen]\nmotion = 0\n";
    let fixture = Fixture::new(old, Some(new));
    fixture.is_refused(
        "notify.sound is false in ~/.nook/nook.toml, line 2, but true in ~/.nook/ui.toml, line 4\n\
         screen.motion is false in ~/.nook/nook.toml, line 5, but not valid in ~/.nook/ui.toml, \
         line 6\n\
         Nothing was moved. Take out the line that you do not want, and run `nook ui --move` \
         again",
    );
}

#[test]
fn what_cannot_be_moved_safely_is_refused() {
    for (old, new, why) in [
        (
            "notify.sound = false\n",
            None,
            "~/.nook/nook.toml, line 1: nook can only move settings below a line [notify]",
        ),
        (
            "screen = { motion = false }\n",
            None,
            "~/.nook/nook.toml, line 1: nook can only move settings below a line [screen]",
        ),
        (
            "[screen]\nmotion = false\n",
            Some("\nscreen.hints = true\n"),
            "~/.nook/ui.toml, line 2: nook can only move settings below a line [screen]",
        ),
        (
            "[screen]\nmotion = false\nspeed = 3\n",
            None,
            "screen.speed: unknown key",
        ),
        (
            "[screen]\nmotion = false\n",
            Some("[notify\n"),
            "~/.nook/ui.toml, line 1: ",
        ),
    ] {
        Fixture::new(old, new).is_refused(why);
    }
}

#[test]
fn a_file_that_is_read_only_or_has_another_name_is_refused() {
    let old = "[notify]\nsound = false\n";
    let new = "[screen]\nhints = false\n";
    for name in ["nook.toml", "ui.toml"] {
        let fixture = Fixture::new(old, Some(new));
        fs::set_permissions(fixture.path(name), Permissions::from_mode(0o400)).unwrap();
        fixture.is_refused(&format!("~/.nook/{name} is read only"));

        let fixture = Fixture::new(old, Some(new));
        fs::hard_link(fixture.path(name), fixture.path("other")).unwrap();
        fixture.is_refused(&format!("~/.nook/{name} has another name on the disk"));
    }
}

#[test]
fn a_file_that_would_get_another_owner_or_group_is_refused() {
    let fixture = Fixture::new("[notify]\nsound = false\n", None);
    let found = || Found::at(OLD_FILE, fixture.path("nook.toml")).unwrap();
    let (user, group) = found().owner.unwrap();
    let file = fs::metadata(fixture.path("nook.toml")).unwrap();
    assert_eq!((user, group), (file.uid(), file.gid()));
    for owner in [(user + 1, group), (user, group + 1)] {
        let mut other = found();
        other.owner = Some(owner);
        let error = other.stage("new").unwrap_err().to_string();
        let expected = "~/.nook/nook.toml would get another owner or group";
        assert!(error.starts_with(expected), "{error}");
    }
    found().stage("new").unwrap();
    let names = fs::read_dir(fixture.home.path()).unwrap().count();
    assert_eq!(names, 1, "the new files are gone");
}

#[test]
fn a_link_whose_file_stays_the_same_is_not_named() {
    let text = "[notify]\nsound = false\n";
    let fixture = Fixture::new(text, Some(text));
    let behind = fixture.path("behind.toml");
    fs::rename(fixture.path("ui.toml"), &behind).unwrap();
    symlink(&behind, fixture.path("ui.toml")).unwrap();
    let said = move_over(&fixture.nook).unwrap();
    let expected = "Took notify.sound out of ~/.nook/nook.toml, because ~/.nook/ui.toml has the \
                    same.";
    assert_eq!(said, [expected]);
}

#[test]
fn a_directory_that_cannot_be_written_or_searched_is_refused() {
    let fixture = Fixture::new("[notify]\nsound = false\n", Some("# mine\n"));
    let dir = fixture.path("dotfiles");
    fs::create_dir(&dir).unwrap();
    fs::rename(fixture.path("ui.toml"), dir.join("ui.toml")).unwrap();
    symlink(dir.join("ui.toml"), fixture.path("ui.toml")).unwrap();
    fs::set_permissions(&dir, Permissions::from_mode(0o500)).unwrap();
    fixture.is_refused("could not write ~/.nook/ui.toml");
    fs::set_permissions(&dir, Permissions::from_mode(0o700)).unwrap();

    // It is not taken for a file that is missing.
    let no_dir = NookDir::new(fixture.nook.config_file());
    let error = chain(&move_over(&no_dir).unwrap_err());
    assert!(
        error.contains("could not read ~/.nook/nook.toml"),
        "{error}"
    );
}

#[test]
fn a_link_stays_and_the_file_behind_it_keeps_its_mode() {
    let fixture = Fixture::new("[notify]\nsound = false\n", Some("# mine\n"));
    let mut said = vec!["Moved notify.sound from ~/.nook/nook.toml to ~/.nook/ui.toml.".to_owned()];
    fs::create_dir(fixture.path("dotfiles")).unwrap();
    for (name, mode) in [("ui.toml", 0o640), ("nook.toml", 0o644)] {
        let behind = fixture.path("dotfiles").join(name);
        fs::rename(fixture.path(name), &behind).unwrap();
        fs::set_permissions(&behind, Permissions::from_mode(mode)).unwrap();
        symlink(&behind, fixture.path(name)).unwrap();
        let behind = behind.canonicalize().unwrap();
        let behind = behind.display();
        said.push(format!("~/.nook/{name} is a link, so {behind} changed."));
    }
    assert_eq!(move_over(&fixture.nook).unwrap(), said);
    for (name, mode, text) in [
        ("ui.toml", 0o640, "# mine\n\n[notify]\nsound = false\n"),
        ("nook.toml", 0o644, ""),
    ] {
        assert!(fixture.path(name).is_symlink(), "{name}");
        let behind = fixture.path("dotfiles").join(name);
        assert_eq!(fs::read_to_string(&behind).unwrap(), text, "{name}");
        let permissions = fs::metadata(&behind).unwrap().permissions();
        assert_eq!(permissions.mode() & 0o7777, mode, "{name}");
    }
}

#[test]
fn a_new_file_is_open_only_to_its_owner() {
    let fixture = Fixture::new("[notify]\nsound = false\n", None);
    move_over(&fixture.nook).unwrap();
    let permissions = fs::metadata(fixture.nook.ui_file()).unwrap().permissions();
    assert_eq!(permissions.mode() & 0o7777, 0o600);
}

#[test]
fn links_that_lead_nowhere_or_to_the_same_file_are_refused() {
    let fixture = Fixture::new("[notify]\nsound = false\n", None);
    symlink("nook.toml", fixture.nook.ui_file()).unwrap();
    fixture.is_refused("~/.nook/ui.toml and ~/.nook/nook.toml are the same file");

    let fixture = Fixture::new("[notify]\nsound = false\n", None);
    symlink("nowhere", fixture.nook.ui_file()).unwrap();
    fixture.is_refused("could not read ~/.nook/ui.toml");
}

#[test]
fn nothing_is_moved_without_the_old_file() {
    let fixture = Fixture::new("", None);
    fs::remove_file(fixture.nook.config_file()).unwrap();
    let said = move_over(&fixture.nook).unwrap();
    let expected = "Nothing to move: ~/.nook/nook.toml has no setting of the screen.";
    assert_eq!(said, [expected]);
    let files = [fixture.nook.config_file(), fixture.nook.ui_file()];
    assert!(files.iter().all(|file| !file.exists()));
}

/// The new files are on the disk then, and nobody has seen them.
#[test]
fn a_file_that_somebody_changes_meanwhile_is_left_as_it_is() {
    let old = "[notify]\nsound = false\n";
    for name in ["nook.toml", "ui.toml"] {
        let fixture = Fixture::new(old, None);
        let names = fixture.names();
        let prepared = Move::prepare(&fixture.nook).unwrap().unwrap();
        fs::write(fixture.path(name), "# somebody else\n").unwrap();
        let before = fixture.read();
        let error = prepared.finish().unwrap_err().to_string();
        let expected = format!(
            "~/.nook/{name} has just changed, so it was left as it is; run `nook ui --move` again"
        );
        assert_eq!(error, expected);
        assert_eq!(fixture.read(), before, "{name}");
        let left = fixture.names();
        let left = left.iter().filter(|name| *name != "ui.toml");
        assert_eq!(left.collect::<Vec<_>>(), names.iter().collect::<Vec<_>>());
    }
}

#[test]
fn a_move_that_was_stopped_in_between_is_ended_by_the_next_one() {
    let old = OLD.replace("[notify] # since May\n", "[notify] # since May\n\n");
    let fixture = Fixture::new(&old, Some("[screen]\nhints = false\n"));
    let Move { to, .. } = Move::prepare(&fixture.nook).unwrap().unwrap();
    to.0.replace(to.1).unwrap();
    let (left, new) = fixture.read();
    assert_eq!(left, old);
    let new = new.unwrap();
    assert!(new.contains("sound = false # at night"), "{new}");

    let said = move_over(&fixture.nook).unwrap();
    let expected = "Took notify.sound, screen.motion out of ~/.nook/nook.toml, because \
                    ~/.nook/ui.toml has the same.";
    assert_eq!(said, [expected]);
    let (old, now) = fixture.read();
    // No comment is there twice.
    assert_eq!(now, Some(new));
    assert!(
        !old.contains("[notify]") && !old.contains("[screen]"),
        "{old}"
    );
}

#[test]
fn a_file_that_changes_between_the_two_steps_is_named_and_loses_nothing() {
    let fixture = Fixture::new("[notify]\nsound = false\n", None);
    let Move { from, to, .. } = Move::prepare(&fixture.nook).unwrap().unwrap();
    to.0.replace(to.1).unwrap();
    let edited = "max_parallel = 2\n[notify]\nsound = false\n";
    fs::write(fixture.nook.config_file(), edited).unwrap();
    // A directory that cannot be synced keeps the settings in the old file too.
    let gone = fixture.path("gone");
    let Move { from: again, .. } = Move::prepare(&fixture.nook).unwrap().unwrap();
    let error = chain(&take_out(again, &gone).unwrap_err());
    assert!(error.contains("could not write the directory"), "{error}");
    assert_eq!(fixture.read().0, edited);

    let error = chain(&take_out(from, fixture.home.path()).unwrap_err());
    let expected = "~/.nook/ui.toml has the settings now, but ~/.nook/nook.toml still has them too";
    assert!(error.starts_with(expected), "{error}");
    assert!(
        error.contains("~/.nook/nook.toml has just changed"),
        "{error}"
    );
    let new = "[notify]\nsound = false\n".to_owned();
    assert_eq!(fixture.read(), (edited.to_owned(), Some(new)));
}

#[test]
fn a_plan_that_loses_something_is_found() {
    let before = (
        "max_parallel = 2\n[notify] # a\nsound = false\n",
        "[screen]\nhints = true\n",
    );
    let right = (
        "max_parallel = 2\n",
        "[screen]\nhints = true\n[notify] # a\nsound = false\n",
    );
    assert!(loses_nothing(before, right));
    for (old, new) in [
        // The comment, a value, the wrong value, and one that was there.
        (right.0, "[screen]\nhints = true\n[notify]\nsound = false\n"),
        (right.0, "[screen]\nhints = true\n[notify] # a\n"),
        (
            right.0,
            "[screen]\nhints = true\n[notify] # a\nsound = true\n",
        ),
        (right.0, "[notify] # a\nsound = false\n"),
        // Another setting of the old file, and one that did not go.
        ("", right.1),
        ("max_parallel = 2\n[screen]\nmotion = true\n", right.1),
        // No TOML.
        ("max_parallel =\n", right.1),
        (right.0, "[notify\n# a"),
    ] {
        assert!(!loses_nothing(before, (old, new)), "{old}{new}");
    }
}
