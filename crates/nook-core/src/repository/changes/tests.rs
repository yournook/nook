use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread::sleep;
use std::time::{Duration, UNIX_EPOCH};

use nook_protocol::event::WorktreePrepared;
use nook_test_support::{TempHome, TestRepo};

use super::{
    Change, Changes, ChangesSoFar, Compared, Content, MAX_FILE, MAX_PATCH, content_of_new,
};
use crate::records::config;
use crate::repository::bases::Bases;
use crate::repository::prepared::made::{self, LeftOut};
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::ignored::Ignored;

fn repo(home: &TempHome) -> TestRepo {
    // Both characters mean something in the variable that names more objects.
    let repo = TestRepo::init(home.path().join("a: \"repo\""));
    repo.set_user();
    repo
}

fn open(home: &TempHome, repo: &TestRepo, bases: Bases, prepared: &[&str]) -> Changes {
    let config = config::Worktree {
        base: None,
        setup: None,
        setup_timeout: Duration::from_secs(1),
        copy: prepared.iter().map(PathBuf::from).collect(),
        shared: Vec::new(),
    };
    open_without(
        home,
        repo,
        bases,
        LeftOut::new(&config, None, Ignored::default()),
    )
}

fn open_without(home: &TempHome, repo: &TestRepo, bases: Bases, left_out: LeftOut) -> Changes {
    let git = TaskGit::open(repo.path(), home.path().join("changes")).unwrap();
    let objects = home.path().join("changes: \"objects\"");
    Changes::open(git, repo.head(), bases, left_out, objects).unwrap()
}

fn now(changes: &mut Changes) -> ChangesSoFar {
    changes.rests_until = None;
    changes.since(None).unwrap().1.unwrap()
}

fn lines(found: &ChangesSoFar) -> Vec<String> {
    let files = found.files.iter().map(|file| {
        let content = match &file.content {
            Content::Lines {
                added,
                deleted,
                patch,
            } => format!("+{added} -{deleted} {:?}", String::from_utf8_lossy(patch)),
            other => format!("{other:?}"),
        };
        format!("{:?} {} {content}", file.change, file.path)
    });
    files.collect()
}

fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(contents(&path));
        } else {
            all.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    all.sort();
    all
}

#[test]
fn each_kind_of_change_since_the_start_is_found_and_the_repository_is_not_touched() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write(".gitignore", "ignored\n");
    for path in [
        "edited",
        "deleted",
        "becomes-link",
        "runs",
        "staged",
        "same",
    ] {
        repo.write(path, "one\ntwo\n");
    }
    repo.write("q\"uote", "one\n");
    repo.write("old-big", "x".repeat(2 * 1024 * 1024));
    repo.commit("base");
    repo.write("edited", "one\ntwo\nthree\n");
    repo.write("left", "left\n");
    repo.write("same-left", "left\n");
    let mut changes = open(&home, &repo, Bases::default(), &[]);
    assert_eq!(now(&mut changes), ChangesSoFar::default());

    repo.write("edited", "one\n2\nthree\n").write("left", "");
    for path in ["deleted", "becomes-link", "old-big"] {
        fs::remove_file(repo.path().join(path)).unwrap();
    }
    symlink("same", repo.path().join("becomes-link")).unwrap();
    let runs = repo.path().join("runs");
    fs::set_permissions(&runs, fs::Permissions::from_mode(0o755)).unwrap();
    repo.write("q\"uote", "two\n").write("ignored", "x\n");
    repo.write("new/file", "a\nb").write("empty", "");
    repo.write("binary", "a\0b")
        .write("huge", "x".repeat(2 * 1024 * 1024));
    repo.write("limit", "x".repeat(usize::try_from(MAX_FILE).unwrap()));
    let _ = TestRepo::init(repo.path().join("nested"));
    symlink("nowhere", repo.path().join("link")).unwrap();
    repo.write("staged", "one\n");
    repo.git(&["add", "staged"]);
    let before = contents(&repo.path().join(".git"));

    let found = now(&mut changes);

    let mut shown = lines(&found);
    for line in &mut shown {
        line.truncate(100);
    }
    let limit = shown
        .iter()
        .position(|line| line.starts_with("Added limit +1 -0 "));
    shown.remove(limit.expect("a file of exactly the limit is shown"));
    assert_eq!(
        shown,
        [
            r#"Deleted becomes-link +0 -2 "@@ -1,2 +0,0 @@\n-one\n-two\n""#,
            r#"Added becomes-link +1 -0 "@@ -0,0 +1 @@\n+same\n\\ No newline at end of file\n""#,
            "Added binary Binary",
            r#"Deleted deleted +0 -2 "@@ -1,2 +0,0 @@\n-one\n-two\n""#,
            r#"Modified edited +1 -1 "@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n""#,
            r#"Added empty +0 -0 """#,
            "Added huge TooLarge { bytes: 2097152 }",
            r#"Modified left +0 -1 "@@ -1 +0,0 @@\n-left\n""#,
            r#"Added link +1 -0 "@@ -0,0 +1,1 @@\n+nowhere\n\\ No newline at end of file\n""#,
            "Added nested/ Repository",
            r#"Added new/file +2 -0 "@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\n""#,
            "Deleted old-big Binary",
            r#"Modified q\"uote +1 -1 "@@ -1 +1 @@\n-one\n+two\n""#,
            r#"Modified runs +0 -0 "old mode 100644\nnew mode 100755\n""#,
            r#"Modified staged +0 -1 "@@ -1,2 +1 @@\n one\n-two\n""#,
        ]
    );
    assert_eq!(found.total, 15, "a file that became a link is one");
    assert_eq!(contents(&repo.path().join(".git")), before);

    fs::remove_dir_all(repo.path().join("nested")).unwrap();
    let before = now(&mut changes);
    repo.commit("all of it");
    let after = now(&mut changes);
    assert_eq!(after.total, before.total);
    let paths = |found: &ChangesSoFar| -> Vec<(String, Change)> {
        let files = found.files.iter();
        files.map(|file| (file.path.clone(), file.change)).collect()
    };
    assert_eq!(paths(&after), paths(&before));
    repo.git(&["checkout", "-q", "HEAD^", "--", "deleted"]);
    assert_eq!(now(&mut changes).total, before.total - 1);
}

