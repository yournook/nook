use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TempHome;

use super::*;

/// The directory `7` for the temporary files of a task, in a home of its own.
struct Own(TempHome);

impl Own {
    fn new() -> Self {
        let own = Self(TempHome::new());
        fs::create_dir(own.path("7")).unwrap();
        own
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }

    /// Makes a file with everything above it.
    fn write(&self, path: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }

    fn has(&self, path: &str) -> bool {
        fs::symlink_metadata(self.path(path)).is_ok()
    }

    fn trash(&self) -> Trash {
        Trash::new(&self.path("7")).unwrap()
    }

    fn is_left(&self) -> bool {
        Trash::is_left(&self.path("7"))
    }

    fn kept(&self) -> Vec<PathBuf> {
        all_kept(&self.path("7"))
    }

    /// Moves the directory `name`, with a file in it, to `trash`.
    fn take(&self, trash: &mut Trash, name: &str) -> String {
        self.write(&format!("{name}/file"));
        let from = open(self.0.path(), NO_LINK, Mode::empty()).unwrap();
        trash.take(&from, OsStr::new(name)).unwrap()
    }
}

/// As a daemon leaves it that is killed.
#[test]
fn the_next_one_deletes_what_is_cleared_and_keeps_the_rest_for_good() {
    let own = Own::new();
    own.write("7/.nook-reclaimed-a/0.cleared/file");
    own.write("7/.nook-reclaimed-a/1/file");
    own.write("7/.nook-reclaimed-b/0/again");
    own.write("7/other");
    assert!(own.is_left());
    let read_only = fs::Permissions::from_mode(0o500);
    fs::set_permissions(own.path("7/.nook-reclaimed-b/0"), read_only).unwrap();

    own.trash().delete().unwrap();

    assert!(!own.is_left() && own.has("7/other"));
    assert_eq!(own.kept(), [own.path("7.kept/1"), own.path("7.kept/2")]);
    let files = ["1/file", "2/file", "1/again", "2/again"];
    let files = files.map(|file| own.has(&format!("7.kept/{file}")));
    assert_eq!(files.iter().filter(|&&has| has).count(), 2, "{files:?}");
    own.trash().delete().unwrap();
    assert_eq!(own.kept().len(), 2);
}

#[test]
fn a_removal_deletes_only_what_it_has_cleared() {
    let own = Own::new();
    let mut trash = own.trash();
    let [cleared, needed] = ["out", "deps"].map(|name| own.take(&mut trash, name));
    assert!(!own.has("out") && !own.has("deps"));
    trash.clear(&cleared).unwrap();
    assert!(trash.open(&needed).is_ok());
    assert_eq!(trash.open(&cleared).unwrap_err(), Errno::NOENT);

    // Another one can have the lock by now, so this one does not move the rest.
    let place = trash.path.join(needed);
    trash.delete().unwrap();
    let of_it = fs::read_dir(place.parent().unwrap()).unwrap();
    assert_eq!(of_it.count(), 1, "the other is gone");
    assert!(own.is_left() && place.join("file").exists());
    assert_eq!(own.kept(), Vec::<PathBuf>::new());

    own.trash().delete().unwrap();
    assert!(!own.is_left() && own.has("7.kept/1/file"));
}

#[test]
fn a_removal_that_cannot_look_into_its_trash_says_so() {
    let own = Own::new();
    let trash = own.trash();
    let path = trash.path.clone();
    fs::remove_dir(&path).unwrap();
    fs::write(&path, "x").unwrap();
    let error = trash.delete().unwrap_err().to_string();
    let expected = format!("could not delete {}", path.display());
    assert!(error.starts_with(&expected), "{error}");
    assert!(path.exists());
}

