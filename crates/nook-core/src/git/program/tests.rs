use std::ffi::OsString;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TempHome;

use super::*;

/// It starts like a compiled one.
const PROGRAM: &str = "\x7fELF one";

/// The directory `name` of `home` with a program in `bin/git` that has this `content`, and with a
/// link to it at `command`.
fn install(home: &TempHome, name: &str, content: &str, command: &str) -> PathBuf {
    let prefix = home.path().join(name);
    let command = prefix.join(command);
    fs::create_dir_all(prefix.join("bin")).unwrap();
    fs::create_dir_all(command.parent().unwrap()).unwrap();
    write(&prefix.join("bin/git"), content, 0o755);
    symlink("../../bin/git", command).unwrap();
    prefix.join("bin")
}

fn write(path: &Path, content: &str, mode: u32) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn path_of(dirs: &[&Path]) -> OsString {
    env::join_paths(dirs).unwrap()
}

fn find(dirs: &[&Path]) -> Option<PathBuf> {
    Program::find(&path_of(dirs)).map(|found| found.path)
}

#[test]
fn only_git_itself_is_known_by_its_file() {
    let home = TempHome::new();
    for (index, command) in COMMANDS.into_iter().enumerate() {
        let bin = install(&home, &format!("git-{index}"), PROGRAM, command);
        assert_eq!(find(&[&bin]), Some(bin.join("git")));
    }
    let bin = home.path().join("git-0/bin");

    // A link to it, as many package managers make, stands for the file that it leads to.
    let links = home.path().join("links");
    fs::create_dir(&links).unwrap();
    symlink(bin.join("git"), links.join("git")).unwrap();
    assert_eq!(find(&[&links]), Some(bin.join("git")));

    // Somebody has put a script in its place, to which the command of Git leads too.
    let wrapped = install(&home, "wrapped", PROGRAM, COMMANDS[0]);
    let git = wrapped.join("git");
    for script in ["#!/bin/sh\nexec git-2 \"$@\"\n", "exec git-2 \"$@\"\n", ""] {
        fs::write(&git, script).unwrap();
        assert_eq!(find(&[&wrapped]), None, "{script:?}");
    }
    // As on macOS, for one kind of processor and for several.
    for start in [*b"\xcf\xfa\xed\xfe", *b"\xca\xfe\xba\xbe"] {
        fs::write(&git, start).unwrap();
        assert_eq!(find(&[&wrapped]), Some(git.clone()), "{start:x?}");
    }
    // One that looks for the real Git is not among its commands, also if a Git is next to it.
    let shims = home.path().join("shims");
    fs::create_dir(&shims).unwrap();
    write(&shims.join("git"), PROGRAM, 0o755);
    assert_eq!(find(&[&shims]), None);
    write(&home.path().join("git-0/bin/other"), PROGRAM, 0o755);
    fs::remove_file(links.join("git")).unwrap();
    symlink(bin.join("other"), links.join("git")).unwrap();
    assert_eq!(find(&[&links]), None);
}

#[test]
fn the_first_program_of_the_path_counts_and_nothing_unclear() {
    let home = TempHome::new();
    let first = install(&home, "first", PROGRAM, COMMANDS[0]);
    let second = install(&home, "second", PROGRAM, COMMANDS[0]);
    let none = home.path().join("none");
    assert_eq!(find(&[&none, &second, &first]), Some(second.join("git")));
    // Below a file, there is nothing either.
    assert_eq!(
        find(&[&first.join("git"), &second]),
        Some(second.join("git"))
    );
    assert_eq!(find(&[&none]), None);

    for unclear in ["", "bin", "."] {
        assert_eq!(find(&[Path::new(unclear), &first]), None, "{unclear:?}");
    }
    let shadowed = home.path().join("shadowed");
    fs::create_dir_all(shadowed.join("git")).unwrap();
    assert_eq!(find(&[&shadowed, &first]), None);
    // A link to itself cannot be read, also by root.
    let circle = home.path().join("circle");
    fs::create_dir(&circle).unwrap();
    symlink("git", circle.join("git")).unwrap();
    assert_eq!(find(&[&circle, &first]), None);
    // Nobody can start it, also not root.
    write(&first.join("git"), PROGRAM, 0o644);
    assert_eq!(find(&[&first, &second]), None);
}

#[test]
fn a_program_is_known_until_its_file_is_another_one_or_was_written_to() {
    let home = TempHome::new();
    let bin = install(&home, "git", PROGRAM, COMMANDS[0]);
    let other = install(&home, "other", PROGRAM, COMMANDS[0]);
    let git = bin.join("git");
    let now = |bin: &Path| Program::find(&path_of(&[bin])).unwrap();
    let found = fs::metadata(&git).unwrap();
    let state = State {
        file: (found.dev(), found.ino()),
        size: 8,
        changed: (found.ctime(), found.ctime_nsec()),
    };
    assert_eq!(now(&bin).state, state);
    let mut known = Known::new();
    assert!(!known.has(&now(&bin)));
    known.add(now(&bin));
    assert!(known.has(&now(&bin)));
    assert!(!known.has(&now(&other)));

    // As a package manager does it, with the same size.
    let new = home.path().join("new");
    write(&new, "\x7fELF two", 0o755);
    fs::rename(&new, &git).unwrap();
    assert!(!known.has(&now(&bin)));
    known.add(now(&bin));
    assert!(known.has(&now(&bin)));
    write(&git, "\x7fELF longer", 0o755);
    assert!(!known.has(&now(&bin)));
}

/// Each part of the state counts by itself, because the others can be the same by chance: another
/// file can get the number of the one that is gone, and the clock of a disk can be coarse.
#[test]
fn each_part_of_the_state_tells_two_files_apart() {
    let state = State {
        file: (1, 2),
        size: 3,
        changed: (4, 5),
    };
    let differ = [
        State {
            file: (9, 2),
            ..state.clone()
        },
        State {
            file: (1, 9),
            ..state.clone()
        },
        State {
            size: 9,
            ..state.clone()
        },
        State {
            changed: (9, 5),
            ..state.clone()
        },
        State {
            changed: (4, 9),
            ..state.clone()
        },
    ];
    let program = |state: &State| Program {
        path: "/usr/bin/git".into(),
        state: state.clone(),
    };
    let mut known = Known::new();
    known.add(program(&state));
    assert!(known.has(&program(&state)));
    for other in &differ {
        assert!(!known.has(&program(other)), "{other:?}");
    }
}
