use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::time::Instant;

use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;

use super::super::{Setting, Settings, Value, edit};
use super::{LOCK_WAIT, Look, Watch, lock, look, watch, write};

fn text(text: &str) -> Look {
    Look::Text(text.to_owned())
}

#[test]
fn a_file_counts_once_two_looks_find_the_same() {
    let (a, b) = (text("a"), text("b"));
    let mut watch = Watch {
        told: a.clone(),
        last: a.clone(),
    };
    for (now, told) in [
        (&a, false),
        (&b, false),
        (&b, true),
        (&b, false),
        // It is empty only while somebody writes it.
        (&text(""), false),
        (&b, false),
        (&b, false),
        (&Look::Missing, false),
        (&a, false),
        (&a, true),
    ] {
        let expected = told.then(|| now.clone());
        assert_eq!(watch.next(now.clone()), expected, "{now:?}");
    }
}

#[test]
fn the_watch_tells_the_file_and_ends_with_the_ui() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    std::fs::write(home.path().join("ui.toml"), "[screen]\nhints = false\n").unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        let watching = scope.spawn(|| watch(&nook, Look::Missing, |now| sender.send(now).is_ok()));
        assert_eq!(receiver.recv().unwrap(), look(&nook));
        drop(receiver);
        std::fs::remove_file(home.path().join("ui.toml")).unwrap();
        watching.join().unwrap();
    });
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

fn sound_off(text: &str) -> Result<String, String> {
    let path = ["notify", "sound"];
    edit::with(text, &path, Some("false")).ok_or("it is no TOML".to_owned())
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_file_is_made_if_there_is_none_and_keeps_its_mode() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().join("not there yet"));
    let file = nook.ui_file();
    let written = "[notify]\nsound = false\n";
    assert_eq!(write(&nook, LOCK_WAIT, sound_off), Ok(text(written)));
    assert_eq!(fs::read_to_string(&file).unwrap(), written);
    assert_eq!((mode(&file), mode(nook.root())), (0o600, 0o700));

    fs::write(&file, "[notify]\nsound = true # loud\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    write(&nook, LOCK_WAIT, sound_off).unwrap();
    assert_eq!(look(&nook), text("[notify]\nsound = false # loud\n"));
    assert_eq!(mode(&file), 0o640);
    let mut left: Vec<_> = fs::read_dir(nook.root())
        .unwrap()
        .map(|it| it.unwrap().file_name())
        .collect();
    left.sort();
    assert_eq!(left, ["ui.toml", "ui.toml.lock"]);
}

/// Such as one to the settings that a person keeps in a repository.
#[test]
fn a_link_stays_and_the_file_behind_it_changes() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().join("nook"));
    fs::create_dir(nook.root()).unwrap();
    let kept = home.path().join("kept.toml");
    fs::write(&kept, "[notify]\nsound = true\n").unwrap();
    symlink("../kept.toml", nook.ui_file()).unwrap();
    write(&nook, LOCK_WAIT, sound_off).unwrap();
    assert!(nook.ui_file().is_symlink());
    assert_eq!(
        fs::read_to_string(&kept).unwrap(),
        "[notify]\nsound = false\n"
    );
}

#[test]
fn what_cannot_be_read_or_written_stays_and_the_error_says_why() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let file = nook.ui_file();
    let why = || write(&nook, LOCK_WAIT, sound_off).unwrap_err();

    fs::write(&file, "[notify]\nsound = true\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(why().starts_with("~/.nook/ui.toml cannot be written: "));
    assert_eq!(look(&nook), text("[notify]\nsound = true\n"));

    fs::remove_file(&file).unwrap();
    symlink("nowhere", &file).unwrap();
    assert!(why().starts_with("~/.nook/ui.toml cannot be read: "));
    assert!(!home.path().join("nowhere").exists());

    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(why().starts_with("~/.nook/ui.toml cannot be read: "));
}

/// Only a file that is not there is made.
#[test]
fn a_link_to_itself_is_not_replaced() {
    let home = TempHome::new();
    let file = home.path().join("ui.toml");
    symlink("ui.toml", &file).unwrap();
    assert!(super::beside(&file, "").is_err());
}

#[test]
fn what_an_editor_writes_in_between_is_kept() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let file = nook.ui_file();
    fs::write(&file, "[notify]\nsound = true\n").unwrap();
    let times = Cell::new(0);
    let change = |at_most: u32| {
        times.set(0);
        write(&nook, LOCK_WAIT, |text| {
            times.set(times.get() + 1);
            if times.get() <= at_most {
                let more = format!("{text}# {}\n", times.get());
                fs::write(&file, more).unwrap();
            }
            sound_off(text)
        })
    };
    assert_eq!(change(1), Ok(text("[notify]\nsound = false\n# 1\n")));
    assert_eq!(times.get(), 2);

    fs::write(&file, "[notify]\nsound = true\n").unwrap();
    let why = "Something else is writing ~/.nook/ui.toml. Try it again";
    assert_eq!(change(2), Err(why.to_owned()));
    assert_eq!(look(&nook), text("[notify]\nsound = true\n# 1\n# 2\n"));
}

/// A screen does not stand still for good because another program is stuck.
#[test]
fn a_lock_that_stays_is_said() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let _stuck = lock(&nook, LOCK_WAIT).unwrap().unwrap();
    let why = write(&nook, LOCK_WAIT, sound_off).unwrap_err();
    assert!(why.starts_with("Something else is writing"), "{why}");
    assert_eq!(look(&nook), Look::Missing);
}

#[test]
fn nothing_is_lost_if_the_terminal_and_the_app_write_at_once() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let names: Vec<_> = (0..40).map(|it| format!("it_{it}")).collect();
    std::thread::scope(|scope| {
        for names in names.chunks(10) {
            let nook = &nook;
            scope.spawn(move || {
                for name in names {
                    let path = ["notify", name];
                    let add = |text: &str| Ok(edit::with(text, &path, Some("1")).unwrap());
                    write(nook, LOCK_WAIT, add).unwrap();
                }
            });
        }
    });
    let Look::Text(written) = look(&nook) else {
        panic!("it is written");
    };
    assert_eq!(written.lines().count(), 1 + names.len(), "{written}");
}

/// The app has no window yet while it waits for this.
#[test]
fn what_an_older_app_kept_waits_for_a_second_at_most() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let _stuck = lock(&nook, LOCK_WAIT).unwrap().unwrap();
    let begins = Instant::now();
    let kept = [
        (Setting::MenuBar, Value::On(false)),
        (Setting::Sound, Value::On(false)),
    ];
    assert!(Settings::take_kept(&nook, &kept).is_err());
    assert!(begins.elapsed() < LOCK_WAIT);
}
