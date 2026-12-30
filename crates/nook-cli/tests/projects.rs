//! Tests of `nook project remove` and `nook project relocate`, through the
//! binary and the daemon.

mod common;

use std::path::Path;

use common::LONG;
use common::project::{FAKE, Project};
use nook_test_support::{FakeAgent, Step, TempHome, git, stderr_of, stdout_of, wait_until};

impl Project {
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        let settings = format!(
            "max_parallel = 1
{FAKE}[[gate]]
name = \"test\"
command = \"true\"
\
             [pull_request]
auto = false
"
        );
        Self::create(home, &[], &settings)
    }

    /// Runs `nook`, which must succeed, in `dir`.
    #[track_caller]
    fn succeed(&self, dir: &Path, args: &[&str]) -> String {
        stdout_of(&self.nook_in(dir, args, 0))
    }

    /// Runs `nook`, which must fail, in `dir`, and returns why.
    #[track_caller]
    fn fail(&self, dir: &Path, args: &[&str]) -> String {
        stderr_of(&self.nook_in(dir, args, 1))
    }

    fn registry(&self) -> String {
        std::fs::read_to_string(self.home.nook_dir().join("projects.toml"))
            .expect("the registry should be read")
    }
}

#[test]
fn a_removed_project_comes_back_with_its_tasks_logs_and_worktrees() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"));
    fixture.succeed(fixture.repo.path(), &["run", "a prompt", "--wait"]);
    let show = || {
        (
            fixture.succeed(fixture.repo.path(), &["status", "1", "--json"]),
            fixture.succeed(fixture.repo.path(), &["task", "log", "1"]),
        )
    };
    let before = show();

    let stdout = fixture.succeed(fixture.repo.path(), &["project", "remove"]);

    assert!(
        stdout.starts_with("removed the project \"app\"\n"),
        "{stdout}"
    );
    let stderr = fixture.fail(fixture.repo.path(), &["status"]);
    assert!(stderr.contains("is not registered with nook"), "{stderr}");
    assert!(fixture.worktree(1).join("added").exists());
    let branch = git(fixture.repo.path(), &["branch", "--list", "nook/1"]);
    assert!(branch.contains("nook/1"), "{branch}");

    let stdout = fixture.succeed(fixture.repo.path(), &["init"]);

    assert!(
        stdout.contains("again as the project \"app\", with the tasks it had"),
        "{stdout}"
    );
    assert_eq!(show(), before);
}

#[test]
fn a_project_is_removed_by_name_from_anywhere() {
    let fixture = Project::new(&FakeAgent::new());
    let before = fixture.registry();

    let stderr = fixture.fail(fixture.home.path(), &["project", "remove", "No Such"]);

    assert!(stderr.contains("\"No Such\""), "{stderr}");
    assert_eq!(fixture.registry(), before);

    // Also when the repository is gone.
    std::fs::remove_dir_all(fixture.repo.path()).expect("the repository should be deleted");
    fixture.succeed(fixture.home.path(), &["project", "remove", "app"]);
    let stderr = fixture.fail(fixture.home.path(), &["project", "remove", "app"]);
    assert!(stderr.contains("\"app\""), "{stderr}");
}

/// The place of the disk is still there, as on Linux.
#[test]
fn a_project_whose_disk_is_gone_for_good_is_removed_once_its_link_is_deleted() {
    let fixture = Project::new(&FakeAgent::new());
    let place = fixture.path("place");
    std::fs::create_dir(&place).expect("the directory should be made");
    let projects = fixture.home.nook_dir().join("projects");
    std::fs::create_dir_all(&projects).expect("the directory should be made");
    let link = projects.join("app");
    std::os::unix::fs::symlink(&place, &link).expect("the link should be made");
    let before = fixture.registry();

    for args in [&["project", "remove"][..], &["run", "a prompt"]] {
        let stderr = fixture.fail(fixture.repo.path(), args);
        let says = format!("the link {} leads to {}", link.display(), place.display());
        assert!(stderr.contains(&says), "{stderr}");
        assert!(stderr.contains("or delete the link"), "{stderr}");
    }
    assert_eq!(fixture.registry(), before);
    let made = std::fs::read_dir(&place).expect("the directory should be read");
    assert_eq!(made.count(), 0);

    std::fs::remove_file(&link).expect("the link should be deleted");
    fixture.succeed(fixture.repo.path(), &["project", "remove"]);
    let stderr = fixture.fail(fixture.repo.path(), &["project", "remove"]);
    assert!(stderr.contains("is not registered with nook"), "{stderr}");
}

#[test]
fn a_project_with_a_running_and_a_queued_task_is_not_removed() {
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::RunUntilStopped);
    let fixture = Project::new(&agent);
    fixture.succeed(fixture.repo.path(), &["run", "a prompt"]);
    fixture.succeed(fixture.repo.path(), &["run", "a prompt"]);
    let ready = fixture.worktree(1).join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });
    let before = fixture.registry();

    let stderr = fixture.fail(fixture.repo.path(), &["project", "remove"]);

    assert!(
        stderr.contains("task 1 is running, task 2 is queued"),
        "{stderr}"
    );
    assert_eq!(fixture.registry(), before);
}

#[test]
fn a_moved_repository_is_relocated_and_its_tasks_can_be_cleaned_and_run() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"));
    fixture.succeed(fixture.repo.path(), &["run", "a prompt", "--wait"]);
    let moved = fixture.path("moved");
    std::fs::rename(fixture.repo.path(), &moved).expect("the repository should be moved");
    let stderr = fixture.fail(&moved, &["status"]);
    assert!(
        stderr.contains("`nook project relocate <project>`"),
        "{stderr}"
    );

    let stdout = fixture.succeed(&moved, &["project", "relocate", "app"]);

    let (old, new) = (fixture.repo.path().join(".git"), moved.join(".git"));
    assert_eq!(
        stdout,
        format!(
            "the project \"app\" now uses {} instead of {}\n",
            new.display(),
            old.display()
        )
    );
    assert_eq!(
        fixture.succeed(&moved, &["project", "relocate", "app"]),
        format!("the project \"app\" already uses {}\n", new.display())
    );
    fixture.succeed(&moved, &["task", "clean", "1"]);
    assert!(!fixture.worktree(1).exists());
    fixture.succeed(&moved, &["run", "a prompt", "--branch", "next", "--wait"]);
}