#[test]
fn a_tracked_file_that_got_too_large_is_named_with_its_size() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("data", "small\n");
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);

    repo.write("data", "x".repeat(3_000_000));

    let found = now(&mut changes);
    assert_eq!(lines(&found), ["Modified data TooLarge { bytes: 3000000 }"]);
    assert_eq!(found.total, 1);
}

#[test]
fn what_nook_put_in_the_worktree_is_a_change_only_if_the_branch_has_it() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("tracked.env", "one\n");
    repo.commit("base");
    repo.write("copied.env", "secret\n");
    let mut changes = open(
        &home,
        &repo,
        Bases::default(),
        &["copied.env", "tracked.env"],
    );
    assert_eq!(now(&mut changes).total, 0);

    repo.write("copied.env", "more\n")
        .write("tracked.env", "two\n");

    let found = now(&mut changes);
    assert_eq!(found.total, 1);
    assert_eq!(found.files[0].path, "tracked.env");
}

#[test]
fn what_the_setup_made_is_a_change_once_somebody_changes_it() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("code", "x\n").commit("base");
    repo.write("made/edited", "one\n").write("made/same", "x\n");
    let recorded = WorktreePrepared {
        made: Some(made::find(repo.path(), &HashSet::new()).unwrap()),
        ..WorktreePrepared::default()
    };
    let config = config::Worktree {
        base: None,
        setup: None,
        setup_timeout: Duration::from_secs(1),
        copy: Vec::new(),
        shared: Vec::new(),
    };
    let left_out = LeftOut::new(&config, Some(&recorded), Ignored::default());
    let mut changes = open_without(&home, &repo, Bases::default(), left_out);
    assert_eq!(now(&mut changes).total, 0);
    assert_eq!(changes.compare("main").unwrap(), Compared::Untouched);

    repo.write("made/edited", "two\n");

    let found = now(&mut changes);
    assert_eq!(
        lines(&found),
        [r#"Added made/edited +1 -0 "@@ -0,0 +1,1 @@\n+two\n""#]
    );
    assert_eq!(changes.compare("main").unwrap(), Compared::Changed);
}

#[test]
fn of_too_many_changes_only_the_number_is_complete() {
    let home = TempHome::new();
    let repo = repo(&home);
    for number in 0..4 {
        repo.write(format!("tracked-{number}"), "");
    }
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);

    for number in 0..700 {
        repo.write(format!("new-{number:03}"), "x\n");
    }
    let found = now(&mut changes);
    assert_eq!((found.files.len(), found.total), (500, 700));

    for number in 0..4 {
        repo.write(format!("tracked-{number}"), "long line\n".repeat(70_000));
    }
    let found = now(&mut changes);
    assert_eq!((found.files.len(), found.total), (2, 704));
    for file in &found.files {
        let Content::Lines { added, patch, .. } = &file.content else {
            panic!("{:?}", file.path);
        };
        assert_eq!(*added, 70_000);
        assert!(patch.len() < MAX_PATCH);
    }
}

