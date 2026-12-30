use std::fs::Permissions;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TempHome;

use super::*;

/// Keeps `program` as `kept`. Returns where the program is before another one takes its place.
fn keep(program: &Path, kept: &Path) -> PathBuf {
    let program = super::keep(program.to_owned(), kept.to_owned(), copy);
    program.unwrap().path().to_owned()
}

/// As `cp new-nook ~/bin/nook` does it: the file keeps its number. A tool can set back when it was
/// modified, and the other program can have the same size.
#[test]
fn the_copy_is_used_once_something_is_written_into_the_program() {
    let of_the_same_size = |program: &Path| {
        let modified = fs::metadata(program).unwrap().modified().unwrap();
        let changed = || {
            let file = fs::metadata(program).unwrap();
            (file.ctime(), file.ctime_nsec())
        };
        let before = changed();
        // The clock of Linux for this ticks only every few milliseconds.
        while changed() == before {
            fs::write(program, "new").unwrap();
            let file = fs::File::options().write(true).open(program).unwrap();
            file.set_modified(modified).unwrap();
        }
    };
    // It is empty at first, and grows until it is complete.
    let half_written = |program: &Path| drop(fs::File::create(program).unwrap());
    for write in [&of_the_same_size as &dyn Fn(&Path), &half_written] {
        let home = TempHome::new();
        let [program, kept] = ["nook", "kept"].map(|name| home.path().join(name));
        fs::write(&program, "own").unwrap();
        let own = super::keep(program.clone(), kept.clone(), copy).unwrap();
        assert_eq!(own.path(), program);
        let id = |path| id_of(&fs::metadata(path).unwrap());
        let before = id(&program);

        write(&program);

        assert_eq!(id(&program), before);
        assert_eq!(own.path(), kept);
        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
    }
}

/// The copy can have a part of each then, and the steps would start in a program that is not that
/// of the daemon. What an earlier daemon kept stays.
#[test]
fn a_daemon_whose_program_changes_while_it_is_copied_does_not_start() {
    for (is_copied, is_gone) in [(true, false), (false, false), (true, true)] {
        let home = TempHome::new();
        let [program, kept] = ["nook", "kept"].map(|name| home.path().join(name));
        fs::write(&program, "own").unwrap();
        fs::write(&kept, "earlier").unwrap();
        let copies = std::cell::Cell::new(0);
        let change = |from: &Path, to: &Path| {
            copies.set(copies.get() + 1);
            copy(from, to)?;
            if is_gone {
                fs::remove_file(from)?;
            } else {
                fs::write(from, "another")?;
            }
            let failed = || io::Error::other("the disk is full");
            is_copied.then_some(()).ok_or_else(failed)
        };

        let error = super::keep(program, kept.clone(), change).unwrap_err();

        let error = error.to_string();
        assert!(error.contains("replaced just now"), "{error}");
        assert_eq!(copies.get(), 1, "it is another program from now on");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "earlier");
        assert!(!home.path().join("kept.new").exists());
    }
}

/// Such as by a backup, or by macOS when the program starts for the first time.
#[test]
fn a_program_that_only_gets_a_name_or_an_attribute_while_it_is_copied_is_copied_again() {
    for (times, is_kept) in [(1, true), (COPIES - 1, true), (COPIES, false)] {
        let home = TempHome::new();
        let [program, kept] = ["nook", "kept"].map(|name| home.path().join(name));
        fs::write(&program, "own").unwrap();
        let copies = std::cell::Cell::new(0);
        let change = |from: &Path, to: &Path| {
            copies.set(copies.get() + 1);
            if copies.get() > times {
                return copy(from, to);
            }
            // As if the copy had a part of something else.
            fs::write(to, "part")?;
            let before = Seen::at(from)?;
            // The clock of Linux for this ticks only every few milliseconds.
            while Seen::at(from)? == before {
                fs::set_permissions(from, Permissions::from_mode(0o700))?;
            }
            Ok(())
        };

        let own = super::keep(program.clone(), kept.clone(), change);

        assert_eq!(own.is_ok(), is_kept, "{times}");
        assert_eq!(copies.get(), COPIES.min(times + 1));
        if is_kept {
            assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
            assert_eq!(own.unwrap().path(), program, "it is as it was seen last");
        } else {
            assert!(!kept.exists());
        }
        assert!(!home.path().join("kept.new").exists());
    }
}

#[test]
fn the_program_of_the_daemon_stays_when_another_one_takes_its_place() {
    let home = TempHome::new();
    let [program, new, kept] = ["nook", "new", "kept"].map(|name| home.path().join(name));
    // An earlier daemon was of another version.
    fs::write(&kept, "earlier").unwrap();
    fs::write(&program, "own").unwrap();

    let own = super::keep(program.clone(), kept.clone(), copy).unwrap();

    let inode = |path| fs::metadata(path).unwrap().ino();
    // macOS can kill what starts from a file that has another name, once that goes.
    assert_ne!(inode(&kept), inode(&program), "it is a copy");
    // Nothing starts from the copy before that is necessary.
    assert_eq!(own.path(), program);
    fs::write(&new, "new").unwrap();
    fs::rename(&new, &program).unwrap();
    assert_eq!(own.path(), kept);
    assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
    fs::remove_file(&program).unwrap();
    assert_eq!(own.path(), kept);
    assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
}

/// Such as a `nook` that is somewhere else. Whoever says where it is may replace it.
#[test]
fn a_program_without_a_copy_is_where_it_was() {
    let path = Path::new("/gone/nook");
    assert_eq!(Program::at(path.to_owned()).path(), path);
}

