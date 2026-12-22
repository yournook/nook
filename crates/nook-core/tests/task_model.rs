//! The scripts in `formal/`, with which CI checks the proofs about the states of a task.
//! They run here with a fake `curl` and a fake `lake`, so no test needs Lean.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use nook_test_support::{TempHome, TestRepo, stderr_of, stdout_of, write_executable};

const TABLE_IN_RUST: &str = "crates/nook-core/src/transition.rs";

/// A repository with the scripts, and the fake programs that they find first.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        fs::create_dir(home.path().join("bin")).expect("the directory should be created");
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        for script in ["formal/ci.sh", "formal/check.sh"] {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let text = fs::read(root.join(script)).expect("the script exists");
            repo.write(script, text);
        }
        repo.write("formal/table.txt", "new run preparing\n");
        repo.write(TABLE_IN_RUST, "");
        repo.commit("initial commit");
        Self { home, repo }
    }

    /// The program `name` runs the shell script `text`.
    fn fake(&self, name: &str, text: &str) {
        let program = self.home.path().join("bin").join(name);
        write_executable(&program, &format!("#!/bin/sh\n{text}\n"));
    }

    fn record(&self) -> PathBuf {
        self.home.path().join("downloads")
    }

    fn run(&self, script: &str, args: &[&str]) -> Output {
        let bin = self.home.path().join("bin");
        let tools = std::env::var("PATH").expect("PATH is set");
        let mut command = self.home.command("bash");
        command.arg(self.repo.path().join(script)).args(args);
        command.env("PATH", format!("{}:{tools}", bin.display()));
        command.output().expect("bash should run")
    }

    /// Whether the script for CI downloads anything if it compares with `base`. A download
    /// fails, so the script then has to fail too.
    fn installs_lean(&self, base: &str) -> bool {
        let _ = fs::remove_file(self.record());
        let output = self.run("formal/ci.sh", &[base]);
        let installs = self.record().exists();
        assert_eq!(output.status.success(), !installs, "{}", stderr_of(&output));
        installs
    }
}

#[test]
fn ci_installs_lean_only_if_the_lean_files_or_the_table_in_rust_changed() {
    let fixture = Fixture::new();
    let record = fixture.record();
    fixture.fake("curl", &format!("touch '{}'; exit 7", record.display()));

    for (path, installs) in [
        ("README.md", false),
        ("crates/nook-core/src/task.rs", false),
        (TABLE_IN_RUST, true),
        ("formal/table.txt", true),
        ("formal/Nook/Rules.lean", true),
    ] {
        fixture.repo.write(path, "changed\n");
        fixture.repo.commit("a change");
        assert_eq!(fixture.installs_lean("HEAD^1"), installs, "{path}");
    }
    let unknown = "0123456789012345678901234567890123456789";
    assert!(fixture.installs_lean(unknown), "nobody knows what changed");
}

#[test]
fn the_check_fails_if_a_proof_an_axiom_or_the_file_is_wrong() {
    let fixture = Fixture::new();
    let lake = |build: i32, audit: i32, table: &str| {
        fixture.fake(
            "lake",
            &format!(
                "case \"$*\" in\n\
                 'build --wfail') exit {build} ;;\n\
                 'env lean --run Audit.lean') exit {audit} ;;\n\
                 'env lean --run WriteTable.lean') echo '{table}' ;;\n\
                 *) exit 9 ;;\n\
                 esac"
            ),
        );
        fixture.run("formal/check.sh", &[])
    };

    let output = lake(0, 0, "new run preparing");
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(!lake(1, 0, "new run preparing").status.success());
    assert!(!lake(0, 1, "new run preparing").status.success());
    let old = lake(0, 0, "new run queued");
    assert!(!old.status.success());
    assert!(stdout_of(&old).contains("+new run queued"), "{old:?}");
    assert!(stderr_of(&old).contains("table.txt is old"), "{old:?}");
}