#[test]
fn after_a_merge_of_the_base_branch_the_changes_of_others_do_not_count() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("file", "one\n");
    repo.commit("base");
    repo.git(&["switch", "-q", "-c", "other"]);
    repo.write("theirs", "theirs\n");
    let theirs = repo.commit("by others");
    repo.git(&["switch", "-q", "main"]);
    let mut bases = Bases::default();
    bases.add(Some(theirs));
    let mut changes = open(&home, &repo, bases, &[]);

    repo.write("mine", "mine\n");
    repo.commit("mine");
    repo.git(&["merge", "-q", "--no-edit", "other"]);

    let found = now(&mut changes);
    assert_eq!(found.total, 1);
    assert_eq!(found.files[0].path, "mine");
}

#[test]
fn many_questions_are_one_computation_and_what_is_known_is_left_out() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("file", "one\n");
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);

    let (first, found) = changes.since(None).unwrap();
    assert_eq!((first, found), (1, Some(ChangesSoFar::default())));
    repo.write("file", "two\n");
    for _ in 0..50 {
        assert_eq!(changes.since(Some(1)).unwrap(), (1, None));
    }

    changes.rests_until = None;
    let (second, found) = changes.since(Some(1)).unwrap();
    assert_eq!((second, found.unwrap().total), (2, 1));
    changes.rests_until = None;
    assert_eq!(changes.since(Some(2)).unwrap(), (3, None));
    assert_eq!(changes.since(Some(1)).unwrap().1.unwrap().total, 1);
    assert_eq!(changes.since(None).unwrap().1.unwrap().total, 1);
}

/// With these settings, Git trusts the size and the time of a file.
#[test]
fn an_edit_is_found_whatever_the_time_of_the_file_says() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.git(&["config", "core.trustctime", "false"]);
    repo.git(&["config", "core.checkStat", "minimal"]);
    let write = |text| {
        repo.write("file", text);
        let file = fs::File::options()
            .write(true)
            .open(repo.path().join("file"))
            .unwrap();
        file.set_modified(UNIX_EPOCH).unwrap();
    };
    write("one\n");
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);
    assert_eq!(now(&mut changes).total, 0);

    // Git compares whole seconds.
    sleep(Duration::from_secs(1));
    write("two\n");

    assert_eq!(now(&mut changes).total, 1);
}

#[test]
fn it_is_untouched_until_a_file_or_the_commit_is_another_one() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write(".gitignore", "ignored\n").write("file", "one\n");
    repo.commit("base");
    repo.write("file", "two\n").write("left", "left\n");
    repo.write("copied.env", "secret\n");
    let changes = open(&home, &repo, Bases::default(), &["copied.env"]);
    let is_untouched = || match changes.compare("main").unwrap() {
        Compared::Untouched => true,
        Compared::Changed => false,
        Compared::Unknown => panic!("the files were kept"),
    };
    assert!(is_untouched());

    repo.write("ignored", "x\n").write("copied.env", "more\n");
    assert!(is_untouched());
    repo.write("new", "x\n");
    assert!(!is_untouched());
    repo.delete("new");
    assert!(is_untouched());
    for path in ["file", "left"] {
        let before = fs::read(repo.path().join(path)).unwrap();
        repo.write(path, "edited\n");
        assert!(!is_untouched(), "{path}");
        repo.write(path, before);
        assert!(is_untouched(), "{path}");
    }

    repo.git(&["switch", "-q", "-c", "other"]);
    assert!(!is_untouched());
    repo.git(&["switch", "-q", "main"]);
    assert!(is_untouched());
    repo.git(&["checkout", "-q", "--detach"]);
    assert!(!is_untouched());
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["commit", "-q", "--allow-empty", "-m", "no files"]);
    assert!(!is_untouched());
}

#[test]
fn with_a_submodule_it_is_never_known_to_be_untouched() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("file", "one\n");
    let nested = TestRepo::init(repo.path().join("nested"));
    nested.set_user();
    nested.write("file", "one\n").commit("nested");
    repo.commit("base");

    let changes = open(&home, &repo, Bases::default(), &[]);

    assert_eq!(changes.compare("main").unwrap(), Compared::Unknown);
    repo.write("new", "x\n");
    assert_eq!(changes.compare("main").unwrap(), Compared::Changed);
}

