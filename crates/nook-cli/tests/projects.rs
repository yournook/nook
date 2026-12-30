//! Tests of `nook project remove` and `nook project relocate`, through the
//! binary and the daemon.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::{LONG, StopDaemon, all_but_what_is_looked_up};
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, git, stderr_of, stdout_of, wait_until,
};

/// The registered project `app` in the folder `repo`, with one slot and a check
/// that passes.
struct Fixture {
    home: TempHome,
    repo: PathBuf,
}

impl Fixture {
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let repo = repo.path().to_owned();
        Self { home, repo }
    }

    fn nook(&self, dir: &Path, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(dir)
            .output()
            .expect("nook should run")
    }

    #[track_caller]
    fn succeed(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.nook(dir, args);
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    #[track_caller]
    fn fail(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.nook(dir, args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        stderr_of(&output)
    }

    fn registry(&self) -> String {
        std::fs::read_to_string(self.home.nook_dir().join("projects.toml"))
            .expect("the registry should be read")
    }

    /// The worktree of the first task.
    fn worktree(&self) -> PathBuf {
        self.home.nook_dir().join("worktrees/app/nook-1")
    }
}

#[test]
fn a_removed_project_comes_back_with_its_tasks_logs_and_worktrees() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"));
    let _stop = StopDaemon(&fixture.home);
    fixture.succeed(&fixture.repo, &["run", "a prompt", "--wait"]);
    let show = || {
        (
            all_but_what_is_looked_up(&fixture.succeed(&fixture.repo, &["status", "1", "--json"])),
            fixture.succeed(&fixture.repo, &["task", "log", "1"]),
        )
    };
    let before = show();

    let stdout = fixture.succeed(&fixture.repo, &["project", "remove"]);

    assert!(
        stdout.starts_with("removed the project \"app\"\n"),
        "{stdout}"
    );
    let stderr = fixture.fail(&fixture.repo, &["status"]);
    assert!(stderr.contains("is not registered with nook"), "{stderr}");
    assert!(fixture.worktree().join("added").exists());
    let branch = git(&fixture.repo, &["branch", "--list", "nook/1"]);
    assert!(branch.contains("nook/1"), "{branch}");

    let stdout = fixture.succeed(&fixture.repo, &["init"]);

    assert!(
        stdout.contains("again as the project \"app\", with the tasks it had"),
        "{stdout}"
    );
    assert_eq!(show(), before);
}

#[test]
fn a_project_is_removed_by_name_from_anywhere() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = StopDaemon(&fixture.home);
    let before = fixture.registry();

    let stderr = fixture.fail(fixture.home.path(), &["project", "remove", "No Such"]);

    assert!(stderr.contains("\"No Such\""), "{stderr}");
    assert_eq!(fixture.registry(), before);

    // Also when the repository is gone.
    std::fs::remove_dir_all(&fixture.repo).expect("the repository should be deleted");
    fixture.succeed(fixture.home.path(), &["project", "remove", "app"]);
    let stderr = fixture.fail(fixture.home.path(), &["project", "remove", "app"]);
    assert!(stderr.contains("\"app\""), "{stderr}");
}

/// The place of the disk is still there, as on Linux.
#[test]
fn a_project_whose_disk_is_gone_for_good_is_removed_once_its_link_is_deleted() {
    let fixture = Fixture::new(&FakeAgent::new());
    let _stop = StopDaemon(&fixture.home);
    let place = fixture.home.path().join("place");
    std::fs::create_dir(&place).expect("the directory should be made");
    let projects = fixture.home.nook_dir().join("projects");
    std::fs::create_dir_all(&projects).expect("the directory should be made");
    let link = projects.join("app");
    std::os::unix::fs::symlink(&place, &link).expect("the link should be made");
    let before = fixture.registry();

    for args in [&["project", "remove"][..], &["run", "a prompt"]] {
        let stderr = fixture.fail(&fixture.repo, args);
        let says = format!("the link {} leads to {}", link.display(), place.display());
        assert!(stderr.contains(&says), "{stderr}");
        assert!(stderr.contains("or delete the link"), "{stderr}");
    }
    assert_eq!(fixture.registry(), before);
    let made = std::fs::read_dir(&place).expect("the directory should be read");
    assert_eq!(made.count(), 0);

    std::fs::remove_file(&link).expect("the link should be deleted");
    fixture.succeed(&fixture.repo, &["project", "remove"]);
    let stderr = fixture.fail(&fixture.repo, &["project", "remove"]);
    assert!(stderr.contains("is not registered with nook"), "{stderr}");
}

#[test]
fn a_project_with_a_running_and_a_queued_task_is_not_removed() {
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::RunUntilStopped);
    let fixture = Fixture::new(&agent);
    let _stop = StopDaemon(&fixture.home);
    fixture.succeed(&fixture.repo, &["run", "a prompt"]);
    fixture.succeed(&fixture.repo, &["run", "a prompt"]);
    let ready = fixture.worktree().join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });
    let before = fixture.registry();

    let stderr = fixture.fail(&fixture.repo, &["project", "remove"]);

    assert!(
        stderr.contains("task 1 is running, task 2 is queued"),
        "{stderr}"
    );
    assert_eq!(fixture.registry(), before);
}

#[test]
fn a_moved_repository_is_relocated_and_its_tasks_can_be_cleaned_and_run() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"));
    let _stop = StopDaemon(&fixture.home);
    fixture.succeed(&fixture.repo, &["run", "a prompt", "--wait"]);
    let moved = fixture.home.path().join("moved");
    std::fs::rename(&fixture.repo, &moved).expect("the repository should be moved");
    let stderr = fixture.fail(&moved, &["status"]);
    assert!(
        stderr.contains("`nook project relocate <project>`"),
        "{stderr}"
    );

    let stdout = fixture.succeed(&moved, &["project", "relocate", "app"]);

    let (old, new) = (fixture.repo.join(".git"), moved.join(".git"));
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
    assert!(!fixture.worktree().exists());
    fixture.succeed(&moved, &["run", "a prompt", "--branch", "next", "--wait"]);
}
