use std::io::{self, Read as _};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};

use super::{CUT, LIMIT, commit_patch, file_patch, list, list_up_to};
use crate::Error;
use crate::repository::git::Printed;

fn repo(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    repo
}

fn read(patch: Result<Printed, Error>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    patch.unwrap().read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn text(patch: Result<Printed, Error>) -> String {
    String::from_utf8(read(patch).unwrap()).expect("the patch is UTF-8")
}

#[test]
fn the_commits_are_those_of_the_task_and_a_merge_is_one() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.git(&["switch", "-q", "-c", "task"]);
    repo.write("a.txt", "one\ntwo\n");
    let first = repo.commit("first\n\n- with a body");
    repo.git(&["switch", "-q", "main"]);
    repo.write("main.txt", "main\n");
    repo.commit("on main");
    repo.git(&["switch", "-q", "task"]);
    repo.git(&["merge", "-q", "-m", "merge main", "main"]);
    let merge = repo.head();
    repo.write("c.txt", "three\n");
    let last = repo.commit("last");

    let commits = list(repo.path(), &base, &last).unwrap();

    let found: Vec<_> = commits
        .iter()
        .map(|commit| (&*commit.hash, &*commit.message))
        .collect();
    assert_eq!(
        found,
        [
            (&*first, "first\n\n- with a body"),
            (&*merge, "merge main"),
            (&*last, "last"),
        ]
    );
    let merged = text(commit_patch(repo.path(), &base, &merge));
    assert!(merged.starts_with("1\t0\tmain.txt\n\n"), "{merged}");
    assert!(merged.contains("\n+main"), "{merged}");
    assert!(!merged.contains("a.txt"), "{merged}");
    assert_eq!(list(repo.path(), &base, &base).unwrap(), []);
}

#[test]
fn a_patch_of_a_file_has_only_that_file_whatever_its_name_and_the_settings_say() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("[ab].txt", "one\n").write("a.txt", "one\n");
    repo.write("検索 1.txt", "one\n");
    let base = repo.commit("base");
    repo.git(&["config", "diff.noprefix", "true"]);
    repo.git(&["config", "diff.external", "false"]);
    // The agent says that its files are binary.
    repo.write(".gitattributes", "* -diff\n");
    repo.write("[ab].txt", "two\n").write("a.txt", "two\n");
    repo.write("検索 1.txt", "two\n");
    let commit = repo.commit("change");

    for path in ["[ab].txt", "検索 1.txt"] {
        let patch = text(file_patch(repo.path(), &base, &commit, path));
        assert!(patch.contains("\n-one\n+two\n"), "{patch}");
        assert_eq!(patch.matches("diff --git").count(), 1, "{patch}");
        let header = format!("diff --git a/{path} b/{path}\n");
        assert!(patch.starts_with(&header), "{patch}");
    }
}

#[test]
fn the_first_commit_of_a_history_of_its_own_is_shown_whole() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.git(&["switch", "-q", "--orphan", "other"]);
    repo.write("b.txt", "two\n");
    let root = repo.commit("a new start");

    let patch = text(commit_patch(repo.path(), &base, &root));

    assert!(patch.contains("new file mode"), "{patch}");
    assert!(patch.contains("\n+two"), "{patch}");
}

#[test]
fn a_patch_over_the_limit_is_cut_and_says_so() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a.txt", "");
    let base = repo.commit("base");
    repo.write("a.txt", "x".repeat(LIMIT + 10));
    let commit = repo.commit("huge");

    let patch = read(file_patch(repo.path(), &base, &commit, "a.txt")).unwrap();

    assert_eq!(patch.len(), LIMIT + CUT.len());
    assert!(patch.ends_with(CUT.as_bytes()));
}

/// Git warns about each of these lines, which is more than fits into a pipe.
#[test]
fn a_patch_is_read_although_many_lines_of_the_attributes_are_wrong() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write(".gitattributes", "*.txt no!name\n".repeat(5000));
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.write("a.txt", "two\n");
    let commit = repo.commit("change");
    let dir = repo.path().to_owned();
    let (sender, read) = mpsc::channel();
    // On a thread, because a git that waits for its reader never ends.
    thread::spawn(move || sender.send(text(file_patch(&dir, &base, &commit, "a.txt"))));

    // Long enough for every machine. A test that passes does not wait for it.
    let patch = read.recv_timeout(Duration::from_secs(60)).unwrap();

    assert!(patch.ends_with("\n-one\n+two\n"), "{patch}");
}

#[test]
fn messages_that_are_too_long_are_an_error_and_not_a_shorter_list() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    repo.write("a.txt", "two\n");
    let commit = repo.commit("a message");
    let length = commit.len() + "\na message\n\0".len();
    let list = |limit| list_up_to(limit, repo.path(), &base, &commit);

    assert_eq!(list(length).unwrap().len(), 1);
    let error = list(length - 1).unwrap_err().to_string();
    assert!(error.contains("too long"), "{error}");
}

#[test]
fn an_unknown_commit_is_an_error() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a.txt", "one\n");
    let base = repo.commit("base");
    let unknown = "0123456789012345678901234567890123456789";

    assert!(list(repo.path(), &base, unknown).is_err());
    for patch in [
        commit_patch(repo.path(), &base, unknown),
        file_patch(repo.path(), &base, unknown, "a.txt"),
    ] {
        let error = read(patch).unwrap_err().to_string();
        assert!(error.contains(unknown), "{error}");
    }
}
