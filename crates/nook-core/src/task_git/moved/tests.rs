use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use nook_test_support::{TempHome, TestRepo};

use super::*;

/// A repository with the files `code` and `mine`, and a commit on top that changes `code` and
/// adds `new`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    old: String,
    newer: String,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let old = repo.write("code", "x\n").write("mine", "x\n").commit("old");
        let newer = repo.write("code", "newer\n").write("new", "newer\n");
        let newer = newer.commit("newer");
        repo.git(&["reset", "--quiet", "--hard", &old]);
        Self {
            home,
            repo,
            old,
            newer,
        }
    }

    fn open(&self) -> Result<TaskGit, Error> {
        TaskGit::open(self.repo.path(), self.home.path().join("index"))
    }

    fn in_git_dir(&self, name: &str) -> PathBuf {
        self.repo.path().join(".git").join(name)
    }

    fn status(&self) -> String {
        self.repo.git(&["status", "--porcelain"])
    }

    /// Moves the branch and the files, and not the index, as if the daemon ended there.
    fn move_without_index(&self) {
        // Nook puts the new index here first.
        let in_the_way = self.in_git_dir("nook-index");
        fs::create_dir(&in_the_way).unwrap();
        let error = self.open().unwrap().move_to(&self.newer).unwrap_err();
        assert!(error.to_string().contains("nook-index"), "{error}");
        fs::remove_dir(&in_the_way).unwrap();
        assert_eq!(self.repo.head(), self.newer);
        assert_eq!(self.status(), "MM code\nD  new\n?? new");
    }
}

#[test]
fn a_move_brings_the_index_of_the_worktree_along() {
    let fixture = Fixture::new();
    fixture.open().unwrap().move_to(&fixture.newer).unwrap();

    assert_eq!(fixture.repo.head(), fixture.newer);
    assert_eq!(fixture.status(), "");
    assert!(!fixture.in_git_dir(NOTE).exists());

    // What somebody stages now is not from before the move, also if it looks like that.
    fixture.repo.git(&["rm", "--quiet", "--cached", "new"]);
    fixture.open().unwrap();
    assert_eq!(fixture.status(), "D  new\n?? new");
}

#[test]
fn whoever_opens_the_worktree_after_a_move_without_the_index_brings_it_up_to_date() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    fixture.repo.write("mine", "mine\n").git(&["add", "mine"]);

    fixture.open().unwrap();

    assert_eq!(fixture.status(), "M  mine", "what is staged stays");
    assert!(!fixture.in_git_dir(NOTE).exists());
    assert!(!fixture.home.path().join("index.own").exists());

    // The daemon can also end between the index and the note.
    let note = format!("{} {}\n", fixture.old, fixture.newer);
    fs::write(fixture.in_git_dir(NOTE), note).unwrap();
    fixture.open().unwrap();
    assert_eq!(fixture.status(), "M  mine");
    assert!(!fixture.in_git_dir(NOTE).exists());
}

#[test]
fn the_index_is_also_brought_up_to_date_after_a_commit_of_a_single_file() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    fixture.repo.set_user().write("mine", "mine\n");
    let commit = ["commit", "--quiet", "--message", "by a person", "mine"];
    fixture.repo.git(&commit);

    fixture.open().unwrap();

    assert_eq!(fixture.status(), "");
}

#[test]
fn a_worktree_whose_index_cannot_be_brought_up_to_date_is_not_opened() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    fixture.repo.write("code", "mine\n").git(&["add", "code"]);
    let index = fixture.in_git_dir("index");
    let before = fs::read(&index).unwrap();

    for _ in 0..2 {
        let error = fixture.open().unwrap_err().to_string();
        let says = "a commit in the worktree would take back the new changes of the earlier";
        assert!(error.starts_with(says), "{error}");
        assert!(fs::read(&index).unwrap() == before);
    }

    // As the error says.
    fixture.repo.git(&["reset", "--quiet"]);
    fixture.open().unwrap();
    let staged = fixture.repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!((&*fixture.status(), &*staged), ("M code", ""));
}

#[test]
fn a_branch_that_did_not_move_needs_no_new_index() {
    let fixture = Fixture::new();
    // The merge would overwrite this.
    fixture.repo.write("new", "mine\n");
    fixture.open().unwrap().move_to(&fixture.newer).unwrap_err();
    assert_eq!(fixture.repo.head(), fixture.old);
    assert!(fixture.in_git_dir(NOTE).exists());

    // Nothing could be put here.
    fs::create_dir(fixture.in_git_dir("nook-index")).unwrap();
    fixture.open().unwrap();
    assert!(!fixture.in_git_dir(NOTE).exists());
}

/// Its index is not old, although `HEAD` is another commit than before.
#[test]
fn a_commit_after_git_refused_to_move_the_branch_is_not_the_move() {
    let fixture = Fixture::new();
    fixture.repo.set_user().write("new", "mine\n");
    fixture.open().unwrap().move_to(&fixture.newer).unwrap_err();
    fixture.repo.git(&["add", "new"]);
    fixture
        .repo
        .git(&["commit", "--quiet", "--message", "mine"]);
    // Two changes that the move would have refused, or taken back.
    fixture.repo.write("new", "more\n").git(&["add", "new"]);
    fixture.repo.git(&["rm", "--quiet", "--cached", "mine"]);
    let staged = fixture.status();

    fixture.open().unwrap();

    assert_eq!(fixture.status(), staged);
    assert!(!fixture.in_git_dir(NOTE).exists());
}

#[test]
fn a_note_that_nook_did_not_write_to_its_end_says_nothing() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    let stale = fixture.status();
    let Fixture { old, newer, .. } = &fixture;
    for content in [
        "",
        "\n",
        &format!("{old}\n"),
        &format!("{old} \n"),
        &format!(" {newer}\n"),
        &format!("{old} {newer}"),
        &format!("--help {newer}\n"),
        &format!("{old} HEAD\n"),
        &format!("{old} {newer} \u{e9}\n"),
    ] {
        fs::write(fixture.in_git_dir(NOTE), content).unwrap();
        fixture.open().unwrap();
        assert_eq!(fixture.status(), stale, "{content:?}");
        assert!(!fixture.in_git_dir(NOTE).exists());
    }
}

#[test]
fn a_branch_does_not_move_if_nobody_could_tell_later() {
    let fixture = Fixture::new();
    let git = fixture.open().unwrap();
    let note = fixture.in_git_dir(NOTE);
    fs::create_dir(&note).unwrap();
    let error = git.move_to(&fixture.newer).unwrap_err().to_string();
    assert!(error.contains(NOTE), "{error}");
    assert_eq!(fixture.repo.head(), fixture.old);
    fs::remove_dir(&note).unwrap();

    // A link that an agent left is not followed.
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::write(&elsewhere, "precious\n").unwrap();
    symlink(&elsewhere, &note).unwrap();
    git.move_to(&fixture.newer).unwrap();
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "precious\n");
    assert!(fs::symlink_metadata(&note).is_err());
}

/// Somebody else has deleted it, and no other one is made of nothing.
#[test]
fn an_index_that_is_gone_is_not_brought_up_to_date() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    let index = fixture.in_git_dir("index");
    fs::remove_file(&index).unwrap();
    fixture.open().unwrap();
    assert!(!Path::new(&index).exists());
    assert!(!fixture.in_git_dir(NOTE).exists());
}
