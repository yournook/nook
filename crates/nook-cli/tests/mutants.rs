//! The gate for mutation testing that `nook init` writes as a comment for a Rust
//! project, and the script that runs the mutation tests of this repository, with the real
//! `cargo mutants`.
//!
//! The tests are ignored unless they are asked for, because they need `cargo-mutants`. CI installs a
//! pinned version of it.

#[path = "common/cargo.rs"]
mod cargo;
mod common;

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Output;

use cargo::{tools, write_small_crate};
use common::StopDaemon;
use nook_core::service::init::Preset;
use nook_test_support::{FakeAgent, TempHome, TestRepo, stderr_of, stdout_of};
use serde_json::Value;

/// What the agent adds, without and with a test.
const FUNCTION: &str = "pub fn triple(x: i32) -> i32 {\n    x * 3\n}\n";
const TEST: &str = "\n#[test]\nfn triples() {\n    assert_eq!(triple(2), 6);\n}\n";

#[test]
#[ignore = "needs cargo-mutants: cargo install cargo-mutants --locked"]
fn a_function_without_a_test_needs_review_and_one_with_a_test_passes() {
    let rust = Preset::named("rust").expect("there is such a kind");
    let gate = rust.review_gate.expect("Rust has the gate");
    for (added, exit_code, state) in [
        (FUNCTION.to_owned(), 6, "needs_review"),
        (format!("{FUNCTION}{TEST}"), 0, "passed"),
    ] {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        write_small_crate(&repo);
        let agent = FakeAgent::new()
            .write("src/lib.rs", &added)
            .write_to(home.path());
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"cargo test\"\n{gate}\n{}",
            agent.path().display(),
            tools(""),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let _stop = StopDaemon(&home);
        let nook = |args: &[&str]| {
            home.command(env!("CARGO_BIN_EXE_nook"))
                .args(args)
                .current_dir(repo.path())
                .output()
                .expect("nook should run")
        };

        let run = nook(&["run", "a prompt", "--wait"]);

        let log = stdout_of(&nook(&["task", "log", "1", "mutants"]));
        let shown = format!("{}{}{log}", stdout_of(&run), stderr_of(&run));
        assert_eq!(run.status.code(), Some(exit_code), "{shown}");
        let json: Value = serde_json::from_slice(&nook(&["status", "1", "--json"]).stdout)
            .expect("the output is JSON");
        let task = &json["task"];
        assert_eq!(task["state"], state, "{shown}");
        assert_eq!(task["checks"][1]["on_fail"], "review");
        let missed = log
            .lines()
            .any(|line| line.contains("MISSED") && line.contains("triple"));
        assert_eq!(missed, state == "needs_review", "{shown}");
        if missed {
            assert_eq!(task["checks"][1]["exit_code"], 2);
            let text = stdout_of(&nook(&["status", "1"]));
            assert!(text.contains("logs/1/check-2.{stdout,stderr}"), "{text}");
        }
        let files = home.nook_dir().join("projects/app/logs/1/check-2.files");
        assert!(files.join("mutants.out").is_dir(), "{shown}");

        let clean = nook(&["task", "clean", "1"]);
        assert!(clean.status.success(), "{}", stderr_of(&clean));
        assert!(!home.nook_dir().join("worktrees/app/nook-1").exists());
        // The files stay with the logs and go with them.
        assert!(fs::exists(&files).expect("the path should be checked"));
        let deleted = nook(&["task", "delete-logs", "1"]);
        assert!(deleted.status.success(), "{}", stderr_of(&deleted));
        assert!(!fs::exists(&files).expect("the path should be checked"));
    }
}

/// What a change adds to nook-core. `forgotten` is what no test notices.
const CORE: &str = "\
pub mod other;

pub fn double(x: i32) -> i32 {
    x * 2
}

pub fn triple(x: i32) -> i32 {
    x * 3
}

pub fn forgotten(x: i32) -> bool {
    x > 7
}

pub fn small(all: &[i32]) -> impl Iterator<Item = i32> {
    all.iter().copied().filter(|x| *x < 3)
}

pub struct Opaque(i32);

pub fn opaque() -> Opaque {
    Opaque(4)
}

pub const fn four() -> bool {
    2 > 1
}

#[cfg(target_os = \"none\")]
pub fn elsewhere() -> bool {
    true
}

#[test]
fn doubles() {
    assert_eq!(double(3), 6);
    assert!(four());
    assert_eq!(opaque().0, 4);
}

