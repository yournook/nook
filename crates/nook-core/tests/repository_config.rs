//! The `nook.toml` of this repository, with which Nook is developed.

use std::fs;
use std::path::{Path, PathBuf};

use nook_core::config::{Config, ConfigFile, OnFail, Settings};
use nook_test_support::{TempHome, git, stderr_of, stdout_of, write_executable};

/// The commands that only CI runs.
const ONLY_IN_CI: [&str; 5] = [
    // The gate "test" in parts, which run at the same time.
    "scripts/test-with-unwritable-home.sh --part ${{ matrix.part }}",
    // The gate "mutants" needs an installed cargo-mutants, and CI tests it.
    "cargo install cargo-mutants --version \"=$CARGO_MUTANTS_VERSION\" --locked",
    "cargo test -p nook-cli --test mutants --locked -- --ignored",
    // Needs the oldest supported toolchain.
    "cargo check --workspace --all-targets --locked",
    // Needs Lean, which nobody has to install to work on Nook.
    "bash formal/ci.sh \"$BASE\"",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> Config {
    let text = fs::read_to_string(root().join("nook.toml")).expect("there is a nook.toml");
    let settings = Settings::parse(ConfigFile::Project, &text).expect("the nook.toml is valid");
    Config::merge(Settings::default(), settings)
}

#[test]
fn every_protected_or_risky_path_matches_a_tracked_file() {
    // `cargo mutants` runs the tests in a copy of the files without Git.
    if !root().join(".git").exists() {
        return;
    }
    let files = git(&root(), &["ls-files", "-z"]);
    let config = config();
    let protected = config.protect.iter().flat_map(|rule| &rule.paths);
    let risky = config.risk.iter().flat_map(|rule| &rule.paths);
    let patterns: Vec<_> = protected.chain(risky).collect();
    assert_ne!(patterns.len(), 0, "no path is protected or risky");
    for pattern in patterns {
        assert!(
            files.split('\0').any(|file| pattern.matches(file)),
            "{pattern} matches no tracked file"
        );
    }
}

#[test]
fn every_clippy_toml_is_protected() {
    if !root().join(".git").exists() {
        return;
    }
    let files = git(&root(), &["ls-files", "-z"]);
    let lints: Vec<_> = files
        .split('\0')
        .filter(|file| file.ends_with("clippy.toml"))
        .collect();
    assert_ne!(lints.len(), 0, "no crate has a clippy.toml");
    let config = config();
    for file in lints {
        let mut patterns = config.protect.iter().flat_map(|rule| &rule.paths);
        assert!(
            patterns.any(|pattern| pattern.matches(file)),
            "{file} is not protected"
        );
    }
}

#[test]
fn the_gates_that_fail_a_task_are_the_commands_of_ci() {
    let workflow = fs::read_to_string(root().join(".github/workflows/ci.yml")).expect("CI exists");
    let mut in_ci: Vec<&str> = workflow
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .trim_start_matches("- ")
                .strip_prefix("run: ")
        })
        .collect();
    let config = config();
    let gates = config
        .gates
        .iter()
        .filter(|gate| gate.on_fail == OnFail::Fail);
    let mut expected: Vec<&str> = gates
        .map(|gate| gate.command.as_str())
        .chain(ONLY_IN_CI)
        .collect();
    in_ci.sort_unstable();
    expected.sort_unstable();
    assert_eq!(in_ci, expected);
}

/// The arguments that the script for the tests gives to `cargo` for a part.
fn cargo_arguments(part: &str) -> Vec<String> {
    let home = TempHome::new();
    let bin = home.path().join("bin");
    fs::create_dir(&bin).expect("the directory should be created");
    write_executable(&bin.join("cargo"), "#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
    let tools = std::env::var("PATH").expect("PATH is set");
    let output = home
        .command(root().join("scripts/test-with-unwritable-home.sh"))
        .args(["--part", part])
        .env("PATH", format!("{}:{tools}", bin.display()))
        .output()
        .expect("the script should run");
    assert!(output.status.success(), "{part}: {}", stderr_of(&output));
    stdout_of(&output).lines().map(str::to_owned).collect()
}

/// `cargo test` runs the tests that match one of the names, and with `--skip` those
/// that match none, so the same names in both leave out no test and repeat none.
#[test]
fn the_parts_of_ci_run_every_test_exactly_once() {
    let workflow = fs::read_to_string(root().join(".github/workflows/ci.yml")).expect("CI exists");
    let parts: Vec<&str> = workflow
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("part: "))
        .collect();
    assert_eq!(parts, ["libraries", "cli-slow", "cli-rest"]);

    let libraries = "test --locked --workspace --exclude nook-platform-experiments \
                     --exclude nook-cli --";
    assert_eq!(cargo_arguments("libraries").join(" "), libraries);

    let of_cli = ["test", "--locked", "--package", "nook-cli", "--"];
    let slow = cargo_arguments("cli-slow");
    let names = slow.strip_prefix(&of_cli.map(str::to_owned)).expect("cli");
    assert_ne!(names.len(), 0, "without a name, every test would run");
    let skipped = names.iter().map(|name| format!("--skip={name}"));
    let rest: Vec<String> = of_cli
        .map(str::to_owned)
        .into_iter()
        .chain(skipped)
        .collect();
    assert_eq!(cargo_arguments("cli-rest"), rest);
}

/// A file that `tests/all/main.rs` does not name is not compiled, and its tests
/// never run.
#[test]
fn every_test_file_belongs_to_a_test_binary() {
    for name in ["nook-cli", "nook-core"] {
        let package = root().join("crates").join(name);
        let read = |path: &str| fs::read_to_string(package.join(path)).expect("the file exists");
        let (main, manifest) = (read("tests/all/main.rs"), read("Cargo.toml"));
        for entry in fs::read_dir(package.join("tests")).expect("there are tests") {
            let path = entry.expect("the entry is readable").path();
            if path.extension().is_some_and(|extension| extension == "rs") {
                let file = path.file_name().expect("the file has a name").display();
                assert!(
                    main.contains(&format!("#[path = \"../{file}\"]"))
                        || manifest.contains(&format!("path = \"tests/{file}\"")),
                    "{name}/tests/all/main.rs does not name {file}"
                );
            }
        }
    }
}
