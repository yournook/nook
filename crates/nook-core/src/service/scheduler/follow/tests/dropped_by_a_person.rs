//! What a drop by a person leaves alone, because it would be lost or is not the work of the task.
//! These tests protect `docs/security-model.md#what-nook-protects`.

use nook_test_support::git;

use super::*;
use crate::system::error::describe;

impl Fixture {
    /// A drop commits this file first.
    pub(super) fn leave_something(&self) {
        self.write("left", "not committed\n");
    }

    fn write(&self, name: &str, content: &str) {
        fs::write(self.task().worktree.join(name), content).unwrap();
    }

    fn git_in(&self, args: &[&str]) -> String {
        git(&self.task().worktree, args)
    }

    fn git_dir(&self) -> PathBuf {
        self.git_in(&["rev-parse", "--absolute-git-dir"]).into()
    }

    /// The branch of task 1, what is not committed, and what is staged.
    pub(super) fn kept(&self) -> [String; 3] {
        [
            self.repo.git(&["rev-parse", "nook/1"]),
            self.git_in(&["status", "--porcelain", "--untracked-files=all"]),
            self.git_in(&["ls-files", "--stage"]),
        ]
    }

    fn on_the_branch(&self, name: &str) -> String {
        self.repo.git(&["show", &format!("nook/1:{name}")])
    }

    pub(super) async fn drop_refused(&self) -> String {
        let dropped = self.scheduler.drop_task(project(), id(1), None).await;
        let error = describe(&dropped.unwrap_err());
        assert_eq!(self.task().state, TaskState::Passed, "{error}");
        assert!(self.task().worktree.exists(), "{error}");
        error
    }

    async fn drop_task_1(&self) {
        let dropped = self.scheduler.drop_task(project(), id(1), None).await;
        dropped.unwrap();
        let task = self.task();
        assert_eq!(task.state, TaskState::Dropped, "{}", task.reason);
        assert!(!task.worktree.exists());
    }

    /// Git puts the change of `guarded` aside before the merge. The merged commit has the files of
    /// `tree`.
    fn merge_with_a_change_aside(&self, tree: &str) {
        let theirs = ["commit-tree", tree, "-p", "HEAD", "-m", "theirs"];
        let theirs = self.git_in(&theirs);
        self.write("guarded", "only here\n");
        let merge = "merge -q --autostash --no-ff --no-commit";
        let merge: Vec<_> = { merge.split(' ') }.chain([&*theirs]).collect();
        self.git_in(&merge);
    }

    /// Nook does this before it lets Git write the files of a merge.
    fn note_a_merge(&self) {
        let head = self.repo.git(&["rev-parse", "nook/1"]);
        let merged = self.repo.write("theirs", "theirs\n").commit("merge");
        let note = self.git_dir().join("nook-index-is-from");
        fs::write(&note, format!("{head} {merged}\0\0end")).unwrap();
    }
}

#[tokio::test]
async fn what_only_a_person_can_solve_keeps_the_worktree() {
    for (command, why) in [
        ("worktree lock .", "it is locked"),
        ("checkout -qb other", "not on the task's branch"),
        (
            "clone -q --no-hardlinks . nested",
            "is a git repository of its own",
        ),
    ] {
        let fixture = Fixture::with_pull_request("echo mine > code").await;
        fixture.git_in(&command.split(' ').collect::<Vec<_>>());
        fixture.leave_something();
        let error = fixture.drop_refused().await;
        assert!(error.contains(why), "{error}");
        assert!(fixture.task().worktree.join("left").exists(), "{why}");
    }
}

