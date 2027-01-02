use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use nook_test_support::{APPLE_DOUBLE, TempHome, TestRepo};

use super::{check_nothing_only_staged, left_commit};
use crate::repository::prepared::made::LeftOut;
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::sparse::staged::Expected;

struct Fixture {
    repo: TestRepo,
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "one\n").write(".gitignore", "ignored\n");
        repo.commit("one");
        Self { repo, home }
    }

    fn git(&self) -> TaskGit {
        TaskGit::open(self.repo.path(), self.home.path().join("index")).unwrap()
    }

    fn only_staged(&self, ours: &[&str]) -> Option<String> {
        let ours: HashSet<PathBuf> = ours.iter().map(PathBuf::from).collect();
        let (expected, left_out) = (Expected::default(), LeftOut::default());
        let checked = check_nothing_only_staged(&self.git(), &expected, &left_out, &ours);
        checked.err().map(|error| error.to_string())
    }

    fn commit_without_a_branch(&self) -> String {
        self.repo.git(&["switch", "-q", "--detach"]);
        let commit = self.repo.write("code", "two\n").commit("two");
        self.repo.git(&["switch", "-q", "main"]);
        commit
    }
}

#[test]
fn only_what_the_commit_of_nook_would_not_have_counts_as_only_staged() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    assert_eq!(fixture.only_staged(&[]), None);
    repo.write("code", "two\n").write("new", "one\n");
    repo.git(&["add", "."]);
    repo.write("code", "three\n").write("new", "two\n");
    assert_eq!(fixture.only_staged(&[]), None);
    repo.git(&["reset", "-q", "--hard"]);
    repo.git(&["rm", "-q", "--cached", "code"]);
    assert_eq!(fixture.only_staged(&[]), None);

    repo.git(&["reset", "-q", "--hard"]);
    repo.write("code", "two\n")
        .write("new", "one\n")
        .write("ignored", "x\n");
    repo.git(&["add", "--force", "."]);
    repo.write("code", "one\n");
    fs::remove_file(repo.path().join("new")).unwrap();
    let why = fixture.only_staged(&[]).unwrap();
    assert!(why.ends_with("<file>:\ncode\nignored\nnew"), "{why}");
    let why = fixture.only_staged(&["ignored"]).unwrap();
    assert!(why.ends_with("<file>:\ncode\nnew"), "{why}");
}

#[test]
fn a_staged_file_of_macos_counts_only_if_git_tracks_it() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.write("tracked/.DS_Store", "one\n").commit("two");
    repo.write("._code", APPLE_DOUBLE).git(&["add", "."]);
    assert_eq!(fixture.only_staged(&[]), None);
    repo.write("tracked/.DS_Store", "two\n").git(&["add", "."]);
    repo.write("tracked/.DS_Store", "one\n");
    let why = fixture.only_staged(&[]).unwrap();
    assert!(why.ends_with("<file>:\ntracked/.DS_Store"), "{why}");
    assert_eq!(fixture.only_staged(&["tracked"]), None);
}

#[test]
fn a_commit_that_was_left_without_a_branch_counts_until_something_has_it() {
    let fixture = Fixture::new();
    assert_eq!(left_commit(&fixture.git()).unwrap(), None);
    let commit = fixture.commit_without_a_branch();
    assert_eq!(left_commit(&fixture.git()).unwrap(), Some(commit.clone()));

    fixture.repo.git(&["branch", "kept", &commit]);
    assert_eq!(left_commit(&fixture.git()).unwrap(), None);
    fixture.repo.git(&["branch", "-q", "-D", "kept"]);
    fixture
        .repo
        .git(&["reflog", "expire", "--expire=now", "HEAD"]);
    assert_eq!(left_commit(&fixture.git()).unwrap(), None);
}

#[test]
fn a_commit_that_was_replaced_or_only_looked_at_is_not_a_left_one() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let old = repo.write("code", "two\n").commit("two");
    repo.git(&["commit", "-q", "--amend", "-m", "another two"]);
    repo.git(&["checkout", "-q", &old]);
    repo.git(&["switch", "-q", "main"]);
    assert_eq!(left_commit(&fixture.git()).unwrap(), None);
}
