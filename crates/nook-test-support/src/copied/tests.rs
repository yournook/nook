use std::cell::Cell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;

use super::{DATABASE, replace};
use crate::{TempHome, TestRepo, git};

/// A name that no earlier run of the same binary has used, because homes are kept.
fn anew() -> String {
    TempHome::new().path().display().to_string()
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_copy_has_everything_of_the_original_and_names_its_own_home() {
    let fill = || {
        let home = TempHome::new();
        let path = home.path();
        fs::create_dir(path.join("private")).unwrap();
        fs::write(
            path.join("private/both"),
            format!("{0} and {0}/x", path.display()),
        )
        .unwrap();
        fs::write(path.join("private/bytes"), b"\xff\0").unwrap();
        fs::write(path.join("run"), "#!/bin/sh\n").unwrap();
        set_mode(&path.join("run"), 0o755);
        symlink(path.join("run"), path.join("link")).unwrap();
        symlink("nowhere", path.join("dangling")).unwrap();
        let database = [DATABASE, path.to_str().unwrap().as_bytes()].concat();
        fs::write(path.join("nook.db"), database).unwrap();
        set_mode(&path.join("private/bytes"), 0o400);
        set_mode(&path.join("private"), 0o700);
        home
    };
    let new = anew();
    let begins = [&*new];
    let copies = [(); 2].map(|()| TempHome::copy_of(&begins, fill));

    let [first, second] = copies.each_ref().map(|(home, _)| home.path());
    assert_ne!(first, second);
    for (home, original) in &copies {
        let (path, was) = (home.path(), original.path.to_str().unwrap());
        assert_ne!(path, original.path);
        let read = |name: &str| fs::read(path.join(name)).unwrap();
        let own = path.display();
        assert_eq!(
            read("private/both"),
            format!("{own} and {own}/x").as_bytes()
        );
        assert_eq!(read("private/bytes"), b"\xff\0");
        assert_eq!(fs::read_link(path.join("link")).unwrap(), path.join("run"));
        let dangling = fs::read_link(path.join("dangling")).unwrap();
        assert_eq!(dangling, Path::new("nowhere"));
        assert_eq!(read("nook.db"), [DATABASE, was.as_bytes()].concat());
        let modes = ["private", "private/bytes", "run"].map(|name| mode(&path.join(name)));
        assert_eq!(modes, [0o700, 0o400, 0o755]);
    }
    assert_eq!(copies[0].1.path, copies[1].1.path, "it was filled once");
}

/// Also for a command that does not refresh the index itself.
#[test]
fn git_sees_in_each_copied_repository_what_it_saw_in_the_original() {
    let new = anew();
    let (home, original) = TempHome::copy_of(&[&*new], || {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("same", "x\n").write("changed", "x\n");
        repo.commit("two files");
        let worktree = home.path().join("below/worktree");
        repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
        for dir in [repo.path(), &worktree] {
            fs::write(dir.join("changed"), "y\n").unwrap();
        }
        // It has no index that Git could look at.
        let deleted = home.path().join("deleted");
        fs::create_dir(&deleted).unwrap();
        fs::write(deleted.join(".git"), "gitdir: ../nowhere\n").unwrap();
        home
    });

    let repo = TestRepo::at(home.path().join("repo"));
    for dir in [repo.path().to_owned(), home.path().join("below/worktree")] {
        let changed = git(&dir, &["diff-files", "--name-only"]);
        assert_eq!(changed, "changed", "{}", dir.display());
    }
    let list = repo.git(&["worktree", "list"]);
    assert_eq!(list.matches(home.path().to_str().unwrap()).count(), 2);
    assert!(!list.contains(original.path.to_str().unwrap()), "{list}");
}

/// As if Nook had written the index without the times of the files.
#[test]
fn a_home_with_an_index_that_is_out_of_date_is_refused() {
    for place in ["repo", "repo/sub", "below/worktree"] {
        let new = anew();
        let failed = catch_unwind(AssertUnwindSafe(|| {
            TempHome::copy_of(&[&*new], || {
                let home = TempHome::new();
                let library = TestRepo::init(home.path().join("library"));
                library.write("same", "x\n").commit("a library");
                let repo = TestRepo::init(home.path().join("repo"));
                repo.write("same", "x\n").write("changed", "x\n");
                let allow = ["-c", "protocol.file.allow=always"];
                let add = ["submodule", "--quiet", "add", "../library", "sub"];
                repo.git(&[&allow[..], &add].concat());
                repo.commit("two files and a submodule");
                let worktree = home.path().join("below/worktree");
                repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
                // A change alone would be no reason.
                fs::write(worktree.join("changed"), "y\n").unwrap();
                git(&home.path().join(place), &["read-tree", "HEAD"]);
                home
            })
        }));
        let said = failed.unwrap_err();
        let said = said.downcast_ref::<String>().unwrap();
        assert!(
            said.contains(&format!("/{place} is out of date")),
            "{place}: {said}"
        );
        assert!(said.contains("same"), "{place}: {said}");
    }
}

#[test]
fn a_home_is_filled_once_for_all_that_begin_the_same_and_no_copy_changes_another() {
    let new = anew();
    let filled = Cell::new(0);
    let begin = |begins: &[&str]| {
        let (home, _) = TempHome::copy_of(begins, || {
            filled.set(filled.get() + 1);
            let home = TempHome::new();
            fs::write(home.path().join("file"), begins.concat()).unwrap();
            home
        });
        home
    };
    let read = |home: &TempHome| fs::read_to_string(home.path().join("file")).unwrap();

    let first = begin(&[&new, "a"]);
    fs::write(first.path().join("file"), "changed").unwrap();
    let second = begin(&[&new, "a"]);
    let together = format!("{new}a");
    assert_eq!((filled.get(), &read(&second)), (1, &together));

    // The parts are not only put together.
    begin(&[&new, "b"]);
    begin(&[&together]);
    assert_eq!(filled.get(), 3);
}

#[test]
fn nothing_is_kept_of_a_home_that_could_not_be_filled() {
    let new = anew();
    let begins = [&*new];
    let failed = catch_unwind(AssertUnwindSafe(|| {
        TempHome::copy_of(&begins, || panic!("the task did not pass"))
    }));
    let said = failed.unwrap_err();
    assert_eq!(said.downcast_ref(), Some(&"the task did not pass"));

    let (home, _) = TempHome::copy_of(&begins, || {
        let home = TempHome::new();
        fs::write(home.path().join("file"), "whole").unwrap();
        home
    });
    let file = fs::read_to_string(home.path().join("file")).unwrap();
    assert_eq!(file, "whole");
}

/// To read a pipe would wait for ever.
#[test]
fn what_is_no_file_is_refused_by_name() {
    let new = anew();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        TempHome::copy_of(&[&*new], || {
            let home = TempHome::new();
            UnixListener::bind(home.path().join("socket")).unwrap();
            home
        })
    }));
    let said = failed.unwrap_err();
    let said = said.downcast_ref::<String>().unwrap();
    assert!(said.ends_with("/socket cannot be copied"), "{said}");
}

