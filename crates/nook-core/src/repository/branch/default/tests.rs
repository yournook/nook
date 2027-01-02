use std::fs;
use std::path::PathBuf;

use nook_test_support::{TempHome, TestRepo};

use super::{Content, commit_at, default_branch, default_branch_at};
use crate::Error;
use crate::repository::git::STARTS;

const TO_DEVELOP: [&str; 3] = [
    "symbolic-ref",
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/develop",
];

struct Fixture {
    _home: TempHome,
    repo: TestRepo,
    git_dir: PathBuf,
}

impl Fixture {
    fn new(branches: &[&str]) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("README.md", "hello\n").commit("initial commit");
        repo.git(&["switch", "-q", "-c", "work"]);
        repo.git(&["branch", "-D", "main"]);
        for branch in branches {
            repo.git(&["branch", branch]);
        }
        let git_dir = repo.path().join(".git");
        Self {
            _home: home,
            repo,
            git_dir,
        }
    }

    fn find(&self) -> String {
        default_branch(&self.git_dir).unwrap()
    }

    /// Git finds no repository while the objects are away.
    fn known(&self) -> Option<String> {
        let (objects, away) = (self.git_dir.join("objects"), self.git_dir.join("away"));
        fs::rename(&objects, &away).unwrap();
        let found = default_branch(&self.git_dir);
        fs::rename(&away, &objects).unwrap();
        found.ok()
    }

    #[track_caller]
    fn finds_and_keeps(&self, branch: &str, after: &str) {
        assert_eq!(self.find(), branch, "after {after}");
        assert_eq!(self.known().as_deref(), Some(branch), "after {after}");
    }
}

#[test]
fn a_change_of_origin_head_is_seen() {
    let fixture = Fixture::new(&["main", "develop"]);
    fixture.finds_and_keeps("main", "nothing");
    let head = "refs/remotes/origin/HEAD";
    for (args, branch) in [
        (&TO_DEVELOP[..], "develop"),
        (&["branch", "-D", "develop"], "main"),
        (&["branch", "develop"], "develop"),
        (&["symbolic-ref", head, "refs/remotes/origin/gone"], "main"),
        (&["symbolic-ref", head, "refs/heads/develop"], "main"),
        (&TO_DEVELOP, "develop"),
        (&["symbolic-ref", "--delete", head], "main"),
    ] {
        fixture.repo.git(args);
        fixture.finds_and_keeps(branch, &args.join(" "));
    }
}

#[test]
fn a_change_of_the_configuration_is_seen() {
    let fixture = Fixture::new(&["main", "one", "two", "three"]);
    fixture.finds_and_keeps("main", "nothing");
    let name = "init.defaultBranch";
    for (args, branch) in [
        (&["config", name, "one"][..], "one"),
        (&["config", name, "two"], "two"),
        (&["config", name, "gone"], "main"),
        (&["config", name, ""], "main"),
        (&["config", "--unset", name], "main"),
        (&["config", "extensions.worktreeConfig", "true"], "main"),
        (&["config", "--worktree", name, "three"], "three"),
    ] {
        fixture.repo.git(args);
        fixture.finds_and_keeps(branch, &args.join(" "));
    }
}

#[test]
fn a_change_of_an_included_file_is_seen() {
    let fixture = Fixture::new(&["main", "one", "two", "three"]);
    let write = |file: &str, content: &str| {
        fs::write(fixture.git_dir.join(file), content).unwrap();
    };
    let sets = |branch: &str| format!("[init]\ndefaultBranch = {branch}\n");
    fixture
        .repo
        .git(&["config", "include.path", "later/settings"]);
    let condition = ["config", "includeIf.onbranch:other.path", "conditional"];
    fixture.repo.git(&condition);
    fixture.finds_and_keeps("main", "including no file");

    fs::create_dir(fixture.git_dir.join("later")).unwrap();
    write("later/settings", &sets("one"));
    fixture.finds_and_keeps("one", "creating the file");
    write("later/settings", "[include]\npath = nested\n");
    fixture.finds_and_keeps("main", "including no file in the file");
    write("later/nested", &sets("two"));
    fixture.finds_and_keeps("two", "creating the nested file");
    write("conditional", &sets("three"));
    fixture.finds_and_keeps("two", "creating a file for another branch");
    fixture.repo.git(&["switch", "-q", "-c", "other"]);
    fixture.finds_and_keeps("three", "switching to that branch");
}

#[test]
fn a_branch_that_is_created_renamed_or_deleted_is_seen() {
    let fixture = Fixture::new(&["master"]);
    fixture.finds_and_keeps("master", "nothing");
    for (args, branch) in [
        (&["branch", "main"][..], "main"),
        (&["pack-refs", "--all"], "main"),
        (&["branch", "-m", "main", "other"], "master"),
        (&["branch", "-m", "other", "main"], "main"),
        (&["pack-refs", "--all"], "main"),
        (&["branch", "-D", "main"], "master"),
    ] {
        fixture.repo.git(args);
        fixture.finds_and_keeps(branch, &args.join(" "));
    }

    fixture.repo.git(&["branch", "-D", "master"]);
    for _ in 0..2 {
        assert!(matches!(
            default_branch(&fixture.git_dir),
            Err(Error::DefaultBranchNotFound)
        ));
    }
    fixture.repo.git(&["branch", "main"]);
    fixture.finds_and_keeps("main", "creating it again");
}

