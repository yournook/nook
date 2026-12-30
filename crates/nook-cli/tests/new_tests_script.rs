//! Tests of `scripts/new-tests.sh`, which runs new tests several times, with a fake `cargo`
//! that only prints what it was asked for.

use std::process::Output;

use nook_test_support::{TempHome, TestRepo, stderr_of, stdout_of, write_executable};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/new-tests.sh");
const FILE: &str = "crates/nook-core/src/tests.rs";
const OLD: &str = "#[test]\nfn is_old() {\n    a();\n}\n";

/// A repository whose `main` has one test.
fn repo(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write(FILE, OLD);
    repo.commit("initial commit");
    repo
}

fn run(home: &TempHome, repo: &TestRepo, arguments: &[&str]) -> Output {
    let bin = home.path().join("bin");
    std::fs::create_dir_all(&bin).expect("the directory should be created");
    write_executable(&bin.join("cargo"), "#!/bin/sh\necho \"$@\"\n");
    let tools = std::env::var("PATH").expect("PATH is set");
    home.command(SCRIPT)
        .args(arguments)
        .env("PATH", format!("{}:{tools}", bin.display()))
        .current_dir(repo.path())
        .output()
        .expect("the script should run")
}

#[test]
fn only_new_tests_run_several_times() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.git(&["switch", "-qc", "work"]);
    // One before the old one, one that got another name, a helper, and one in another crate.
    repo.write(
        FILE,
        format!(
            "#[test]\n#[should_panic]\nfn is_new() {{\n    b();\n}}\n\n{OLD}\nfn helps() {{}}\n"
        ),
    );
    repo.write(
        "crates/nook-cli/tests/a.rs",
        "    #[test]\n    fn is_there() {}\n",
    );
    repo.git(&["add", "-A"]);
    let run = run(&home, &repo, &["main", "4"]);
    let said = stdout_of(&run);
    assert!(run.status.success(), "{}", stderr_of(&run));
    assert!(said.contains("runs 2 new tests 4 times"), "{said}");
    assert!(said.contains("--stress-count 4 "), "{said}");
    assert!(
        said.contains("(package(=nook-core) & test(/(^|::)(is_new)$/))"),
        "{said}"
    );
    assert!(
        said.contains("(package(=nook-cli) & test(/(^|::)(is_there)$/))"),
        "{said}"
    );
}

#[test]
fn a_test_with_another_name_is_new_and_a_moved_one_is_not() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.git(&["switch", "-qc", "work"]);
    repo.git(&["rm", "-q", FILE]);
    repo.write("crates/nook-core/src/moved/tests.rs", OLD);
    repo.commit("move it");
    let moved = run(&home, &repo, &["main"]);
    assert_eq!(stdout_of(&moved), "no test is new since main\n");

    repo.write(
        "crates/nook-core/src/moved/tests.rs",
        OLD.replace("is_old", "is_renamed"),
    );
    let renamed = stdout_of(&run(&home, &repo, &["main"]));
    assert!(renamed.contains("runs 1 new tests 3 times"), "{renamed}");
    assert!(renamed.contains("(is_renamed)"), "{renamed}");
}