#[test]
fn a_copy_knows_how_old_its_original_is_and_its_files_are_new() {
    let new = anew();
    let begins = [&*new];
    let fill = || {
        let home = TempHome::new();
        fs::write(home.path().join("file"), "").unwrap();
        home
    };
    let (_, original) = TempHome::copy_of(&begins, fill);
    // As if that had been a day ago.
    let kept = super::once(&name_of(&begins), |_| unreachable!("it is there"));
    let filled = kept.join("filled");
    let at: u64 = fs::read_to_string(&filled).unwrap().parse().unwrap();
    let day = 24 * 60 * 60 * 1000;
    fs::write(&filled, (at - day).to_string()).unwrap();
    let old = fs::File::open(kept.join("files/file")).unwrap();
    let modified = old.metadata().unwrap().modified().unwrap();
    old.set_modified(modified - Duration::from_millis(day))
        .unwrap();

    let (home, older) = TempHome::copy_of(&begins, fill);

    let aged = older.age.checked_sub(original.age).unwrap();
    assert!(aged >= Duration::from_millis(day), "{aged:?}");
    let copied = fs::metadata(home.path().join("file")).unwrap();
    assert!(copied.modified().unwrap() >= modified);

    // The clock was set back.
    fs::write(&filled, (at + day).to_string()).unwrap();
    let (_, future) = TempHome::copy_of(&begins, fill);
    assert_eq!(future.age, Duration::ZERO);
}

fn name_of(begins: &[&str]) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    begins.hash(&mut hasher);
    format!("home-{:016x}", hasher.finish())
}

#[test]
fn a_path_is_replaced_wherever_it_is() {
    let replaced = |text: &str| {
        let text = replace(text.as_bytes(), b"/tmp/nka", b"/tmp/longer");
        String::from_utf8(text).unwrap()
    };
    for (text, expected) in [
        ("", ""),
        ("/tmp/nk", "/tmp/nk"),
        ("/tmp/nka", "/tmp/longer"),
        ("a /tmp/nka/b", "a /tmp/longer/b"),
        ("/tmp/nka/tmp/nka.", "/tmp/longer/tmp/longer."),
    ] {
        assert_eq!(replaced(text), expected, "{text}");
    }
}
