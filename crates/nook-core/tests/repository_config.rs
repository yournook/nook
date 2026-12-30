//! The `nook.toml` of this repository, with which Nook is developed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use nook_core::records::config::{self, Config, ConfigFile, Settings};
use nook_test_support::git;

/// The commands that only CI runs.
const ONLY_IN_CI: [&str; 20] = [
    // Starts a daemon for each case, and would slow down every task.
    "cargo test -p nook-cli --test all --locked e2e_script -- --ignored --nocapture",
    // The gate "test" in three parts at the same time. The nightly run on macOS has it whole.
    "cargo install \"cargo-nextest@$CARGO_NEXTEST_VERSION\" --locked",
    "scripts/test-with-unwritable-home.sh --partition \"slice:$PART/3\"",
    "test \"$LINT $TEST\" = \"success success\"",
    // The mutation tests, which are too slow for the machine of a developer.
    "cargo install \"cargo-mutants@$CARGO_MUTANTS_VERSION\" \"cargo-nextest@$CARGO_NEXTEST_VERSION\" --locked",
    "mkdir mutants-list && scripts/mutants.sh 'HEAD^1' --list > mutants-list/mutants.txt",
    "bash scripts/mutants-ci.sh earlier before",
    "bash scripts/mutants-ci.sh keep mutants-list before",
    "bash scripts/mutants-ci.sh shards mutants-list/to-try.txt >> \"$GITHUB_OUTPUT\"",
    "scripts/mutants.sh 'HEAD^1' --skip-unchanged --list",
    "scripts/mutants.sh 'HEAD^1' --only-unchanged --partition \"slice:$PART/2\"",
    "bash scripts/mutants-ci.sh try 'HEAD^1' \"$RUNNER_TEMP/mutants-list\" \"$SHARD\"",
    "bash scripts/mutants-ci.sh caught-by mutants.out > mutants.out/caught-by.txt",
    "bash scripts/mutants-ci.sh report results \"$LISTED\" \"$UNCHANGED\" \"$TRIED\" | tee \"$GITHUB_STEP_SUMMARY\"",
    // Needs an installed cargo-mutants.
    "cargo test -p nook-cli --test mutants --locked -- --ignored",
    // Needs the oldest supported toolchain.
    "cargo check --workspace --all-targets --locked",
    // Writes to GitHub.
    "bash scripts/nightly-failure.sh \"$GITHUB_RUN_ID\"",
    // Replaces the Git of the machine.
    "bash scripts/oldest-git.sh 2.43",
    WITH_THE_OLDEST_GIT,
    // Needs Lean, which nobody has to install to work on Nook.
    "bash formal/ci.sh \"$BASE\"",
];