#[tokio::test]
async fn an_ignored_copy_that_was_edited_keeps_the_worktree() {
    let fixture = Fixture::new();
    let settings = fixture.repo.git(&["show", "main:nook.toml"]);
    let settings = format!("{settings}\n[worktree]\ncopy = [\".env\"]\n");
    fixture.repo.write_nook_toml(&settings);
    fixture.repo.write(".gitignore", ".env\n");
    fixture.repo.commit("ignore a file");
    fixture.repo.write(".env", "TOKEN=1\n");
    let task = fixture.run("echo mine > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.write(".env", "TOKEN=2\n");

    let error = fixture.drop_refused().await;

    let why = "files that nook copied into it were edited";
    assert!(error.contains(why), "{error}");
    fs::remove_file(task.worktree.join(".env")).unwrap();
    fixture.drop_task_1().await;
}

/// Nobody needs to rescue the one that the branch has.
#[tokio::test]
async fn an_ignored_copy_that_was_edited_is_named_also_beside_one_that_git_tracks() {
    let fixture = Fixture::new();
    let settings = fixture.repo.git(&["show", "main:nook.toml"]);
    let settings = format!("{settings}\n[worktree]\ncopy = [\".env\", \"tracked\"]\n");
    fixture.repo.write_nook_toml(&settings);
    fixture.repo.write(".gitignore", ".env\n");
    fixture.repo.write("tracked", "1\n");
    fixture.repo.commit("ignore a file, and track another one");
    fixture.repo.write(".env", "TOKEN=1\n");
    let task = fixture.run("echo mine > code; echo 2 > tracked").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.write(".env", "TOKEN=2\n");

    let error = fixture.drop_refused().await;

    let (_, named) = error.split_once("were edited").expect(&error);
    assert!(named.ends_with(":\n.env"), "{error}");
}

#[tokio::test]
async fn what_a_merge_put_aside_keeps_the_worktree_until_a_person_got_it_back() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.merge_with_a_change_aside("HEAD^{tree}");
    let commit = fs::read_to_string(fixture.git_dir().join("MERGE_AUTOSTASH")).unwrap();
    let commit = commit.trim().to_owned();
    let content = fixture.git_in(&["show", &format!("{commit}:guarded")]);
    assert_eq!(content, "only here");
    let status = fixture.git_in(&["status", "--porcelain"]);
    assert!(!status.contains("guarded"), "{status}");

    let error = fixture.drop_refused().await;

    let why = format!("only the commit {commit} has them");
    assert!(error.contains(&why), "{error}");
    fixture.git_in(&["merge", "--quit"]);
    assert_eq!(fixture.git_in(&["rev-parse", "stash"]), commit);
    fixture.drop_task_1().await;
    assert_eq!(fixture.repo.git(&["rev-parse", "stash"]), commit);
}

/// The commit of the drop ends the merge, and with that Git brings back what it put aside.
#[tokio::test]
async fn a_drop_in_a_merge_with_changes_keeps_what_was_put_aside() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.merge_with_a_change_aside("main^{tree}");

    let error = fixture.drop_refused().await;

    assert!(error.contains(" M guarded"), "{error}");
    fixture.drop_task_1().await;
    assert_eq!(fixture.on_the_branch("guarded"), "only here");
}

#[tokio::test]
async fn a_damaged_note_of_what_git_put_aside_keeps_the_worktree_until_a_person_deletes_it() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let note = fixture.git_dir().join("MERGE_AUTOSTASH");
    fs::write(&note, "").unwrap();

    let error = fixture.drop_refused().await;

    let damaged = "MERGE_AUTOSTASH is empty or damaged, so nobody can tell which commit";
    assert!(error.contains(damaged), "{error}");
    assert!(error.contains("and then delete the file"), "{error}");
    fs::remove_file(&note).unwrap();
    fixture.drop_task_1().await;
}

#[tokio::test]
async fn files_of_an_interrupted_merge_are_not_dropped() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.note_a_merge();
    fixture.write("code", "half");
    let kept = fixture.kept();

    let error = fixture.drop_refused().await;

    let why = "was interrupted while Git wrote its files";
    assert!(error.contains(why), "{error}");
    assert_eq!(fixture.kept(), kept);
    let code = fixture.task().worktree.join("code");
    assert_eq!(fs::read_to_string(code).unwrap(), "half");
}

#[tokio::test]
async fn the_note_of_a_merge_that_left_no_file_does_not_keep_a_task_from_being_dropped() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.note_a_merge();
    fixture.drop_task_1().await;
}

#[tokio::test]
async fn a_drop_brings_an_index_from_before_an_update_up_to_date() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    fixture.leave_something();
    let head = fixture.repo.git(&["rev-parse", "nook/1"]);
    let before = fixture.repo.git(&["rev-parse", "nook/1^"]);
    let note = fixture.git_dir().join("nook-index-is-from");
    fs::write(&note, format!("{before} {head}\0\0end")).unwrap();
    fixture.drop_task_1().await;
    assert_eq!(fixture.on_the_branch("left"), "not committed");
    assert_eq!(fixture.on_the_branch("code"), "mine");
}
