use std::fs::{File, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::git;

use super::*;
use crate::repository::task_git::fixture::{ALLOW_FILES, Fixture};

/// The worktree has the file `code`, and the submodule `sub` with `file` and another submodule.
fn looked() -> (Fixture, Files) {
    let fixture = Fixture::new();
    let [worktree, index, left] = ["tree", "index", "left"].map(|it| fixture.home.path().join(it));
    let add = ["worktree", "add", "-q", worktree.to_str().unwrap()];
    fixture.repo.git(&add);
    let fill_in = ["submodule", "-q", "update", "--init", "--recursive"];
    git(&worktree, &[&ALLOW_FILES[..], &fill_in].concat());
    fs::write(worktree.join(".gitignore"), "ignored\n").unwrap();
    fs::write(worktree.join("not committed"), "x\n").unwrap();
    let files = Files {
        id: TaskId::new(1).unwrap(),
        repo: fixture.repo.path().join(".git"),
        worktree,
        left_out: Ok(LeftOut::default()),
        index,
        left,
    };
    files.note();
    assert_eq!(files.changed_by_others(), None);
    (fixture, files)
}

impl Files {
    /// As after a step.
    fn note(&self) {
        self.keep(self.now());
    }
}

/// Makes `change`, and looks at what is named for it.
fn assert_named(what: &str, names: &[&str], change: impl Fn(&Path)) {
    let (_fixture, files) = looked();
    change(&files.worktree);
    let expected = (!names.is_empty()).then(|| Origin::Files {
        names: names.iter().map(ToString::to_string).collect(),
        more: 0,
    });
    assert_eq!(files.changed_by_others(), expected, "{what}");
    files.note();
    assert_eq!(files.changed_by_others(), None, "{what}");
}

#[test]
fn a_file_that_somebody_wrote_is_named_if_git_would_take_it() {
    for (path, is_named) in [
        ("code", true),
        ("not committed", true),
        ("dir/new", true),
        ("dir/.env", true),
        ("sub/file", true),
        ("sub/new", true),
        ("sub/inner/file", true),
        ("ignored", false),
        ("sub/out/new", false),
        // The Finder and macOS write these.
        ("dir/.DS_Store", false),
        ("dir/._code", false),
        ("sub/.DS_Store", false),
    ] {
        let names = if is_named { &[path][..] } else { &[] };
        assert_named(path, names, |worktree| {
            let path = worktree.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "y\n").unwrap();
        });
    }
}

#[test]
fn a_change_is_noticed_however_it_was_made() {
    let code = ["code"];
    assert_named("the same text", &[], |worktree| {
        fs::write(worktree.join("code"), "x\n").unwrap();
    });
    assert_named("a deletion", &code, |worktree| {
        fs::remove_file(worktree.join("code")).unwrap();
    });
    assert_named("the time from before", &code, |worktree| {
        let path = worktree.join("code");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, "y\n").unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(before).unwrap();
    });
    assert_named("an edit that the index hides", &code, |worktree| {
        git(worktree, &["update-index", "--assume-unchanged", "code"]);
        fs::write(worktree.join("code"), "y\n").unwrap();
    });
    for (mode, names) in [(0o755, &code[..]), (0o600, &[])] {
        assert_named("rights, of which Git knows only one", names, |worktree| {
            fs::set_permissions(worktree.join("code"), Permissions::from_mode(mode)).unwrap();
        });
    }
    assert_named("a link with the same text", &code, |worktree| {
        fs::remove_file(worktree.join("code")).unwrap();
        symlink("x\n", worktree.join("code")).unwrap();
    });
    assert_named("an emptied submodule", &["sub", "sub/inner"], |worktree| {
        fs::remove_dir_all(worktree.join("sub")).unwrap();
        fs::create_dir(worktree.join("sub")).unwrap();
    });
    assert_named("a merge by hand", &["unfinished merge"], |worktree| {
        let git_dir = git(worktree, &["rev-parse", "--absolute-git-dir"]);
        let head = git(worktree, &["rev-parse", "HEAD"]);
        fs::write(Path::new(&git_dir).join("MERGE_HEAD"), head + "\n").unwrap();
    });
}

#[test]
fn only_some_of_many_files_are_named() {
    let (_fixture, files) = looked();
    for number in 1..=7 {
        fs::write(files.worktree.join(format!("{number}\u{1b}[31m")), "").unwrap();
    }
    let names = [1, 2, 3, 4, 5].map(|number| format!(r"{number}\u{{1b}}[31m"));
    let (names, more) = (names.to_vec(), 2);
    assert_eq!(
        files.changed_by_others(),
        Some(Origin::Files { names, more })
    );
}

#[test]
fn if_nobody_knows_how_the_files_were_the_reason_says_why() {
    let (_fixture, files) = looked();
    let why = |files: &Files| match files.changed_by_others() {
        Some(Origin::Unseen { why }) => why,
        other => panic!("{other:?}"),
    };
    files.keep(Err(Error::other("it took more than 60 seconds")));
    assert_eq!(why(&files), "it took more than 60 seconds");
    fs::write(&files.left, "{").unwrap();
    assert!(why(&files).starts_with("could not read what the files were"));
    fs::remove_file(&files.left).unwrap();
    assert_eq!(why(&files), "nothing says how the last step left them");
    files.note();
    let gone = Files {
        worktree: files.worktree.join("gone"),
        ..files
    };
    assert!(why(&gone).contains("gone"), "{}", why(&gone));
}

/// A change within the same step of the clock of the disk can have the time from before.
#[test]
fn a_file_is_read_again_only_if_it_can_have_changed_since() {
    let (_fixture, files) = looked();
    let mut before = files.now().unwrap();
    let code = before.files.get_mut("code").unwrap().as_mut().unwrap();
    let hash = std::mem::replace(&mut code.hash, "not read".to_owned());
    let changed = code.stat.changed.0;
    for (at, expected) in [(changed + 3, "not read"), (changed + 2, &*hash)] {
        before.at = at;
        let now = files.look(&before).unwrap();
        assert_eq!(now.files["code"].as_ref().unwrap().hash, expected);
    }
    before.at = changed + 3;
    let code = before.files.get_mut("code").unwrap().as_mut().unwrap();
    code.stat.changed.1 += 1;
    let now = files.look(&before).unwrap();
    assert_eq!(now.files["code"].as_ref().unwrap().hash, hash);
}

#[test]
fn only_files_and_links_have_a_content_and_what_cannot_be_looked_at_is_not_gone() {
    let (_fixture, files) = looked();
    let before = files.now().unwrap();
    let see = |name: &str| see(&files.worktree.join(name), &before, name);

    let link = files.worktree.join("link");
    symlink("code", &link).unwrap();
    let to_code = see("link").unwrap().unwrap().hash;
    fs::remove_file(&link).unwrap();
    symlink(".gitignore", &link).unwrap();
    assert_ne!(see("link").unwrap().unwrap().hash, to_code);
    // It can have become one since.
    assert!(hash_of(&link).is_err());

    for name in ["sub", "gone", "code/gone"] {
        assert!(see(name).unwrap().is_none(), "{name}");
    }
    // No system has names that are this long.
    assert!(see(&"n".repeat(300)).is_err());
}