/// The tests that run with the oldest Git that Nook supports.
const WITH_THE_OLDEST_GIT: &str = "cargo test -p nook-cli -p nook-core -p nook-presets --locked";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> Config {
    let text = fs::read_to_string(root().join("nook.toml")).expect("there is a nook.toml");
    let settings = Settings::parse(ConfigFile::Project, &text).expect("the nook.toml is valid");
    config::merge(Settings::default(), settings)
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
fn the_gates_are_the_commands_of_ci() {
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
    let mut expected: Vec<&str> = config
        .gates
        .iter()
        .map(|gate| gate.command.as_str())
        .chain(ONLY_IN_CI)
        .collect();
    in_ci.sort_unstable();
    // The jobs for Linux and macOS run the same commands.
    in_ci.dedup();
    expected.sort_unstable();
    assert_eq!(in_ci, expected);
}

/// Otherwise nobody would find out that a crate does not work with it.
#[test]
fn every_crate_that_starts_git_is_tested_with_the_oldest_one() {
    fn starts_git(dir: &Path) -> bool {
        let entries = fs::read_dir(dir).expect("the directory is readable");
        let mut paths = entries.map(|entry| entry.expect("the entry is readable").path());
        paths.any(|path| {
            if path.is_dir() {
                return starts_git(&path);
            }
            let text = fs::read_to_string(&path).unwrap_or_default();
            // The word alone is also in texts, such as those that nook-shell takes apart.
            ["Command::new(\"git\")", "TestRepo::init("]
                .iter()
                .any(|start| text.contains(start))
        })
    }

    let mut names = Vec::new();
    for entry in fs::read_dir(root().join("crates")).expect("there are crates") {
        let package = entry.expect("the entry is readable").path();
        let name = package
            .file_name()
            .expect("it has a name")
            .to_string_lossy();
        // It only helps other tests.
        let is_part_of_nook = name != "nook-test-support";
        let tests = package.join("tests");
        let in_tests = tests.is_dir() && starts_git(&tests);
        if is_part_of_nook && (in_tests || starts_git(&package.join("src"))) {
            names.push(name.into_owned());
        }
    }
    names.sort_unstable();
    let words: Vec<_> = WITH_THE_OLDEST_GIT.split(' ').collect();
    let tested = words.windows(2).filter(|pair| pair[0] == "-p");
    let tested: Vec<_> = tested.map(|pair| pair[1]).collect();
    assert_eq!(tested, names);
}

/// Otherwise nobody would find out that no test notices wrong code in there.
#[test]
fn the_mutation_tests_leave_out_only_what_is_decided() {
    let read = |path: &Path| fs::read_to_string(root().join(path)).expect("the file exists");
    let script = read(Path::new("scripts/mutants.sh"));
    let words: Vec<_> = script.split_whitespace().collect();
    let left_out = words.windows(2).filter(|pair| pair[0] == "--exclude");
    let left_out: Vec<_> = left_out.map(|pair| Path::new(pair[1])).collect();
    assert_ne!(left_out.len(), 0, "the script leaves out nothing");
    assert!(!script.contains("--exclude="), "{script}");
    // The first two are noticed by a test, but it then kills every process of the user, and the run
    // too. The others never showed a fault, see the script.
    let patterns = script.lines().map(str::trim);
    let patterns: Vec<_> = patterns
        .filter(|line| line.contains("--exclude-re"))
        .collect();
    assert_eq!(
        patterns,
        [
            r"--exclude-re 'replace ProcessGroup::(has|reaches) -> bool with true' \",
            r"--exclude-re 'replace == with != in ProcessGroup::(has|reaches)' \",
            r#"--exclude-re 'with (String::new\(\)|"xyzzy"\.into\(\)|""|"xyzzy")' \"#,
            r"--exclude-re 'impl (fmt::)?(Display|Debug) for' \",
            r"--exclude-re 'replace [-+*/%]=? with ' \",
            r"--exclude-re 'delete field ' \",
        ]
    );
    // What decides about a task, a process, a file, or a request is tried.
    let shown = script
        .split_once("\nshown=(\n")
        .expect("the list is there")
        .1;
    let shown = shown.split_once("\n)").expect("the list ends").0;
    for path in shown.lines().map(|line| line.trim().trim_matches('\'')) {
        let name = path.trim_end_matches("/**");
        assert!(root().join(name).exists(), "{path}");
        assert!(!name.ends_with("/src"), "{path} is too wide");
        let decides = [
            "nook-client",
            "nook-shell",
            "nook-agent",
            "nook-test-reader",
            "scheduler",
            "store",
            "judgment",
            "transition",
        ];
        assert!(!decides.iter().any(|word| name.contains(word)), "{path}");
    }
    for file in left_out
        .into_iter()
        .filter(|file| file.starts_with("crates"))
    {
        assert!(root().join(file).is_file(), "{}", file.display());
        // `system/left/macos.rs` is a module of `left.rs`, and `src/locked.rs` one of `src/lib.rs`.
        let parent = file.parent().expect("it is in a directory");
        let name = file.file_stem().expect("it has a name").display();
        let declared = format!("#[cfg(not(target_os = \"linux\"))]\nmod {name};\n");
        let module = if parent.ends_with("src") {
            parent.join("lib.rs")
        } else {
            parent.with_extension("rs")
        };
        let module = read(&module);
        assert!(module.contains(&declared), "{}", file.display());
    }
}

#[test]
fn the_release_workflow_names_actions_by_commit_and_lets_one_job_write() {
    let path = root().join(".github/workflows/release.yml");
    let workflow = fs::read_to_string(path).expect("the workflow exists");
    let lines = || {
        workflow
            .lines()
            .map(|line| line.trim_start_matches([' ', '-']))
    };

    let actions: Vec<_> = lines()
        .filter_map(|line| line.strip_prefix("uses: "))
        .collect();
    assert_ne!(actions.len(), 0, "the workflow uses no action");
    for action in actions {
        let (_, commit) = action.split_once('@').expect("the action has a version");
        let commit = commit.split(' ').next().unwrap_or_default();
        assert!(
            commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "{action} is not named by its commit"
        );
    }
    assert!(workflow.contains("\npermissions: {}\n"), "{workflow}");
    let writes: Vec<_> = lines().filter(|line| line.contains(": write")).collect();
    assert_eq!(writes, ["contents: write"]);
}

#[test]
fn the_licenses_are_collected_for_the_targets_of_the_release() {
    let read = |path: &str| fs::read_to_string(root().join(path)).expect("the file exists");
    let workflow = read(".github/workflows/release.yml");
    let mut built: Vec<_> = workflow
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("- target: "))
        .collect();
    let settings: toml::Table = read("scripts/about.toml").parse().expect("it is TOML");
    let targets = settings["targets"].as_array().expect("there are targets");
    let mut targets: Vec<_> = targets.iter().filter_map(toml::Value::as_str).collect();
    built.sort_unstable();
    targets.sort_unstable();
    assert_eq!(targets, built);
}

