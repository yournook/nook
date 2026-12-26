//! Tests of the removal of a worktree that is cut short. A later drop must not take the files
//! that are gone for something that the agent deleted.

use nook_test_support::wait_until_written;

use super::*;

impl Fixture {
    /// Drops task 1, whose worktree must be gone then, and whose branch must be as before.
    async fn drop_without_a_trace(&self, commit: &str) {
        let dropped = self.scheduler.drop_task(project(), id(1), None).await;
        dropped.unwrap();
        let task = self.task();
        assert_eq!(task.state, TaskState::Dropped);
        assert!(!task.worktree.exists());
        assert_eq!(self.repo.git(&["rev-parse", "nook/1"]), commit);
        let listed = self.repo.git(&["worktree", "list"]);
        assert_eq!(listed.lines().count(), 1, "{listed}");
        let temporary = NookDir::new(self.home.nook_dir()).task_tmp(&project(), id(1));
        assert!(!temporary.exists());
    }
}

/// Git deletes the files of a worktree and then forgets it. The teardown, which runs after every
/// check of Nook, makes that fail here.
#[tokio::test]
async fn a_worktree_that_git_cannot_forget_keeps_every_file() {
    let fixture = Fixture::new();
    let fails = fixture.home.path().join("fails");
    fs::write(&fails, "").unwrap();
    fixture.set_teardown("test ! -e HOME/fails || chmod 500 \"$(git rev-parse --git-dir)\"");
    let task = fixture.run("echo mine > code").await;

    let refused = fixture.scheduler.drop_task(project(), id(1), None).await;

    let of_git = fixture.repo.path().join(".git/worktrees/nook-1");
    fs::set_permissions(&of_git, fs::Permissions::from_mode(0o700)).unwrap();
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("git worktree remove"), "{refused}");
    assert_eq!(fixture.task().state, TaskState::Passed);
    let code = fs::read_to_string(task.worktree.join("code")).unwrap();
    assert_eq!(code, "mine\n");
    fs::remove_file(fails).unwrap();
    fixture.drop_without_a_trace(&task.commit.unwrap()).await;
}

/// A person can have moved it to another disk. Nobody would know of what stays there.
#[tokio::test]
async fn a_worktree_behind_a_link_loses_its_files_too() {
    let fixture = Fixture::new();
    let task = fixture.run("echo mine > code").await;
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::rename(&task.worktree, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &task.worktree).unwrap();

    fixture.drop_without_a_trace(&task.commit.unwrap()).await;

    assert!(fs::symlink_metadata(&task.worktree).is_err());
    let left = fs::read_dir(&elsewhere).map_or(0, Iterator::count);
    assert_eq!(left, 0);
}

/// What was not committed is still on the disk that is away.
#[tokio::test]
async fn a_task_whose_worktree_is_on_a_disk_that_is_away_is_not_dropped() {
    let fixture = Fixture::new();
    let task = fixture.run("echo mine > code").await;
    fs::write(task.worktree.join("note"), "left").unwrap();
    let away = fixture.home.path().join("away");
    fs::rename(&task.worktree, &away).unwrap();
    let disk = fixture.home.path().join("disk");
    std::os::unix::fs::symlink(disk, &task.worktree).unwrap();

    let refused = fixture.scheduler.drop_task(project(), id(1), None).await;

    let refused = refused.unwrap_err().to_string();
    let worktree = task.worktree.display();
    let says = format!(
        "the worktree {worktree} was not removed, because nobody can tell what is not committed \
         in it: the link {worktree} cannot be followed: "
    );
    assert!(refused.starts_with(&says), "{refused}");
    assert_eq!(fixture.task().state, TaskState::Passed);

    // The disk is back, and the work with it.
    fs::remove_file(&task.worktree).unwrap();
    fs::rename(&away, &task.worktree).unwrap();
    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
    dropped.unwrap();
    assert!(!task.worktree.exists());
    fixture.repo.git(&["cat-file", "-e", "nook/1:note"]);
}

/// Without a teardown, nothing else can have made the file, so it can be work of the agent.
#[tokio::test]
async fn what_a_process_writes_while_it_is_stopped_is_not_lost() {
    let fixture = Fixture::new();
    let written = wait_until_written("\"$TMPDIR/pid\"");
    let test = std::process::id();
    let script = format!(
        "perl -e 'use POSIX; setsid();
             $SIG{{TERM}} = sub {{ open(F, q(>), q(late)); close F; exit }};
             open(F, q(>), $ENV{{TMPDIR}}.q(/pid)); print F $$; close F;
             sleep 1 while kill 0, {test}' &
         {written}
         echo mine > code"
    );
    let task = fixture.run(&script).await;

    let refused = fixture.scheduler.drop_task(project(), id(1), None).await;

    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("?? late"), "{refused}");
    assert!(task.worktree.join("late").exists());
    let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
    dropped.unwrap();
    assert!(!task.worktree.exists());
    fixture.repo.git(&["cat-file", "-e", "nook/1:late"]);
}

/// The directory of the worktree is moved away then, and Git still knows it.
#[tokio::test]
async fn a_drop_goes_on_after_the_daemon_was_killed_while_it_removed_the_worktree() {
    let fixture = Fixture::new();
    let task = fixture.run("echo mine > code").await;
    let temporary = NookDir::new(fixture.home.nook_dir()).task_tmp(&project(), id(1));
    let moved = temporary.join(".nook-left-1");
    fs::rename(&task.worktree, &moved).unwrap();
    fs::remove_file(moved.join("code")).unwrap();

    fixture.drop_without_a_trace(&task.commit.unwrap()).await;
}
