use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

use nook_test_support::TempHome;
use rustix::fs::mkdirat;

use super::*;
use crate::system::descent::tests::{LEVELS, make_deep};

fn delete_others(dir: &Path, kept: &CStr) -> Deletion {
    let mut deletion = Deletion::default();
    deletion.delete_others(dir, &[kept]);
    deletion
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn directories_without_permissions_go_but_a_link_changes_nothing_where_it_leads() {
    let home = TempHome::new();
    let mine = home.path().join("mine");
    fs::create_dir(&mine).unwrap();
    fs::write(mine.join("file"), "x").unwrap();
    set_mode(&mine, 0o500);
    let dir = home.path().join("dir");
    for mode in [0o500, 0o300, 0o000] {
        let locked = dir.join(format!("a/{mode:o}"));
        fs::create_dir_all(locked.join("inner")).unwrap();
        fs::write(locked.join("inner/file"), "x").unwrap();
        symlink(&mine, locked.join("link")).unwrap();
        set_mode(&locked.join("inner"), mode);
        set_mode(&locked, mode);
    }
    set_mode(&dir, 0o500);

    remove_all(&dir).unwrap();

    assert!(fs::symlink_metadata(&dir).is_err());
    let mode = fs::metadata(&mine).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o500);
    assert!(mine.join("file").exists());
    set_mode(&mine, 0o700);
    remove_all(&dir).expect("there is nothing");
}

/// More levels than the daemon can have files open, and than a path of the system can have.
#[test]
fn directories_go_however_deep_they_are() {
    let home = TempHome::new();
    let dir = home.path().join("dir");
    fs::create_dir(&dir).unwrap();
    let deepest = make_deep(&dir);
    // The first one is needed again after everything below it.
    let first = openat(CWD, &dir, NO_LINK, Mode::empty()).unwrap();
    for parent in [deepest, first] {
        for name in ["a", "z"] {
            mkdirat(&parent, name, Mode::RWXU).unwrap();
        }
    }

    let mut deletion = Deletion::default();
    deletion.delete(&dir);

    assert_eq!(deletion.left(), None);
    assert_eq!(deletion.removed, 1 + LEVELS as u64 + 4);
    assert!(!dir.exists());
}

#[test]
fn a_link_and_a_file_go_themselves() {
    let home = TempHome::new();
    let file = home.path().join("file");
    let link = home.path().join("link");
    fs::write(&file, "x").unwrap();
    symlink(home.path(), &link).unwrap();

    let left = delete_others(&link, c"file").left();
    assert!(left.unwrap().starts_with(link.to_str().unwrap()));
    remove_all(&link).unwrap();
    assert!(!link.is_symlink());
    assert!(file.exists());
    remove_all(&file).unwrap();
    assert!(!file.exists());
}

#[test]
fn what_is_kept_is_the_entry_of_the_directory_itself() {
    let home = TempHome::new();
    let dir = home.path().join("dir");
    fs::create_dir_all(dir.join("sub")).unwrap();
    for file in ["mark", "other", "sub/mark"] {
        fs::write(dir.join(file), "x").unwrap();
    }
    set_mode(&dir, 0o500);

    let deletion = delete_others(&dir, c"mark");

    assert_eq!((deletion.removed, deletion.left()), (3, None));
    let left = fs::read_dir(&dir).unwrap().flatten();
    let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
    assert_eq!(left, ["mark"]);
}

#[test]
#[cfg(target_os = "linux")]
fn a_directory_is_not_empty_if_something_in_it_cannot_be_deleted() {
    // Nobody can delete anything there, also not the superuser.
    let dir = Path::new("/proc/self/ns");
    let opened = openat(CWD, dir, NO_LINK, Mode::empty()).unwrap();
    let mut deletion = Deletion::default();

    assert!(!deletion.empty(&opened, dir, &[]).unwrap());

    assert_eq!(deletion.removed, 0);
    assert!(deletion.left().unwrap().starts_with("/proc/self/ns/"));
}

#[test]
fn a_file_in_place_of_a_directory_on_the_way_is_an_error() {
    let home = TempHome::new();
    fs::write(home.path().join("file"), "x").unwrap();
    let error = remove_all(&home.path().join("file/inner")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
}

#[test]
fn the_space_that_came_free_is_that_of_the_files_without_another_link() {
    let home = TempHome::new();
    let on_disk = |path: &Path| fs::metadata(path).unwrap().blocks() * 512;
    let write = |path: &Path, size: usize| {
        fs::write(path, vec![7; size]).unwrap();
        // Some systems choose the blocks only then.
        fs::File::open(path).unwrap().sync_all().unwrap();
        on_disk(path)
    };
    let dir = home.path().join("dir");
    fs::create_dir_all(dir.join("sub")).unwrap();
    let alone = write(&dir.join("sub/alone"), 100_000);
    let twice = write(&dir.join("twice"), 200_000);
    fs::hard_link(dir.join("twice"), dir.join("sub/twice")).unwrap();
    write(&dir.join("elsewhere"), 400_000);
    fs::hard_link(dir.join("elsewhere"), home.path().join("kept")).unwrap();
    assert!(alone >= 100_000 && twice >= 200_000);
    let dirs = on_disk(&dir) + on_disk(&dir.join("sub"));

    let mut deletion = Deletion::default();
    deletion.delete(&dir);

    assert_eq!(deletion.removed, 6);
    assert_eq!(deletion.freed, alone + twice + dirs);
}

#[test]
fn the_first_files_that_are_left_are_named_and_the_others_counted() {
    let mut deletion = Deletion::default();
    assert_eq!(deletion.left(), None);
    let named = |number| format!("/dev/null/{number}?: Not a directory (os error 20)");
    let mut expected = Vec::new();
    for number in 1..=5 {
        // Nothing can be below a file.
        deletion.delete(Path::new(&format!("/dev/null/{number}\n")));
        expected.truncate(3);
        expected.push(match number {
            1..=3 => named(number),
            _ => format!("and {} more", number - 3),
        });
        assert_eq!(deletion.left().unwrap(), expected.join(", "));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_file_that_cannot_be_deleted_keeps_only_the_directories_above_it() {
    let home = TempHome::new();
    let dir = home.path().join("dir");
    for file in ["a/1", "a/b/locked", "a/b/x", "c/2", "z"] {
        let file = dir.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x").unwrap();
    }
    let file = dir.join("a/b/locked");
    let locked = nook_test_support::Locked::new(&dir, &file);

    let mut deletion = Deletion::default();
    deletion.delete(&dir);

    let why = "Operation not permitted (os error 1)";
    assert_eq!(
        deletion.left().unwrap(),
        format!("{}: {why}", file.display())
    );
    assert_eq!(deletion.removed, 5);
    for (dir, left) in [(dir.clone(), "a"), (dir.join("a/b"), "locked")] {
        let entries = fs::read_dir(dir).unwrap().flatten();
        let names: Vec<_> = entries.map(|entry| entry.file_name()).collect();
        assert_eq!(names, [left]);
    }
    assert_eq!(remove_all(&dir).unwrap_err().to_string(), why);

    drop(locked);
    remove_all(&dir).unwrap();
    assert!(!dir.exists());
}