/// Otherwise only the workflow of a release would find it.
#[test]
fn the_licenses_name_every_crate_with_c_code() {
    let read = |path: &str| fs::read_to_string(root().join(path)).expect("the file exists");
    let lock: toml::Table = read("Cargo.lock").parse().expect("it is TOML");
    let script = read("scripts/licenses.py");
    let packages = lock["package"].as_array().expect("there are packages");
    let builds_c = |package: &&toml::Value| {
        let dependencies = package.get("dependencies").and_then(toml::Value::as_array);
        dependencies.is_some_and(|all| all.iter().any(|one| one.as_str() == Some("cc")))
    };
    let names: Vec<_> = packages
        .iter()
        .filter(builds_c)
        .filter_map(|package| package["name"].as_str())
        // Only for WebAssembly.
        .filter(|name| *name != "sqlite-wasm-rs")
        .collect();
    assert!(names.contains(&"libsqlite3-sys"), "{names:?}");
    for name in names {
        assert!(
            script.contains(&format!("\n    \"{name}\": [")),
            "C_CODE in scripts/licenses.py does not name {name}"
        );
    }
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

/// The clients of the daemon and what they share with it, with what none of them may depend on, also
/// not in their tests. Otherwise a change to the daemon rebuilds them, and a client could read the
/// database or the files of the daemon, which can be on another machine.
const WITHOUT_THE_DAEMON: ([&str; 3], [&str; 3]) = (
    ["nook-protocol", "nook-client", "nook-tui"],
    ["nook-core", "rusqlite", "tokio"],
);

/// What reaches files, processes, and the system. Nothing in `nook-protocol` does.
const REACHES_THE_SYSTEM: [&str; 4] = ["nix", "pty-process", "rustix", "tempfile"];

/// The packages of a lock file, each with what it depends on. A lock file does not tell what is only
/// for tests.
fn dependencies_in(lock: &str) -> BTreeMap<String, Vec<String>> {
    let lock: toml::Table = lock.parse().expect("it is TOML");
    let packages = lock["package"].as_array().expect("there are packages");
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for package in packages {
        let name = package["name"].as_str().expect("it has a name");
        let on = package.get("dependencies").and_then(toml::Value::as_array);
        let on = on.into_iter().flatten().filter_map(toml::Value::as_str);
        // With several versions of a package, its version follows the name.
        let on = on.filter_map(|on| on.split(' ').next()).map(str::to_owned);
        all.entry(name.to_owned()).or_default().extend(on);
    }
    all
}

/// The way from the package `from` to one of `to`, if it depends on one.
fn way_to(all: &BTreeMap<String, Vec<String>>, from: &str, to: &[&str]) -> Option<Vec<String>> {
    let mut ways = vec![vec![from.to_owned()]];
    let mut seen = BTreeSet::new();
    while let Some(way) = ways.pop() {
        let last = way.last().expect("a way has a beginning");
        if way.len() > 1 && to.contains(&last.as_str()) {
            return Some(way);
        }
        if seen.insert(last.clone()) {
            let on = all.get(last).unwrap_or_else(|| panic!("no package {last}"));
            ways.extend(
                on.iter()
                    .map(|on| [way.as_slice(), std::slice::from_ref(on)].concat()),
            );
        }
    }
    None
}

#[test]
fn no_client_depends_on_the_daemon() {
    let lock = fs::read_to_string(root().join("Cargo.lock")).expect("the file exists");
    let mut all = dependencies_in(&lock);
    // The terminal for the tests, which has tokio.
    let for_tests = all.get_mut("nook-test-support").expect("it is there");
    for_tests.retain(|on| on != "pty-process");
    let (clients, forbidden) = WITHOUT_THE_DAEMON;
    for client in clients {
        assert_eq!(way_to(&all, client, &forbidden), None);
    }
    // `scripts/test-with-unwritable-home.sh` leaves out the unit tests of nook-core for a change of
    // these alone.
    let of_the_core = ["nook-cli", "nook-client", "nook-tui"];
    assert_eq!(way_to(&all, "nook-core", &of_the_core), None);
    let own = &all["nook-protocol"];
    for name in REACHES_THE_SYSTEM {
        assert!(!own.iter().any(|on| on == name), "nook-protocol has {name}");
    }
    // So the names above are those of packages that there are.
    for name in forbidden.iter().chain(&REACHES_THE_SYSTEM) {
        assert!(way_to(&all, "nook-cli", &[name]).is_some(), "{name}");
    }
}

#[test]
fn a_way_to_the_daemon_is_found_through_other_packages() {
    let lock = r#"
        [[package]]
        name = "client"
        dependencies = ["helper 0.2.0", "serde"]

        [[package]]
        name = "helper"
        dependencies = ["client", "core"]

        [[package]]
        name = "serde"

        [[package]]
        name = "core"
        dependencies = ["serde"]
    "#;
    let all = dependencies_in(lock);
    let way = way_to(&all, "client", &["core"]).expect("there is one");
    assert_eq!(way, ["client", "helper", "core"]);
    assert_eq!(way_to(&all, "core", &["client", "core"]), None);
}

/// The parts of `std` and the methods with which `code` could reach files, processes, or another
/// machine, or wait. They need no dependency.
fn reached_in(code: &str) -> Vec<&'static str> {
    let parts = ["fs", "process", "net", "thread", "os", "Instant"];
    let methods = [
        ".exists(",
        ".try_exists(",
        ".is_file(",
        ".is_dir(",
        ".metadata(",
        ".symlink_metadata(",
        ".canonicalize(",
        ".read_dir(",
        ".read_link(",
        "SystemTime::now(",
    ];
    let lines = code
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    let code = lines.collect::<Vec<_>>().join("\n");
    // From each `std::` to the end of the path, or of the paths in braces.
    let after_std = code.split("std::").skip(1);
    let paths = after_std.map(|rest| rest.split([';', '(']).next().unwrap_or(rest));
    let is_in_a_word = |char: char| char.is_alphanumeric() || char == '_';
    let words: BTreeSet<_> = paths
        .flat_map(|path| path.split(|char| !is_in_a_word(char)))
        .collect();
    let parts = parts.into_iter().filter(|part| words.contains(part));
    let methods = methods.into_iter().filter(|call| code.contains(call));
    parts.chain(methods).collect()
}

