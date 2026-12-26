//! Tests of what `nook status` says about the disk, through the binary and the daemon.

mod common;

use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use common::{LONG, StopDaemon};
use nook_core::disk_use::{DiskUse, ProjectDiskUse};
use nook_test_support::{TempHome, TestRepo, stdout_of, wait_until};
use serde_json::{Value, json};

/// The registered project `app`, whose gate makes 3 MB of output that Git ignores.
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
             args = [\"-c\", \"echo x > code\"]\n[worktree]\nreclaim = [\"out\"]\n\
             [[gate]]\nname = \"test\"\n\
             command = \"mkdir out && head -c 3000000 /dev/urandom > out/built\"\n",
        );
        repo.write(".gitignore", "/out/\n");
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

    /// What is said about the disk of task 1, once it was measured.
    #[track_caller]
    fn measured(&self) -> Value {
        wait_until(LONG, || {
            let mut said = self.json(&["status", "1", "--json"]);
            let disk = said["task"]["disk"].take();
            if disk.is_null() { Err(said) } else { Ok(disk) }
        })
    }

    fn worktree(&self) -> PathBuf {
        self.home.nook_dir().join("worktrees/app/nook-1")
    }
}

/// What the system says that `path` takes, with everything in it.
fn taken(path: &Path) -> u64 {
    let found = fs::symlink_metadata(path).expect("it is there");
    let mut bytes = found.blocks() * 512;
    if found.is_dir() {
        for entry in fs::read_dir(path).expect("it can be read") {
            bytes += taken(&entry.expect("it can be read").path());
        }
    }
    bytes
}

#[test]
fn the_text_and_the_json_have_the_same_numbers_after_a_run_and_none_before() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let nothing = json!({
        "worktrees": 0, "incomplete": 0, "bytes": 0, "reclaimable_bytes": 0,
        "reclaimable_unknown": 0, "oldest_measured_at_ms": null,
    });
    assert_eq!(fixture.json(&["status", "--json"])["disk"], nothing);
    assert!(!fixture.stdout(&["status"]).contains("disk"));

    fixture.stdout(&["run", "a prompt", "--wait"]);

    let disk = fixture.measured();
    assert_eq!(disk["bytes"], taken(&fixture.worktree()));
    let output = taken(&fixture.worktree().join("out"));
    assert_eq!(disk["reclaimable_bytes"], output);
    assert_eq!(disk["is_complete"], true);
    let sum = json!({
        "worktrees": 1,
        "incomplete": 0,
        "bytes": disk["bytes"],
        "reclaimable_bytes": disk["reclaimable_bytes"],
        "reclaimable_unknown": 0,
        "oldest_measured_at_ms": disk["measured_at_ms"],
    });
    assert_eq!(fixture.json(&["status", "--json"])["disk"], sum);
    assert_eq!(
        fixture.json(&["status", "1", "--json"])["task"]["disk"],
        disk
    );

    let said = |args: &[&str], name: &str| {
        let text = fixture.stdout(args);
        let row = text.lines().find_map(|row| row.strip_prefix(name));
        row.unwrap_or_else(|| panic!("{text}")).trim().to_owned()
    };
    let of_task: DiskUse = serde_json::from_value(disk).expect("it is a size");
    let row = said(&["status", "1"], "  disk ");
    let start = of_task.describe() + ", ";
    assert!(start.contains(" MB, up to 3"), "{start}");
    assert!(row.starts_with(&start) && row.ends_with(" ago"), "{row}");
    let of_project: ProjectDiskUse = serde_json::from_value(sum).expect("it is a sum");
    let row = said(&["status"], "disk: ");
    let start = of_project.describe() + ", ";
    assert!(start.contains(" MB in 1 worktree, up to 3"), "{start}");
    assert!(row.starts_with(&start) && row.ends_with(" ago"), "{row}");

    // Without a worktree, there is nothing to say.
    fixture.stdout(&["task", "drop", "1", "--note", "not now"]);
    assert_eq!(fixture.json(&["status", "--json"])["disk"], nothing);
    let dropped = fixture.json(&["status", "1", "--json"]);
    assert_eq!(dropped["task"]["disk"], Value::Null);
    assert!(!fixture.stdout(&["status"]).contains("disk"));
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

#[test]
fn a_new_daemon_measures_again_and_never_gives_an_old_number_as_a_new_one() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.stdout(&["run", "a prompt", "--wait"]);
    let before = fixture.measured();

    fixture.stdout(&["daemon", "stop"]);
    fs::remove_dir_all(fixture.worktree().join("out")).expect("the output goes");
    fixture.stdout(&["daemon", "start"]);

    let after = fixture.measured();
    assert_eq!(after["reclaimable_bytes"], 0);
    assert_eq!(after["bytes"], taken(&fixture.worktree()));
    let time = |disk: &Value| disk["measured_at_ms"].as_u64();
    assert!(time(&after) > time(&before), "{before} {after}");
}