#[test]
fn what_cannot_be_moved_to_where_it_stays_is_not_deleted_either() {
    let own = Own::new();
    own.write("7.kept");
    let mut trash = own.trash();
    let [cleared, needed] = ["out", "deps"].map(|name| own.take(&mut trash, name));
    trash.clear(&cleared).unwrap();
    let stuck = || all_stuck(&own.path("7"));
    assert_eq!(stuck(), Vec::<PathBuf>::new(), "nobody has decided yet");
    let (place, log) = crate::system::logging::logged(|| trash.keep(&needed));
    assert!(place.join("file").exists(), "{place:?}");
    let says = format!("could not move {} to where it stays", place.display());
    assert!(log.contains(&says), "{log}");
    assert_eq!(stuck(), [&*place]);
    // Nobody decided about this one either.
    own.write("7/.nook-reclaimed-z/5/file");

    trash.delete().unwrap();
    // The next one can still be used.
    own.trash().delete().unwrap();

    assert!(place.join("file").exists());
    assert!(own.is_left());
    let other = own.path("7/.nook-reclaimed-z/5.stuck");
    assert_eq!(stuck(), [&*place, &*other]);
    let trash = place.parent().unwrap();
    assert_eq!(fs::read_dir(trash).unwrap().count(), 1, "the other is gone");

    fs::remove_file(own.path("7.kept")).unwrap();
    own.trash().delete().unwrap();
    assert!(!own.is_left() && own.has("7.kept/1/file") && own.has("7.kept/2/file"));
    assert_eq!(stuck(), Vec::<PathBuf>::new());
}

/// A program of the task can write in the directory.
#[test]
fn what_only_has_the_name_of_a_trash_is_none() {
    let own = Own::new();
    own.write("mine/0/file");
    own.write("mine/1.cleared/file");
    own.write("7/.nook-reclaimed-file");
    symlink(own.path("mine"), own.path("7/.nook-reclaimed-link")).unwrap();
    own.write("7/other/0/file");
    assert!(!own.is_left());

    own.trash().delete().unwrap();

    assert!(own.has("mine/0/file") && own.has("mine/1.cleared/file"));
    assert!(own.has("7/other/0/file"));
    assert_eq!(own.kept(), Vec::<PathBuf>::new());
}

#[test]
fn a_new_one_takes_a_name_that_is_free() {
    let own = Own::new();
    let first = own.trash();
    let (_, number) = first.path.to_str().unwrap().rsplit_once('-').unwrap();
    let number: u64 = number.parse().unwrap();
    for number in number + 1..number + 50 {
        own.write(&format!("7/{TRASH}-{number}"));
    }
    assert!(own.trash().path.is_dir());
    let nowhere = Trash::new(&own.path("none")).unwrap_err().to_string();
    assert!(
        nowhere.contains("could not prepare a directory in"),
        "{nowhere}"
    );
}

/// Whoever made it does not hold the lock any more while it deletes.
#[test]
fn one_that_is_gone_meanwhile_is_not_stuck() {
    let own = Own::new();
    let parent = open(own.path("7"), NO_LINK, Mode::empty()).unwrap();
    let empty = |name: &CStr| {
        let path = own.path("7").join(name.to_str().unwrap());
        let mut deletion = Deletion::default();
        empty(&parent, name, &path, |_, _| Ok(true), &mut deletion)
    };
    assert_eq!(empty(c".nook-reclaimed-0"), Ok(()));
    own.write("7/file");
    empty(c"file").unwrap_err();
}

#[test]
fn a_person_finds_what_is_kept_until_it_is_gone() {
    let own = Own::new();
    assert_eq!(own.kept(), Vec::<PathBuf>::new());
    for name in ["10", "2", ".DS_Store"] {
        own.write(&format!("7.kept/{name}/file"));
    }
    assert_eq!(own.kept(), [own.path("7.kept/2"), own.path("7.kept/10")]);
    fs::remove_dir_all(own.path("7.kept/2")).unwrap();
    assert_eq!(own.kept(), [own.path("7.kept/10")]);

    // Nobody can tell what is there.
    fs::remove_dir_all(own.path("7.kept")).unwrap();
    own.write("7.kept");
    assert_eq!(own.kept(), [own.path("7.kept")]);
}

#[test]
fn what_could_not_be_deleted_is_an_error() {
    let mut deletion = Deletion::default();
    fail_if_left(&deletion).unwrap();
    deletion.keep(Path::new("/t/file"), Errno::PERM);
    let error = fail_if_left(&deletion).unwrap_err().to_string();
    assert!(error.starts_with("could not delete /t/file: "), "{error}");
}