#[test]
fn nothing_in_nook_protocol_reaches_a_file_or_a_process() {
    let mut directories = vec![root().join("crates/nook-protocol/src")];
    let (mut read, mut found) = (0, Vec::new());
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).expect("the directory is there") {
            let path = entry.expect("the entry is readable").path();
            if path.is_dir() {
                directories.push(path);
            } else if path.file_name().is_some_and(|name| name != "tests.rs") {
                let code = fs::read_to_string(&path).expect("the file is text");
                read += 1;
                let reached = reached_in(&code).into_iter();
                found.extend(reached.map(|what| format!("{}: {what}", path.display())));
            }
        }
    }
    assert!(read > 100, "only {read} files were read");
    assert!(
        found.is_empty(),
        "this belongs in nook-core, or in the client that needs it:\n{}",
        found.join("\n")
    );
}

#[test]
fn a_way_to_a_file_or_a_process_is_found_however_it_is_written() {
    for (code, reached) in [
        ("use std::fs;", vec!["fs"]),
        (
            "use std::{\n    fmt,\n    process::Command,\n};",
            vec!["process"],
        ),
        ("fn f() { std::thread::sleep(PAUSE) }", vec!["thread"]),
        ("use std::time::{Duration, Instant};", vec!["Instant"]),
        ("fn f() { path.metadata().is_ok() }", vec![".metadata("]),
        ("/// As `std::fs` does.\nuse std::time::Duration;", vec![]),
        ("use std::fmt;\nstruct A { fs: B, process: C }", vec![]),
    ] {
        assert_eq!(reached_in(code), reached, "{code}");
    }
}
