use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::config;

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
        let says = "a commit in the worktree would take back what Nook has merged into its branch";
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

/// No branch has the merge that Git refused to move to, so Git removes it after some time.
#[test]
fn a_worktree_can_be_opened_after_the_commit_that_it_did_not_get_is_gone() {
    let fixture = Fixture::new();
    let gone = "c0de".repeat(10);
    let note = format!("{} {gone}\n", fixture.old);
    fs::write(fixture.in_git_dir(NOTE), note).unwrap();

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

#[test]
fn an_ignored_file_is_overwritten_only_by_a_move_that_may_do_that() {
    let fixture = Fixture::new();
    fixture.repo.write(".git/info/exclude", "new\n");
    fixture.repo.write("new", "mine\n");
    let new = || fs::read_to_string(fixture.repo.path().join("new")).unwrap();
    let git = fixture.open().unwrap();

    let error = git.move_beside_ignored(&fixture.newer).unwrap_err();
    assert!(error.to_string().contains("new"), "{error}");
    assert_eq!(
        (fixture.repo.head(), new()),
        (fixture.old.clone(), "mine\n".to_owned())
    );

    git.move_to(&fixture.newer).unwrap();
    assert_eq!(
        (fixture.repo.head(), new()),
        (fixture.newer.clone(), "newer\n".to_owned())
    );
}

#[test]
fn a_move_that_may_not_overwrite_what_is_ignored_brings_the_index_along_too() {
    let fixture = Fixture::new();
    let git = fixture.open().unwrap();
    git.move_beside_ignored(&fixture.newer).unwrap();
    assert_eq!(fixture.repo.head(), fixture.newer);
    assert_eq!(fixture.status(), "");
    assert!(!fixture.in_git_dir(NOTE).exists());
}

/// Git leaves it if it is killed while it writes the index, and then refuses to write another one.
#[test]
fn the_lock_of_an_index_that_git_never_finished_is_removed() {
    let fixture = Fixture::new();
    fs::write(fixture.home.path().join("index.lock"), "").unwrap();
    fixture.open().unwrap().move_to(&fixture.newer).unwrap();
    assert_eq!(fixture.repo.head(), fixture.newer);
}

impl Fixture {
    /// A commit on top of `newer` that deletes `mine`. The branch stays at `old`.
    fn newest(&self) -> String {
        self.repo.git(&["checkout", "--quiet", &self.newer]);
        let newest = self.repo.delete("mine").commit("newest");
        self.repo.git(&["checkout", "--quiet", "main"]);
        assert_eq!(self.repo.head(), self.old);
        newest
    }

    /// Notes a move from `old` to `newest`, and puts back what there is of it.
    fn put_back(&self, git: &TaskGit, old: &str, newest: &str, left: &LeftOut) -> Option<String> {
        let note = self.in_git_dir(HALF);
        fs::write(&note, format!("{old} {newest}\n")).unwrap();
        assert!(git.is_half_moved().unwrap());
        let failed = git.put_back(left).err().map(|error| error.to_string());
        // Otherwise it can be tried again.
        assert_eq!(note.exists(), failed.is_some());
        failed
    }

    /// Lets a move to `newest` end in the middle.
    fn move_half(&self) {
        self.repo.write("code", "newer\n").write("new", "newer\n");
        self.repo.delete("mine");
        assert_eq!(self.status(), "M code\n D mine\n?? new");
    }

    /// Every file of the worktree with its text.
    fn files(&self) -> Vec<(String, String)> {
        let files = fs::read_dir(self.repo.path()).unwrap();
        let files = files.map(|file| file.unwrap().path());
        let files = files.filter(|file| file.is_file()).map(|file| {
            let name = file.file_name().unwrap().to_str().unwrap().to_owned();
            (name, fs::read_to_string(file).unwrap())
        });
        let mut files: Vec<_> = files.collect();
        files.sort();
        files
    }
}

#[test]
fn a_move_that_ended_in_the_middle_is_put_back() {
    let fixture = Fixture::new();
    let newest = fixture.newest();
    let before = fixture.files();
    fixture.move_half();
    // Nook put this one there, and the commit never has it.
    let config = config::Worktree {
        base: None,
        setup: None,
        setup_timeout: Duration::from_mins(1),
        copy: vec![PathBuf::from(".env")],
        shared: Vec::new(),
    };
    let left_out = LeftOut::new(&config, None);
    fixture.repo.write(".env", "TOKEN=1\n");

    let git = fixture.open().unwrap();
    // The Git that moved it was killed.
    fs::write(fixture.home.path().join("index.lock"), "").unwrap();
    let failed = fixture.put_back(&git, &fixture.old, &newest, &left_out);
    assert_eq!(failed, None);

    assert_eq!(fixture.status(), "?? .env");
    fixture.repo.delete(".env");
    assert_eq!(fixture.files(), before);
    assert_eq!(fixture.repo.head(), fixture.old);
    // Also if only some of the files were written.
    for (file, text) in [
        ("code", Some("newer\n")),
        // Git deletes it before it writes it.
        ("code", None),
        ("new", Some("newer\n")),
        ("mine", None),
    ] {
        match text {
            Some(text) => fixture.repo.write(file, text),
            None => fixture.repo.delete(file),
        };
        let failed = fixture.put_back(&git, &fixture.old, &newest, &left_out);
        assert_eq!(failed, None, "{file}");
        assert_eq!(fixture.files(), before, "{file}");
    }
}

/// Without the note, they are from somebody, such as a gate.
#[test]
fn files_are_put_back_only_if_a_move_from_the_commit_that_is_there_was_cut_off() {
    let fixture = Fixture::new();
    let newest = fixture.newest();
    let git = fixture.open().unwrap();
    fixture.move_half();
    let half = fixture.files();

    assert!(!git.is_half_moved().unwrap());
    git.put_back(&LeftOut::default()).unwrap();
    assert_eq!(fixture.files(), half);
    // Somebody has made another commit, and decided what is right.
    let failed = fixture.put_back(&git, &fixture.newer, &newest, &LeftOut::default());
    assert_eq!((failed, fixture.files()), (None, half.clone()));

    // Git has removed the merge, so nobody can tell whose they are.
    let gone = "c0de".repeat(10);
    let failed = fixture.put_back(&git, &fixture.old, &gone, &LeftOut::default());
    let failed = failed.unwrap();
    assert!(failed.contains("cannot tell"), "{failed}");
    assert!(failed.contains("code"), "{failed}");
    assert_eq!(fixture.files(), half);
    fixture.repo.git(&["reset", "--quiet", "--hard"]);
    fixture.repo.delete("new");
    let failed = fixture.put_back(&git, &fixture.old, &gone, &LeftOut::default());
    assert_eq!(failed, None);
}

#[test]
fn a_move_that_git_refuses_leaves_the_note_and_one_that_works_does_not() {
    let fixture = Fixture::new();
    let git = fixture.open().unwrap();
    fixture.repo.write("new", "mine\n");
    git.move_to(&fixture.newer).unwrap_err();
    assert!(git.is_half_moved().unwrap());

    fixture.repo.delete("new");
    git.move_to(&fixture.newer).unwrap();
    assert!(!git.is_half_moved().unwrap());
}

#[test]
fn nothing_is_put_back_beside_the_work_of_somebody_else() {
    for (file, text) in [
        // It is in both commits, and in the one that was not reached.
        ("code", "somebody\n"),
        ("new", "somebody\n"),
        ("mine", "somebody\n"),
        // It is in no commit.
        ("other", "somebody\n"),
    ] {
        let fixture = Fixture::new();
        let newest = fixture.newest();
        fixture.move_half();
        fixture.repo.write(file, text);
        let (files, head) = (fixture.files(), fixture.repo.head());

        let git = fixture.open().unwrap();
        let failed = fixture.put_back(&git, &fixture.old, &newest, &LeftOut::default());

        let failed = failed.unwrap();
        assert!(failed.contains(file), "{failed}");
        assert_eq!(fixture.files(), files, "{file}");
        assert_eq!(fixture.repo.head(), head, "{file}");
    }
}

/// The move does not touch that file.
#[test]
fn a_file_that_somebody_deleted_does_not_come_back() {
    let fixture = Fixture::new();
    fixture.repo.write("same", "same\n");
    let old = fixture.repo.commit("same");
    let newest = fixture.repo.write("code", "newest\n").commit("newest");
    fixture.repo.git(&["reset", "--quiet", "--hard", &old]);
    fixture.repo.write("code", "newest\n").delete("same");
    let files = fixture.files();

    let git = fixture.open().unwrap();
    let failed = fixture.put_back(&git, &old, &newest, &LeftOut::default());

    assert!(failed.unwrap().contains("same"));
    assert_eq!(fixture.files(), files);
}

/// Somebody forced it into the commit. If it stayed, Git would refuse each later merge because of it.
#[test]
fn an_ignored_file_of_the_merge_is_put_back_only_if_git_wrote_it() {
    for (text, is_half, stays) in [
        ("newer\n", true, false),
        ("somebody\n", true, true),
        // Git may not have begun, so it can be from somebody.
        ("newer\n", false, true),
    ] {
        let fixture = Fixture::new();
        fixture.repo.write(".git/info/exclude", "ignored\nbuild\n");
        fixture.repo.git(&["checkout", "--quiet", &fixture.newer]);
        fixture.repo.write("ignored", "newer\n").delete("mine");
        fixture.repo.git(&["add", "--force", "ignored"]);
        let newest = fixture.repo.commit("newest");
        fixture.repo.git(&["checkout", "--quiet", "main"]);
        fixture.repo.write("build", "made\n");
        let before = fixture.files();
        if is_half {
            fixture.move_half();
        }
        fixture.repo.write("ignored", text);
        let half = fixture.files();

        let git = fixture.open().unwrap();
        let failed = fixture.put_back(&git, &fixture.old, &newest, &LeftOut::default());

        assert_eq!(failed.is_some(), text == "somebody\n", "{failed:?}");
        let expected = if stays { half } else { before };
        assert_eq!(fixture.files(), expected, "{text} {is_half}");
    }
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
