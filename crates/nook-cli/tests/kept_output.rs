//! Tests of what the commands say about output that Nook took out of a worktree and does not delete,
//! through the binary and the daemon.

mod common;

use std::fs;

use common::StopDaemon;
use nook_test_support::{TempHome, TestRepo, stdout_of};
use serde_json::{Value, json};

/// The registered project `app`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(
            "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"echo x > code\"]\n[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        );
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    #[track_caller]
    fn stdout(&self, args: &[&str]) -> String {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let command = command.args(args).current_dir(self.repo.path());
        let output = command.output().expect("nook should run");
        assert!(output.status.success(), "{output:?}");
        stdout_of(&output)
    }

    #[track_caller]
    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.stdout(args)).expect("the output is JSON")
    }
}

/// The daemon was killed after it had moved a directory out of the worktree and before it knew
/// whether somebody needs it. Somebody had made a repository in it.
#[test]
fn a_task_and_its_closing_name_what_nook_moved_out_and_does_not_delete() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.stdout(&["run", "a prompt", "--wait"]);
    let kept = || fixture.json(&["status", "1", "--json"])["task"]["kept_output"].take();
    assert_eq!(kept(), json!([]));
    let title = "taken out of the worktree and kept";
    assert!(!fixture.stdout(&["status", "1"]).contains(title));

    let tmp = fixture.home.nook_dir().join("tmp/app");
    let commit = "0/tool/.git/objects/commit";
    let moved = tmp.join("1/.nook-reclaimed-9").join(commit);
    fs::create_dir_all(moved.parent().expect("it is in a directory")).expect("it is made");
    fs::write(&moved, "x").expect("it is written");
    let mut drop = fixture.home.command(env!("CARGO_BIN_EXE_nook"));
    let drop = drop.args(["task", "drop", "1", "--note", "not now"]);
    let dropped = drop.current_dir(fixture.repo.path()).output();
    let dropped = dropped.expect("nook should run");
    assert!(dropped.status.success(), "{dropped:?}");

    let place = tmp.join("1.kept/1");
    assert!(place.join("tool/.git/objects/commit").exists());
    let place = place.to_str().expect("the path is text");
    let warning = String::from_utf8_lossy(&dropped.stderr);
    let says = format!("Nook could not delete {place}: it moved this out of the worktree");
    assert!(warning.contains(&says), "{warning}");
    let reason = &fixture.json(&["status", "1", "--json"])["task"]["reason"];
    let reason = reason.as_str().expect("there is a reason");
    assert!(
        reason.starts_with("not now (") && reason.contains(&says),
        "{reason}"
    );

    assert_eq!(kept(), json!([place]));
    let text = fixture.stdout(&["status", "1"]);
    let section = format!("\n{title}\n  {place}\n  Nook moved this out of the worktree");
    assert!(text.contains(&section), "{text}");
    // Once the person has dealt with it, nothing is said any more.
    fs::remove_dir_all(place).expect("it goes");
    assert_eq!(kept(), json!([]));
}