#[test]
fn keeps_the_small() {
    assert_eq!(small(&[1, 2, 3, 4]).collect::<Vec<_>>(), [1, 2]);
}
";

/// A second file, whose lines move once those of the mutants are in it.
const OTHER: &str = "\
pub fn is_one(x: i32) -> bool {
    x == 1
}

#[test]
fn knows_one() {
    assert!(is_one(1) && !is_one(0));
}
";

/// A program that only runs `triple`, and its test, which starts it as nook starts its daemon: with
/// no environment and in a group of its own.
const CLI: &str = "fn main() {\n    println!(\"{}\", nook_core::triple(2));\n}\n";
const CLI_TEST: &str = "\
use std::os::unix::process::CommandExt as _;

#[test]
fn triples() {
    let mut program = std::process::Command::new(env!(\"CARGO_BIN_EXE_nook\"));
    let output = program.env_clear().process_group(0).output().unwrap();
    assert_eq!(output.stdout, b\"6\\n\");
}
";

/// A workspace with two small packages that have the names of those in this repository. The branch
/// `change` is checked out and adds the code above to `main`.
fn small_workspace(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    let workspace = "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"3\"\n\
         [workspace.lints.rust]\nunsafe_code = \"deny\"\n";
    repo.write("Cargo.toml", workspace);
    repo.write(".gitignore", "target\nmutants.out\n");
    for (package, more) in [
        ("nook-core", ""),
        (
            "nook-cli",
            "[[bin]]\nname = \"nook\"\npath = \"src/main.rs\"\n\
             [dependencies]\nnook-core = { path = \"../nook-core\" }\n",
        ),
    ] {
        let manifest = format!(
            "[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             [lints]\nworkspace = true\n{more}"
        );
        repo.write(format!("crates/{package}/Cargo.toml"), manifest);
    }
    let lock = "version = 4\n\n\
         [[package]]\nname = \"nook-cli\"\nversion = \"0.1.0\"\n\
         dependencies = [\n \"nook-core\",\n]\n\n\
         [[package]]\nname = \"nook-core\"\nversion = \"0.1.0\"\n";
    repo.write("Cargo.lock", lock);
    repo.write("crates/nook-core/src/lib.rs", "");
    repo.write("crates/nook-cli/src/main.rs", "fn main() {}\n");
    repo.commit("initial commit");
    repo.git(&["checkout", "-q", "-b", "change"]);
    repo.write("crates/nook-core/src/lib.rs", CORE);
    repo.write("crates/nook-core/src/other.rs", OTHER);
    repo.write("crates/nook-cli/src/main.rs", CLI);
    repo.write("crates/nook-cli/tests/program.rs", CLI_TEST);
    repo.commit("a change");
    repo
}

/// Runs `scripts/mutants.py` in `repo`, with the Cargo of this machine.
fn try_mutants(home: &TempHome, repo: &TestRepo) -> Output {
    let real_home = env::home_dir().expect("there is a home directory");
    let directory = |name: &str, default: &str| {
        env::var_os(name).map_or_else(|| real_home.join(default), Into::into)
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/mutants.py");
    home.command(script)
        .args(["main", "--jobs", "2"])
        .env("CARGO_HOME", directory("CARGO_HOME", ".cargo"))
        .env("RUSTUP_HOME", directory("RUSTUP_HOME", ".rustup"))
        .env("NOOK_TEST_TMP", home.path())
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .current_dir(repo.path())
        .output()
        .expect("the script should run")
}

#[test]
#[ignore = "needs cargo-mutants: cargo install cargo-mutants --locked"]
fn one_build_tells_which_mutants_the_tests_notice() {
    let home = TempHome::new();
    let repo = small_workspace(&home);

    let output = try_mutants(&home, &repo);

    let shown = format!("{}{}", stdout_of(&output), stderr_of(&output));
    assert_eq!(output.status.code(), Some(1), "{shown}");
    let lines = |start: &str| -> Vec<&str> {
        let lines = shown.lines();
        lines.filter(|line| line.starts_with(start)).collect()
    };
    let caught = lines("caught ").join("\n");
    // The last one is only noticed by the test of another package, in a process that it starts.
    for name in ["double", "small", "is_one", "triple"] {
        assert!(caught.contains(name), "{name}: {shown}");
    }
    let missed = lines("- `");
    let (forgotten, others): (Vec<&str>, Vec<&str>) = missed
        .into_iter()
        .partition(|line| line.contains("forgotten"));
    assert_ne!(forgotten.len(), 0, "{shown}");
    for (name, why) in [
        ("four", "the function is const"),
        ("elsewhere", "this system does not compile it"),
    ] {
        let mut of = others.iter().filter(|line| line.contains(name));
        assert!(of.next().is_some_and(|line| line.ends_with(why)), "{shown}");
    }
    let table = shown
        .lines()
        .find(|line| line.starts_with("| ") && line.contains('1'));
    let table: Vec<_> = table.expect("there is a table").split(" | ").collect();
    let [_, _, missed_count, unviable, left_out, _] = table[..] else {
        panic!("{shown}");
    };
    assert_eq!(missed_count, forgotten.len().to_string(), "{shown}");
    assert_eq!(unviable, "1", "`Opaque` has no `Default`: {shown}");
    assert_eq!(left_out, others.len().to_string(), "{shown}");
    assert_eq!(repo.git(&["status", "--porcelain"]), "");

    // The next run builds only what has changed since.
    repo.write(
        "crates/nook-cli/tests/forgotten.rs",
        "#[test]\nfn is_above_7() {\n    \
         assert_eq!([6, 7, 8].map(nook_core::forgotten), [false, false, true]);\n}\n",
    );
    let output = try_mutants(&home, &repo);
    let shown = format!("{}{}", stdout_of(&output), stderr_of(&output));
    assert!(output.status.success(), "{shown}");
}

/// Code in which few tests get to each place.
const PLACES: &str = "\
pub fn place(x: Option<i32>, loud: bool) -> i32 {
    let Some(x) = x else {
        return 0;
    };
    if x > 100 && x < 200 {
        return 1;
    }
    match x {
        7 => 2,
        n if n > 50 => 3,
        _ if !loud => 4,
        _ => 5,
    }
}

pub fn turned(x: i32) -> i32 {
    let turned = !x;
    turned
}

#[test]
fn gets_there() {
    assert_eq!(turned(4), -5);
}
";

#[test]
#[ignore = "needs cargo-mutants: cargo install cargo-mutants --locked"]
fn a_mutant_is_tried_only_with_the_tests_that_get_to_its_place() {
    let home = TempHome::new();
    let repo = small_workspace(&home);
    let mut code = PLACES.to_owned();
    for (name, x, loud, result) in [
        ("nothing", "None", true, 0),
        ("large", "Some(150)", true, 1),
        ("seven", "Some(7)", true, 2),
        ("sixty", "Some(60)", true, 3),
        ("quiet", "Some(1)", false, 4),
        ("loud", "Some(1)", true, 5),
    ] {
        let checks = format!("assert_eq!(place({x}, {loud}), {result});");
        writeln!(code, "#[test]\nfn {name}() {{\n    {checks}\n}}").expect("a text takes it");
    }
    repo.write("crates/nook-core/src/lib.rs", code);
    repo.write("crates/nook-cli/src/main.rs", "fn main() {}\n");
    repo.write("crates/nook-cli/tests/program.rs", "");

    let output = try_mutants(&home, &repo);

    let shown = format!("{}{}", stdout_of(&output), stderr_of(&output));
    // A number of tests for each mutant, such as in "caught NAME: TEST (2 of 5 tests, 0.1 s)".
    let tests_of = |mutant: &str| -> Vec<&str> {
        let lines = shown.lines().filter(|line| line.contains(mutant));
        let ends = lines.filter_map(|line| line.rsplit_once(" of ")?.1.split_once(" tests, "));
        ends.map(|(count, _)| count).collect()
    };
    for (mutant, count) in [
        (":2:5: replace place -> i32 with 1", "6"),
        ("5:10: replace > with <", "5"),
        ("5:16: replace && with ||", "5"),
        ("5:21: replace < with ==", "1"),
        ("delete match arm 7 in place", "1"),
        ("replace match guard n > 50 with true", "3"),
        ("replace match guard !loud with false", "2"),
        ("delete ! in place", "2"),
        // `false | !x` does not compile for a number, so there it is any test of the function.
        ("delete ! in turned", "1"),
    ] {
        assert_eq!(tests_of(mutant), [count], "{mutant}: {shown}");
    }
    assert!(shown.contains(", 1 functions are one place"), "{shown}");
    assert!(!shown.contains("Failed without a mutant"), "{shown}");
}
