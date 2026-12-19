use std::fs::File;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, assert_golden, isolate_git, kill_process_group,
    live_processes_in_group, wait_until,
};

const LONG: Duration = Duration::from_secs(30);

#[test]
fn an_agent_commits_and_leaves_a_child_behind() {
    // A short home under /tmp. A real test would pass home.nook_dir() to
    // NookDir::new, or run the nook binary with home.command(...).
    let home = TempHome::new();

    // A repository with a committed nook.toml. Its hashes are the same on
    // every machine.
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write_nook_toml("[[agent]]\nname = \"fake\"\ncommand = \"agent.sh\"\n");
    repo.commit("add nook.toml");

    // An agent that commits a file, starts a background process that waits
    // on a gate the test never opens (so it runs until it is killed), and
    // prints.
    let agent = FakeAgent::new()
        .step(Step::RecordCwd)
        .write("greeting.txt", "hello\n")
        .commit("add greeting")
        .step(Step::Background(vec![Step::WaitForFile(
            home.path().join("gate"),
        )]))
        .step(Step::Stdout("done\n".to_owned()))
        .write_to(&home.path().join("agent"));

    // Run it in its own process group, with Git isolated. Its output goes to a
    // file, because the background process keeps a pipe open.
    let stdout = home.path().join("stdout.txt");
    let mut command = Command::new(agent.path());
    isolate_git(&mut command)
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .stdout(File::create(&stdout).unwrap())
        .stderr(Stdio::null())
        .process_group(0);
    let mut leader = command.spawn().unwrap();
    let group = leader.id();
    assert!(leader.wait().unwrap().success());

    assert_eq!(agent.cwd(), repo.path());
    assert_eq!(std::fs::read_to_string(&stdout).unwrap(), "done\n");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "add greeting");

    // The leader has exited, but its background child is still running.
    let child = wait_until(LONG, || {
        agent.children().first().copied().ok_or("no child recorded")
    });
    assert!(live_processes_in_group(group).contains(&child));

    // Kill the group and wait for it to be empty, without a fixed sleep.
    kill_process_group(group);
    wait_until(LONG, || {
        let alive = live_processes_in_group(group);
        if alive.is_empty() { Ok(()) } else { Err(alive) }
    });

    // The commit hashes are part of the golden file. Rerun with
    // UPDATE_GOLDEN=1 to rewrite it.
    assert_golden(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/example-log.txt"),
        &format!("{}\n", repo.git(&["log", "--format=%H %s"])),
    );
}
