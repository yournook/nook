use std::fs::{File, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::git;

use super::*;
use crate::repository::task_git::fixture::{ALLOW_FILES, Fixture};

const FILL_IN: [&str; 5] = ["submodule", "-q", "update", "--init", "--recursive"];

/// The worktree has the file `code`, and the submodule `sub` with `file` and another submodule.
fn looked() -> (Fixture, Files) {
    let fixture = Fixture::new();
    let [worktree, index, left] = ["tree", "index", "left"].map(|it| fixture.home.path().join(it));
    let add = ["worktree", "add", "-q", worktree.to_str().unwrap()];
    fixture.repo.git(&add);
    git(&worktree, &[&ALLOW_FILES[..], &FILL_IN].concat());
    fs::write(worktree.join(".gitignore"), "ignored\n").unwrap();
    fs::write(worktree.join("not committed"), "x\n").unwrap();
    let files = Files {
        id: TaskId::new(1).unwrap(),
        repo: fixture.repo.path().join(".git"),
        worktree,
        left_out: LeftOut::default(),
        index,
        left,
        in_gates: false,
        patience: PATIENCE,
    };
    files.note();
    assert_eq!(files.changed_by_others(), []);
    (fixture, files)
}

impl Files {
    /// As after a step.
    fn note(&self) {
        self.keep(self.now());
    }
}

fn named(names: &[&str]) -> Vec<Origin> {
    let names: Vec<_> = names.iter().map(ToString::to_string).collect();
    let more = 0;
    let files = (!names.is_empty()).then_some(Origin::Files { names, more });
    files.into_iter().collect()
}

fn commit_by(hash: String) -> Origin {
    let by = CommitBy::Unknown;
    Origin::Commit { hash, by }
}

/// Commits everything, also if that is nothing, and returns the commit.
fn commit(worktree: &Path) -> String {
    git(worktree, &["add", "--all"]);
    git(
        worktree,
        &["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "x"],
    );
    git(worktree, &["rev-parse", "HEAD"])
}

/// Makes `change`, and looks at what is named for it.
fn assert_named(what: &str, names: &[&str], change: impl Fn(&Path)) {
    let (_fixture, files) = looked();
    change(&files.worktree);
    assert_eq!(files.changed_by_others(), named(names), "{what}");
    files.note();
    assert_eq!(files.changed_by_others(), [], "{what}");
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
    // The repository around it says the same of both.
    for submodule in ["sub", "sub/inner"] {
        assert_named("a commit in a submodule", &[submodule], |worktree| {
            commit(&worktree.join(submodule));
        });
    }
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
    assert_eq!(files.changed_by_others(), [Origin::Files { names, more }]);
}

#[test]
fn if_nobody_knows_how_the_files_were_the_reason_says_why() {
    let (_fixture, files) = looked();
    let why = |files: &Files| match &files.changed_by_others()[..] {
        [Origin::Unseen { why }] => why.clone(),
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
        let now = files.look(&files.open().unwrap(), &before).unwrap();
        assert_eq!(now.files["code"].as_ref().unwrap().hash, expected);
    }
    before.at = changed + 3;
    let code = before.files.get_mut("code").unwrap().as_mut().unwrap();
    code.stat.changed.1 += 1;
    let now = files.look(&files.open().unwrap(), &before).unwrap();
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

#[test]
fn a_commit_is_named_with_only_those_files_that_are_not_in_it() {
    let (_fixture, files) = looked();
    let tree = &files.worktree;
    fs::write(tree.join("code"), "by hand\n").unwrap();
    fs::remove_file(tree.join("not committed")).unwrap();
    let hash = commit(tree);
    assert_eq!(files.changed_by_others(), [commit_by(hash.clone())]);

    for name in ["code", "new", "sub/file"] {
        fs::write(tree.join(name), "later\n").unwrap();
    }
    let others = [
        commit_by(hash),
        named(&["code", "new", "sub/file"]).remove(0),
    ];
    assert_eq!(files.changed_by_others(), others);
}

/// Nobody can tell whether the gate wrote it. What the agent writes later is from the agent.
#[test]
fn what_changed_while_a_gate_ran_counts_only_if_it_gets_into_a_commit() {
    let (_fixture, mut files) = looked();
    let write = |name: &str, text: &str| fs::write(files.worktree.join(name), text).unwrap();
    for name in ["code", "a", "b", "ignored later", "sub/file"] {
        write(name, "in a gate\n");
    }
    fs::remove_file(files.worktree.join("not committed")).unwrap();
    files.in_gates = true;
    files.note();
    assert_eq!(files.changed_by_others(), []);
    let all = ["a", "b", "code", "ignored later", "not committed"];
    let Origin::Files { names, more: 1 } = files.in_commit_by_others().remove(0) else {
        panic!("there are six");
    };
    assert_eq!(names, all);

    files.in_gates = false;
    write("a", "by the agent\n");
    write(".gitignore", "ignored*\n");
    files.note();
    let left = ["b", "code", "not committed", "sub/file"];
    assert_eq!(files.in_commit_by_others(), named(&left));
    assert_eq!(files.changed_by_others(), []);

    files.accept();
    assert_eq!(files.in_commit_by_others(), []);
}

#[test]
fn what_nook_does_itself_is_not_from_somebody_else() {
    let (_fixture, mut files) = looked();
    files.in_gates = true;
    fs::write(files.worktree.join("code"), "in a gate\n").unwrap();
    files.note();
    assert_ne!(files.in_commit_by_others(), []);
    let of_agent = commit(&files.worktree);
    assert_eq!(files.follow(&of_agent), []);
    assert_eq!(files.in_commit_by_others(), []);

    // A move writes files, and takes some away.
    fs::write(files.worktree.join("code"), "merged\n").unwrap();
    fs::remove_file(files.worktree.join("not committed")).unwrap();
    commit(&files.worktree.join("sub"));
    fs::create_dir(files.worktree.join("dir")).unwrap();
    fs::write(files.worktree.join("dir/new"), "merged\n").unwrap();
    let merged = commit(&files.worktree);
    git(&files.worktree, &["reset", "-q", "--hard", &of_agent]);
    git(&files.worktree, &[&ALLOW_FILES[..], &FILL_IN].concat());
    files.note();
    git(&files.worktree, &["reset", "-q", "--hard", &merged]);
    git(&files.worktree, &[&ALLOW_FILES[..], &FILL_IN].concat());
    assert_eq!(files.follow(&merged), []);
    assert_eq!(files.changed_by_others(), []);
}

/// Whatever it is, it is not kept, so the next comparison would find it too.
#[test]
fn what_somebody_does_while_nook_works_is_named() {
    type Change = fn(&Path);
    let cases: [(&str, &[&str], Change); 5] = [
        ("a file that Nook left alone", &["kept"], |tree| {
            fs::write(tree.join("kept"), "by hand\n").unwrap();
        }),
        ("a file that Nook wrote", &["code"], |tree| {
            fs::write(tree.join("code"), "by hand\n").unwrap();
        }),
        ("a file that Nook removed", &["not committed"], |tree| {
            fs::write(tree.join("not committed"), "by hand\n").unwrap();
        }),
        ("a file in a submodule", &["sub/file"], |tree| {
            fs::write(tree.join("sub/file"), "by hand\n").unwrap();
        }),
        ("a merge", &["unfinished merge"], |tree| {
            let git_dir = git(tree, &["rev-parse", "--absolute-git-dir"]);
            let head = git(tree, &["rev-parse", "HEAD"]);
            fs::write(Path::new(&git_dir).join("MERGE_HEAD"), head + "\n").unwrap();
        }),
    ];
    for (what, names, change) in cases {
        let (_fixture, files) = looked();
        fs::write(files.worktree.join("kept"), "x\n").unwrap();
        let start = commit(&files.worktree);
        files.note();
        fs::write(files.worktree.join("code"), "by nook\n").unwrap();
        fs::remove_file(files.worktree.join("not committed")).unwrap();
        let made = commit(&files.worktree);
        assert_ne!(made, start);
        change(&files.worktree);
        assert_eq!(files.follow(&made), named(names), "{what}");
        assert_eq!(files.left().unwrap().head, start, "{what}");
    }

    let (_fixture, files) = looked();
    let made = commit(&files.worktree);
    let later = commit(&files.worktree);
    assert_eq!(files.follow(&made), [commit_by(later)]);
}

#[test]
fn a_disk_that_does_not_answer_keeps_no_task_waiting() {
    let (_fixture, files) = looked();
    let hangs = Files {
        patience: Duration::ZERO,
        ..files
    };
    let why = "reading the files took more than 0ns".to_owned();
    assert_eq!(hangs.changed_by_others(), [Origin::Unseen { why }]);
}