#[test]
fn what_differs_from_the_commit_is_no_change_if_the_files_could_not_be_kept() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("file", "one\n").commit("base");
    fs::write(home.path().join("changes: \"objects\""), "").unwrap();
    let changes = open(&home, &repo, Bases::default(), &[]);
    assert_eq!(changes.compare("main").unwrap(), Compared::Untouched);
    repo.write("file", "two\n");
    assert_eq!(changes.compare("main").unwrap(), Compared::Unknown);
}

#[test]
fn a_failure_is_told_until_it_is_over() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("file", "one\n");
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);
    now(&mut changes);

    let head = repo.path().join(".git/HEAD");
    let away = head.with_extension("away");
    fs::rename(&head, &away).unwrap();
    changes.rests_until = None;
    for _ in 0..2 {
        let failure = changes.since(Some(1));
        let message = failure.unwrap_err().to_string();
        assert!(
            message.starts_with("could not read the changes: git "),
            "{message}"
        );
    }

    fs::rename(&away, &head).unwrap();
    changes.rests_until = None;
    let (_, found) = changes.since(Some(1)).unwrap();
    assert_eq!(found, Some(ChangesSoFar::default()));
}

#[test]
fn the_files_from_the_start_are_deleted_at_the_end() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("file", "one\n");
    repo.commit("base");
    let count = || fs::read_dir(home.path()).unwrap().count();
    let before = count();

    let mut changes = open(&home, &repo, Bases::default(), &[]);
    now(&mut changes);
    assert_eq!(count(), before + 2);
    drop(changes);

    assert_eq!(count(), before);
}

#[test]
fn a_tracked_file_of_exactly_the_limit_is_shown() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("data", "small\n");
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);

    repo.write("data", "x".repeat(usize::try_from(MAX_FILE).unwrap()));

    let found = now(&mut changes);
    assert_eq!(found.files.len(), 1);
    let content = &found.files[0].content;
    assert!(
        matches!(content, Content::Lines { added: 1, .. }),
        "{}",
        &format!("{content:?}")[..40]
    );
}

#[test]
fn the_last_file_is_left_out_only_if_the_patch_is_longer_than_the_limit() {
    let home = TempHome::new();
    let repo = repo(&home);
    let names = ["a", "b", "c", "d", "e"];
    for name in names {
        repo.write(name, "");
    }
    repo.commit("base");
    let mut changes = open(&home, &repo, Bases::default(), &[]);
    for name in &names[..4] {
        repo.write(name, format!("{}\n", "x".repeat(500_000)));
    }
    repo.write("e", "x\n");
    let length = |changes: &Changes| {
        let names = names.as_slice();
        let patch = changes
            .git
            .patch_of_tracked(&changes.start, names, MAX_FILE, usize::MAX);
        patch.unwrap().len()
    };
    now(&mut changes);
    let missing = MAX_PATCH - length(&changes);

    repo.write("e", format!("{}\n", "x".repeat(1 + missing)));
    let found = now(&mut changes);
    assert_eq!(length(&changes), MAX_PATCH);
    assert_eq!((found.files.len(), found.total), (5, 5));

    repo.write("e", format!("{}\n", "x".repeat(2 + missing)));
    let found = now(&mut changes);
    assert_eq!((found.files.len(), found.total), (4, 5));
}

#[test]
fn a_new_file_is_left_out_only_if_it_is_gone_and_nothing_waits_for_a_writer() {
    let home = TempHome::new();
    let dir = home.path();
    fs::write(dir.join("file"), "x\n").unwrap();
    symlink("loop", dir.join("loop")).unwrap();
    for gone in ["none", "file/below"] {
        assert_eq!(content_of_new(dir, gone), None, "{gone}");
    }
    let unreadable = Some(Content::Unreadable);
    assert_eq!(content_of_new(dir, "loop/below"), unreadable);

    let made = crate::system::spawn::output(Command::new("mkfifo").arg(dir.join("fifo"))).unwrap();
    assert!(made.status.success());
    let (sender, receiver) = mpsc::channel();
    let worktree = dir.to_path_buf();
    std::thread::spawn(move || sender.send(content_of_new(&worktree, "fifo")));
    let found = receiver.recv_timeout(Duration::from_secs(60));
    assert_eq!(found.expect("it does not wait"), unreadable);
}
