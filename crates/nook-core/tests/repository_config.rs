use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use nook_core::records::config::{self, Config, ConfigFile, Settings};
use nook_test_support::git;

const ONLY_IN_CI: [&str; 19] = [
    // Starts a daemon for each case, too slow for every task.
    "cargo test -p nook-cli --test all --locked e2e_script -- --ignored --nocapture",
    "scripts/changed-parts.sh \"$BASE\" >> \"$GITHUB_OUTPUT\"",
    "test \"$CHANGES $LINT $E2E $TEST $GUI_TEST\" = \"success $CORE $CORE $CORE $GUI\"",
    // The graphical interface is a workspace of its own. Its app for the Mac needs a Mac.
    "cargo clippy --workspace --exclude nook-app --all-targets --locked -- -D warnings",
    "cargo test --workspace --exclude nook-app --locked",
    "cargo test --manifest-path ../Cargo.toml -p nook-words --locked --target-dir target",
    "cargo clippy -p nook-app --all-targets --locked -- -D warnings",
    "cargo test -p nook-app --locked",
    // The mutation tests are too slow for the machine of a developer.
    "cargo install \"cargo-mutants@$CARGO_MUTANTS_VERSION\" \"cargo-nextest@$CARGO_NEXTEST_VERSION\" --locked",
    "scripts/mutants.py build 'HEAD^1'",
    "scripts/mutants.py reach \"$PART/6\"",
    "scripts/mutants.py try \"$PART\"",
    "scripts/mutants.py report | tee \"$GITHUB_STEP_SUMMARY\"",
    // Needs an installed cargo-mutants.
    "cargo test -p nook-cli --test mutants --locked -- --ignored",
    // Writes to GitHub.
    "bash scripts/nightly-failure.sh \"$GITHUB_RUN_ID\"",
    // Replaces the Git of the machine.
    "bash scripts/oldest-git.sh 2.43",
    WITH_THE_OLDEST_GIT,
    // Needs Lean, which nobody has to install to work on Nook.
    "bash formal/ci.sh \"$BASE\"",
    // Needs Java, and takes minutes.
    "bash formal/tla/ci.sh \"$BASE\"",
];

/// Runs with the oldest Git that Nook supports.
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
        // CI runs the parts of a gate at the same time.
        .map(|command| {
            command
                .split_once(" --partition ")
                .map_or(command, |it| it.0)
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
    in_ci.dedup();
    expected.sort_unstable();
    assert_eq!(in_ci, expected);
}

/// Otherwise CI would leave out the checks of the graphical interface for a change that breaks it.
#[test]
fn ci_checks_the_graphical_interface_after_a_change_of_each_crate_that_it_uses() {
    let lock = fs::read_to_string(root().join("gui/Cargo.lock")).expect("the lock file exists");
    let script = fs::read_to_string(root().join("scripts/changed-parts.sh")).expect("it exists");
    let used: Vec<_> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|name| root().join("crates").join(name).exists())
        .collect();
    assert_ne!(
        used.len(),
        0,
        "the graphical interface uses no crate of nook"
    );
    for name in used {
        assert!(script.contains(&format!("crates/{name}/*")), "{name}");
    }
}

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

/// No test would notice wrong code in what they leave out.
#[test]
fn the_mutation_tests_leave_out_only_what_is_decided() {
    let read = |path: &Path| fs::read_to_string(root().join(path)).expect("the file exists");
    let script = read(Path::new("scripts/mutants.py"));
    let list = |name: &str| -> Vec<&str> {
        let (_, list) = script
            .split_once(&format!("\n{name} = [\n"))
            .expect("the list is there");
        let (list, _) = list.split_once("\n]").expect("the list ends");
        let paths = list.lines().map(|line| line.trim().trim_end_matches(','));
        paths.map(|path| path.trim_matches('"')).collect()
    };
    for path in list("SHOWN") {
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
    for file in list("ONLY_MACOS") {
        let file = Path::new(file);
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
    // A build script compiles this program, so Cargo does not tell the script about it.
    let waiter = "crates/nook-test-support/waiter.rs";
    let code = read(Path::new(waiter));
    let file = { code.split("#[path = \"../").nth(1) }.and_then(|rest| rest.split('"').next());
    let file = file.expect("it takes in a file of another package");
    let known = format!("\"crates/{file}\": \"{waiter}\"");
    assert!(script.contains(&known), "{known}");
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

/// See `paths/data_dir.rs` in `nook-protocol`. What the workflow builds without the mark, or what
/// the tests build with it, would not be what it says it is.
#[test]
fn only_the_build_of_the_release_workflow_is_marked_as_a_release() {
    let mark = "NOOK_RELEASE";
    let workflow = fs::read_to_string(root().join(".github/workflows/release.yml"));
    let workflow = workflow.expect("the workflow exists");
    let steps: Vec<_> = workflow.split("\n      - ").collect();
    let builds = |step: &&&str| {
        step.contains("run: cargo build ") || step.contains("run: gui/apps/desktop/bundle.sh ")
    };
    let built: Vec<_> = steps.iter().filter(builds).collect();
    assert_eq!(built.len(), 2, "nook, and the app");
    for step in steps.iter().filter(|step| step.contains(mark)) {
        assert!(builds(&step), "{step}");
    }
    for step in built {
        assert!(
            step.contains(&format!("\n          {mark}: \"1\"\n")),
            "{step}"
        );
    }

    let places = [".github/workflows", ".cargo", "scripts"];
    let files = places
        .iter()
        .filter_map(|dir| fs::read_dir(root().join(dir)).ok());
    for file in files.flatten() {
        let path = file.expect("the entry is readable").path();
        let text = fs::read(&path).expect("the file is readable");
        let is_marked = String::from_utf8_lossy(&text).contains(mark);
        assert_eq!(
            is_marked,
            path.ends_with("release.yml"),
            "{}",
            path.display()
        );
    }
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

/// A file that `tests/all/main.rs` does not name is not compiled.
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

/// The clients of the daemon and what they share with it, and what none of them may depend on, also
/// not in their tests. With it, a change to the daemon would rebuild them, and a client could read
/// the files of the daemon, which can be on another machine.
const WITHOUT_THE_DAEMON: ([&str; 3], [&str; 3]) = (
    ["nook-protocol", "nook-client", "nook-tui"],
    ["nook-core", "rusqlite", "tokio"],
);

/// Nothing in `nook-protocol` reaches files, processes, or the system.
const REACHES_THE_SYSTEM: [&str; 4] = ["nix", "pty-process", "rustix", "tempfile"];

/// Each package with what it depends on. A lock file does not tell what is only for tests.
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
/// machine, or wait.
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

#[test]
fn the_terminal_and_the_apps_have_the_same_version() {
    let versions = |file: &str, before: &str, after: &str| -> Vec<String> {
        let text = fs::read_to_string(root().join(file)).expect("the file is there");
        let values = text.lines().filter_map(|line| {
            let value = line.trim().strip_prefix(before)?;
            Some(value.strip_suffix(after)?.to_owned())
        });
        values.collect()
    };
    let version = versions("Cargo.toml", "version = \"", "\"");
    assert_eq!(version.len(), 1);
    assert_eq!(versions("gui/Cargo.toml", "version = \"", "\""), version);
    let project = "gui/apps/ios/Nook.xcodeproj/project.pbxproj";
    let of_the_phone = versions(project, "MARKETING_VERSION = ", ";");
    assert_eq!(of_the_phone, [version.clone(), version].concat());
}