/// Such as when nook was uninstalled, and a person runs the copy that is left.
#[test]
fn a_daemon_that_runs_from_the_kept_program_does_not_lose_it() {
    for name in ["kept", "a link", "another name", "kept.new"] {
        let home = TempHome::new();
        let [kept, program] = ["kept", name].map(|name| home.path().join(name));
        match name {
            "kept" => fs::write(&kept, "own").unwrap(),
            // An earlier daemon was killed before it gave this one its name.
            "kept.new" => {
                fs::write(&program, "own").unwrap();
                fs::write(&kept, "earlier").unwrap();
            }
            _ => {
                fs::write(&kept, "own").unwrap();
                if name == "a link" {
                    symlink(&kept, &program).unwrap();
                } else {
                    fs::hard_link(&kept, &program).unwrap();
                }
            }
        }
        let inode = |path| fs::metadata(path).unwrap().ino();
        let own = inode(&program);

        // Only `kept.new` gets another name.
        let expected = if name == "kept.new" { &kept } else { &program };
        assert_eq!(&keep(&program, &kept), expected, "{name}");

        assert_eq!(fs::read_to_string(&kept).unwrap(), "own", "{name}");
        assert_eq!(inode(&kept), own, "{name}");
    }
}

/// The program that the link leads to can go, and what is kept must stay then.
#[test]
fn a_link_in_place_of_the_kept_program_is_replaced_and_not_what_it_leads_to() {
    for of_the_program in [true, false] {
        let home = TempHome::new();
        let [program, other, kept] = ["nook", "other", "kept"].map(|it| home.path().join(it));
        fs::write(&program, "own").unwrap();
        fs::write(&other, "other").unwrap();
        symlink(if of_the_program { &program } else { &other }, &kept).unwrap();

        keep(&program, &kept);

        fs::remove_file(&program).unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");
    }
}

#[test]
fn what_a_daemon_left_that_was_killed_meanwhile_is_not_used() {
    let home = TempHome::new();
    let [program, new, kept, other] =
        ["nook", "kept.new", "kept", "other"].map(|name| home.path().join(name));
    fs::write(&program, "own").unwrap();
    fs::write(&other, "other").unwrap();
    fs::hard_link(&other, &new).unwrap();

    keep(&program, &kept);

    assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
    assert_eq!(fs::read_to_string(&other).unwrap(), "other");
    assert!(!new.exists());
}

/// As on a full disk. A directory cannot be copied like a file.
#[test]
fn what_is_kept_stays_if_the_new_one_cannot_be_made() {
    let home = TempHome::new();
    let [program, kept] = ["nook", "kept"].map(|name| home.path().join(name));
    fs::create_dir(&program).unwrap();
    fs::write(&kept, "earlier").unwrap();

    assert_eq!(keep(&program, &kept), program);

    assert_eq!(fs::read_to_string(&kept).unwrap(), "earlier");
    assert!(!home.path().join("kept.new").exists());
}

/// What is there can be the file of another program. Root can remove every file, but no directory
/// like one.
#[test]
fn nothing_is_copied_into_what_cannot_be_removed() {
    let home = TempHome::new();
    let [program, new, kept] = ["nook", "kept.new", "kept"].map(|name| home.path().join(name));
    fs::write(&program, "own").unwrap();
    fs::create_dir(&new).unwrap();

    let put = put(&program, &kept, |_, to| {
        panic!("copies into {}", to.display());
    });

    assert!(put.is_err());
    assert!(new.is_dir());
    assert!(!kept.exists());
}

#[test]
fn a_program_that_cannot_be_copied_is_used_where_it_is() {
    let home = TempHome::new();
    let program = home.path().join("nook");
    fs::write(&program, "own").unwrap();

    let no_directory = home.path().join("gone/kept");
    assert_eq!(keep(&program, &no_directory), program);
    // What is there cannot be removed, and nothing is written into it.
    let locked = home.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("kept"), "earlier").unwrap();
    fs::set_permissions(&locked, Permissions::from_mode(0o555)).unwrap();
    let used = keep(&program, &locked.join("kept"));
    fs::set_permissions(&locked, Permissions::from_mode(0o755)).unwrap();
    assert_eq!(used, program);
    let there = fs::read_to_string(locked.join("kept")).unwrap();
    assert_eq!(there, "earlier");
}

#[test]
fn the_copy_of_a_program_can_run_also_from_another_disk() {
    let home = TempHome::new();
    let kept = home.path().join("kept");
    // It is on the disk of the system.
    let program = Path::new("/bin/ls");

    assert_eq!(keep(program, &kept), program);

    assert_eq!(fs::read(&kept).unwrap(), fs::read(program).unwrap());
    let mode = fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111);
}

#[test]
fn a_daemon_whose_program_is_gone_says_so_and_what_to_do() {
    let error = found(Err(io::ErrorKind::NotFound.into())).unwrap_err();
    let error = crate::system::error::describe(&error);
    assert!(error.contains("could not find the nook"), "{error}");
    assert!(error.contains("Run the command again: "), "{error}");
}

#[test]
fn only_macos_needs_a_copy() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    fs::create_dir_all(nook.root()).unwrap();

    let program = of_daemon(&nook).unwrap();

    let kept = nook.daemon_program();
    assert_eq!(kept.exists(), !cfg!(target_os = "linux"));
    assert_eq!(program.kept.is_some(), kept.exists());
    assert_eq!(program.path(), running().unwrap());
}
