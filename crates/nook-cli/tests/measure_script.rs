//! Tests of `scripts/measure.py`, which measures Nook, with the `nook` of this build. What the
//! numbers are is up to the machine, so the tests only look at what was measured.

use std::fs;
use std::path::Path;
use std::process::Stdio;

use nook_test_support::{TempHome, TestRepo, stderr_of, stdout_of, write_executable};
use serde_json::Value;

/// What `scripts/measure.py phase3` measures, and how many values it has with `--runs 1`.
const PHASE3: [(&str, usize); 17] = [
    ("nook hook claude-code, an operation that is allowed", 20),
    ("nook hook claude-code, the end of that operation", 20),
    ("nook hook claude-code, an operation that is refused", 20),
    ("3 agents, 100 operations each: hook, allowed", 300),
    ("daemon, 3 agents, 100 operations each: time", 1),
    ("daemon, 3 agents, 100 operations each: cpu", 1),
    ("daemon, 3 agents, 100 operations each: rss before", 1),
    ("daemon, 3 agents, 100 operations each: peak rss", 1),
    ("end of a task until the agent of the next one starts", 4),
    ("first nook issue sync, 100 issues: time", 1),
    ("first nook issue sync, 100 issues: cpu", 1),
    ("first nook issue sync, 100 issues: peak rss", 1),
    ("nook issue sync, 100 issues without a change: time", 1),
    ("nook issue sync, 100 issues without a change: cpu", 1),
    ("nook issue sync, 100 issues without a change: peak rss", 1),
    ("formal/check.sh, clean: time", 1),
    ("formal/check.sh, clean: cpu", 1),
];

/// The script itself fails if a hook gives another answer than expected, if a task does not
/// pass, or if a sync makes other tasks than it should.
#[test]
fn phase3_measures_the_hook_the_daemon_and_the_proofs_and_leaves_nothing() {
    let home = TempHome::new();
    let tools = TempHome::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repo = TestRepo::init(tools.path().join("repo"));
    repo.git(&["config", "user.name", "Dev"]);
    repo.git(&["config", "user.email", "dev@example.com"]);
    for file in ["scripts/measure.py", "formal/check.sh", "formal/table.txt"] {
        repo.write(file, fs::read(root.join(file)).expect("the file exists"));
    }
    repo.commit("initial commit");
    let bin = tools.path().join("bin");
    fs::create_dir(&bin).expect("the directory should be created");
    let lake = "#!/bin/sh\n[ \"$*\" != 'env lean --run WriteTable.lean' ] || cat table.txt\n";
    write_executable(&bin.join("lake"), lake);
    write_executable(&bin.join("rustc"), "#!/bin/sh\necho 'rustc 1.0.0'\n");
    let path = std::env::var("PATH").expect("PATH is set");
    let numbers = tools.path().join("numbers.json");

    let output = tools
        .command("python3")
        .arg(repo.path().join("scripts/measure.py"))
        .args([
            "phase3",
            "--runs",
            "1",
            "--nook",
            env!("CARGO_BIN_EXE_nook"),
        ])
        .arg("--json")
        .arg(&numbers)
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("NOOK_TEST_TMP", home.path())
        .stdin(Stdio::null())
        .output()
        .expect("python3 should run");

    let said = stdout_of(&output);
    assert!(output.status.success(), "{said}{}", stderr_of(&output));
    let numbers = fs::read(&numbers).expect("the numbers should be written");
    let numbers: Value = serde_json::from_slice(&numbers).expect("the numbers are JSON");
    for (name, runs) in PHASE3 {
        assert!(said.contains(name), "{name}: {said}");
        let values = numbers["results"][name]["runs"].as_array();
        assert_eq!(values.map(Vec::len), Some(runs), "{name}: {said}");
    }
    assert!(!said.contains("left out"), "{said}");
    let left = fs::read_dir(home.path()).expect("the home should be read");
    assert_eq!(left.count(), 0, "a home of the script is left");
}

/// Only the part about the proofs, because all of `phase3` takes many seconds.
#[test]
fn without_lake_the_script_says_that_the_proofs_were_left_out() {
    let home = TempHome::new();
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts");
    // PATH is emptied in Python, because `lake` can be in the same directory as `python3`.
    let program = "import os, sys; sys.path.insert(0, sys.argv[1]); import measure; \
                   os.environ['PATH'] = ''; measure.lean(None)";

    let output = home
        .command("python3")
        .args(["-B", "-c", program])
        .arg(scripts)
        .env("PATH", std::env::var("PATH").expect("PATH is set"))
        .output()
        .expect("python3 should run");

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(
        stdout_of(&output),
        "  formal/check.sh was left out, because there is no `lake`\n"
    );
}