#[test]
fn a_new_commit_of_the_default_branch_is_seen() {
    let fixture = Fixture::new(&["main"]);
    fixture.repo.git(&["switch", "-q", "main"]);
    for content in ["one", "two"] {
        fixture.finds_and_keeps("main", content);
        let commit = fixture.repo.write("file", content).commit(content);
        let found = default_branch_at(&fixture.git_dir).unwrap();
        assert_eq!(found, ("main".to_owned(), commit));
        fixture.repo.git(&["pack-refs", "--all"]);
    }
}

/// The commit of an alias changes without a change of its own file.
#[test]
fn a_branch_that_is_an_alias_is_not_kept() {
    let fixture = Fixture::new(&["develop"]);
    let alias = ["symbolic-ref", "refs/heads/main", "refs/heads/develop"];
    fixture.repo.git(&alias);
    assert_eq!(fixture.find(), "main");
    assert_eq!(fixture.known(), None);

    fixture.repo.git(&["switch", "-q", "develop"]);
    let commit = fixture.repo.write("file", "x\n").commit("a commit");

    let found = default_branch_at(&fixture.git_dir).unwrap();
    assert_eq!(found, ("main".to_owned(), commit));
}

#[test]
fn origin_head_that_points_to_an_alias_is_not_kept() {
    let fixture = Fixture::new(&["main", "develop"]);
    let to_main = "refs/remotes/origin/main";
    let head = "refs/remotes/origin/HEAD";
    fixture.repo.git(&["symbolic-ref", head, to_main]);
    fixture.finds_and_keeps("main", "pointing to a branch");

    let alias = ["symbolic-ref", to_main, "refs/remotes/origin/develop"];
    fixture.repo.git(&alias);

    assert_eq!(fixture.find(), "develop");
    assert_eq!(fixture.known(), None);
}

#[test]
fn a_branch_without_its_commit_is_looked_for_again() {
    let fixture = Fixture::new(&["main"]);
    fixture.repo.git(&["config", "init.defaultBranch", "one"]);
    fixture.finds_and_keeps("main", "naming a branch that does not exist");

    fs::write(fixture.git_dir.join("refs/heads/one"), "1".repeat(40)).unwrap();

    assert_eq!(fixture.find(), "main");
    assert_eq!(fixture.known(), None);
}

#[test]
fn a_file_that_only_git_can_name_is_not_kept() {
    let fixture = Fixture::new(&["main"]);
    for (path, is_kept) in [
        ("/dev/null", true),
        ("~/nook-test-that-does-not-exist", true),
        ("%(prefix)/nook-test-that-does-not-exist", false),
    ] {
        fixture.repo.git(&["config", "include.path", path]);
        assert_eq!(fixture.find(), "main", "{path}");
        assert_eq!(fixture.known().is_some(), is_kept, "{path}");
    }
}

#[test]
fn every_change_of_a_branch_that_is_kept_is_seen() {
    let fixture = Fixture::new(&["main"]);
    let (repo, git_dir) = (&fixture.repo, &fixture.git_dir);
    let changes: [&[&str]; 6] = [
        &["branch", "a/b"],
        &["commit", "-q", "--allow-empty", "-m", "more"],
        &["branch", "-f", "a/b", "HEAD"],
        &["pack-refs", "--all"],
        &["update-ref", "refs/heads/a/b", "HEAD~1"],
        &["branch", "-q", "-D", "a/b"],
    ];
    assert_eq!(commit_at(git_dir, "a/b").unwrap(), None);
    for change in changes {
        repo.git(change);
        let now = repo.git(&["for-each-ref", "--format=%(objectname)", "refs/heads/a/b"]);
        let now = Some(now).filter(|now| !now.is_empty());
        assert_eq!(commit_at(git_dir, "a/b").unwrap(), now, "{change:?}");
    }
}

#[test]
fn a_file_that_cannot_be_looked_at_is_not_taken_for_one_that_is_missing() {
    let home = TempHome::new();
    let file = home.path().join("file");
    assert!(Content::read(&file).unwrap().is_none());
    fs::write(&file, "x").unwrap();
    assert!(Content::read(&file).unwrap().is_some());
    assert!(Content::read(&file.join("below")).is_err());
}

#[test]
fn that_there_is_no_default_branch_is_kept_until_there_is_one() {
    let fixture = Fixture::new(&[]);
    let find = || {
        let before = STARTS.get();
        let found = default_branch(&fixture.git_dir);
        (found.ok(), STARTS.get() - before)
    };
    assert_eq!(find().0, None);
    assert_eq!(find(), (None, 0));
    fixture.repo.git(&["branch", "main"]);
    assert_eq!(find().0.as_deref(), Some("main"));
}
