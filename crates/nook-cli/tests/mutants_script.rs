//! Tests of `scripts/mutants.py` with a fake `cargo` that builds nothing, and a script in the place
//! of the tests that it would build.
//!
//! `mutants.rs` runs it with the real ones.

use std::fs;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use nook_test_support::{
    TempHome, TestRepo, kill_process_group, run_until_stopped, stay_after, stderr_of, stdout_of,
    wait_until, wait_until_written, write_executable,
};
use rustix::process::{Pid, Signal, kill_process_group as signal_group, test_kill_process};
use serde_json::{Value, json};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/mutants.py");
const LONG: Duration = Duration::from_secs(30);

const FILE: &str = "crates/nook-core/src/run/check.rs";
const CODE: &str = "fn one() -> bool {\n    true\n}\n\nfn two() -> bool {\n    true\n}\n";

/// The mutant as `cargo mutants` lists it.
fn mutant(name: &str, line: u32) -> Value {
    let at = |line: u32, column: u32| json!({"line": line, "column": column});
    json!({
        "name": format!("replace {name} with false"),
        "file": FILE,
        "package": "nook-core",
        "span": {"start": at(line + 1, 5), "end": at(line + 1, 9)},
        "replacement": "false",
        "genre": "FnValue",
        "function": {
            "function_name": name,
            "return_type": "-> bool",
            "span": {"start": at(line, 1), "end": at(line + 2, 2)},
        },
    })
}

/// A repository whose change has the mutants 1 and 2, in the functions 0 and 1.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// Each test notes its name and the mutant that is on, and then does what `tests` say in the
    /// arms of a `case` for the two, such as `run::check::tests::near:1) exit 1 ;;`.
    fn new(tests: &str) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("crates/nook-core/Cargo.toml", "");
        repo.write("crates/nook-core/src/lib.rs", "mod run;\n");
        repo.write("Cargo.toml", "[workspace]\n");
        repo.write(".gitignore", "target\nmutants.out\n");
        repo.commit("initial commit");
        repo.git(&["checkout", "-q", "-b", "change"]);
        repo.write(FILE, CODE).commit("a change");
        let bin = home.path().join("bin");
        fs::create_dir(&bin).expect("the directory should be created");

        let records = home.path().display();
        let program = bin.join("tests");
        let names = "far::slow far::unrelated run::check::tests::near";
        let script = format!(
            "if [ \"$1\" = --list ]; then\n\
             if [ \"$3\" = --ignored ]; then echo 'far::ignored: test'; exit; fi\n\
             printf '%s: test\\n' {names} far::ignored; exit\n\
             fi\n\
             read -r _ mutant <&198; mutant=$((10#$mutant))\n\
             echo \"$2 $mutant\" >> '{records}/runs'\n\
             reaches() {{ [ \"$mutant\" != 0 ] || printf '%s\\n' \"$@\" >&199; }}\n\
             case \"$2:$mutant\" in\n{tests}\nesac\n"
        );
        // `sh` of Linux has no file with a number of three digits.
        let text = home.path().join("tests.bash");
        fs::write(&text, script).expect("the script is written");
        let runs = format!("#!/bin/sh\nexec /bin/bash '{}' \"$@\"\n", text.display());
        write_executable(&program, &runs);
        let mut list = vec![mutant("one", 1), mutant("two", 5)];
        // The script leaves out these kinds itself.
        for name in [
            "replace + with - in one",
            "delete field a from struct B expression in one",
            "replace ProcessGroup::has -> bool with true",
        ] {
            let mut needless = mutant("one", 1);
            needless["name"] = name.into();
            list.push(needless);
        }
        let list = Value::from(list);
        let built = json!({
            "reason": "compiler-artifact",
            "executable": program,
            "manifest_path": repo.path().join("crates/nook-core/Cargo.toml"),
            "profile": {"test": true},
            "target": {"kind": ["lib"], "name": "nook_core"},
        });
        fs::write(home.path().join("list"), list.to_string()).expect("the list is written");
        fs::write(home.path().join("built"), built.to_string()).expect("it is written");
        let span = json!({"is_primary": true, "file_name": FILE, "line_start": "LINE"});
        let warning = json!({
            "reason": "compiler-message",
            "message": {"level": "warning", "code": {"code": "deprecated"}, "children": [], "spans": [span]},
        });
        let warning = warning.to_string().replace("\"LINE\"", "LINE");
        fs::write(home.path().join("warning"), warning).expect("it is written");
        let cargo = format!(
            "#!/bin/sh\ncase \"$1\" in\n\
             mutants) echo \"$@\" > '{records}/arguments'; cat '{records}/list' ;;\n\
             check) cat {FILE} > '{records}/checked'\n\
             grep -n 'nook_mutants::on(' {FILE} | while IFS=: read -r line _; do\n\
             sed \"s/LINE/$line/\" '{records}/warning'; echo; done ;;\n\
             test) mkdir -p target/debug; cat '{records}/built' ;;\n\
             esac\n"
        );
        write_executable(&bin.join("cargo"), &cargo);
        Self { home, repo }
    }

    fn script(&self, arguments: &[&str]) -> Command {
        let tools = std::env::var("PATH").expect("PATH is set");
        let bin = self.home.path().join("bin");
        let mut script = self.home.command(SCRIPT);
        script
            .args(arguments)
            .env("PATH", format!("{}:{tools}", bin.display()))
            .env("NOOK_TEST_TMP", self.home.path())
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env_remove("GITHUB_OUTPUT")
            .current_dir(self.repo.path())
            .stdin(Stdio::null());
        script
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.script(arguments)
            .output()
            .expect("the script should run")
    }

    fn runs(&self) -> Vec<String> {
        let runs = fs::read_to_string(self.home.path().join("runs")).unwrap_or_default();
        runs.lines().map(str::to_owned).collect()
    }

    fn assert_no_files_are_left(&self) {
        let entries = fs::read_dir(self.home.path()).expect("the home should be read");
        let names = entries.map(|entry| entry.expect("it should be read").file_name());
        let left: Vec<_> = names
            .filter(|name| name.to_string_lossy().starts_with("nkm."))
            .collect();
        assert_eq!(left, [""; 0]);
    }
}

fn wait_until_gone(pid: Pid) {
    wait_until(LONG, || match test_kill_process(pid) {
        Ok(()) => Err(format!("{pid:?} still runs")),
        Err(_) => Ok(()),
    });
}

const EACH_IS_NOTICED: &str = "\
    far::unrelated:0) ;;\n\
    run::check::tests::near:0 | far::slow:0) reaches 0 1 ;;\n\
    run::check::tests::near:1 | far::slow:2) exit 1 ;;";

#[test]
fn a_mutant_is_tried_with_the_tests_that_reach_it_and_first_with_those_of_its_module() {
    let fixture = Fixture::new(EACH_IS_NOTICED);

    let output = fixture.run(&["main", "--jobs", "1"]);

    let shown = format!("{}{}", stdout_of(&output), stderr_of(&output));
    assert!(output.status.success(), "{shown}");
    let runs = fixture.runs();
    let (without, with) = runs.split_at(3);
    assert!(without.iter().all(|run| run.ends_with(" 0")), "{runs:?}");
    let of = |mutant: &str| {
        let some = with.iter().filter(|run| run.ends_with(mutant));
        some.map(String::as_str).collect::<Vec<_>>()
    };
    // What fails has to fail once more.
    assert_eq!(of(" 1"), ["run::check::tests::near 1"; 2]);
    let slow = "far::slow 2";
    assert_eq!(of(" 2"), ["run::check::tests::near 2", slow, slow]);
    assert!(shown.contains("| 2 | 2 | 0 | 0 | 0 | 0 |"), "{shown}");
    fixture.assert_no_files_are_left();

    let checked = fs::read_to_string(fixture.home.path().join("checked")).unwrap();
    assert!(checked.contains("1 => {\n    false\n}"), "{checked}");
    assert!(checked.contains("_ => {\n    true\n}"), "{checked}");
    assert_eq!(fixture.repo.git(&["status", "--porcelain"]), "");
    let arguments = fs::read_to_string(fixture.home.path().join("arguments")).unwrap();
    assert!(
        arguments.contains("--exclude=crates/nook-tui/**"),
        "{arguments}"
    );
    let is_left_out = arguments.contains("--exclude=crates/nook-core/src/system/left/macos.rs");
    assert_eq!(is_left_out, cfg!(target_os = "linux"));
}

#[test]
fn a_mutant_that_no_test_notices_or_reaches_is_missed() {
    let fixture = Fixture::new("far::slow:0) reaches 0 ;;");

    let output = fixture.run(&["main"]);

    let shown = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("| 2 | 0 | 2 | 0 | 0 | 0 |"), "{shown}");
    let missed = "- `replace one with false`: 1 of the 1 tests that reach it ran\n\
                  - `replace two with false`: 0 of the 0 tests that reach it ran";
    assert!(shown.contains(missed), "{shown}");
}

#[test]
fn a_test_that_fails_without_a_mutant_proves_nothing() {
    let tests = "far::unrelated:0) echo why it failed; exit 1 ;;\n\
                 run::check::tests::near:0) reaches 0 1 ;;\nrun::check::tests::near:*) exit 1 ;;";
    let output = Fixture::new(tests).run(&["main"]);

    let shown = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(
        shown.contains("FAIL nook-core far::unrelated\nwhy it failed\n"),
        "{shown}"
    );
    let failed = "proves nothing\n\n- `nook-core far::unrelated`\n";
    assert!(shown.contains(failed), "{shown}");
}

/// One mutant in a function that every test reaches would take longer than all others.
#[test]
fn a_mutant_that_the_nearest_tests_do_not_notice_is_missed_without_the_others() {
    let tests = "far::unrelated:0) ;;\n*:0) reaches 0 1 ;;\nfar::slow:*) exit 1 ;;";
    let fixture = Fixture::new(tests);

    let mut script = fixture.script(&["main", "--jobs", "1"]);
    let output = script.env("NOOK_TEST_ENOUGH", "0").output().unwrap();

    let shown = stdout_of(&output);
    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(shown.contains("| 2 | 0 | 2 | 0 | 0 | 0 |"), "{shown}");
    assert!(
        shown.contains("1 of the 2 tests that reach it ran"),
        "{shown}"
    );
}

#[test]
fn a_test_that_hangs_with_a_mutant_has_noticed_it() {
    let hangs = run_until_stopped();
    let tests = format!(
        "run::check::tests::near:0) reaches 0 1 ;;\nrun::check::tests::near:*) exec {hangs} ;;"
    );
    let fixture = Fixture::new(&tests);

    let mut script = fixture.script(&["main"]);
    let output = script.env("NOOK_TEST_PATIENCE", "0").output().unwrap();

    assert!(output.status.success(), "{}", stdout_of(&output));
}

/// A mutant that collects something without an end would stop the whole computer.
#[cfg(target_os = "macos")]
#[test]
fn a_test_that_takes_too_much_memory_is_killed() {
    let tests = "run::check::tests::near:0) reaches 0 1 ;;\n\
         run::check::tests::near:*) python3 -c 'import time; it = \"x\" * (200 << 20); time.sleep(20)' ;;";
    let fixture = Fixture::new(tests);

    let mut script = fixture.script(&["main"]);
    script.env("NOOK_TEST_MEMORY", (100 << 20).to_string());
    let output = script.output().expect("the script should run");

    assert!(output.status.success(), "{}", stdout_of(&output));
}

#[test]
fn the_steps_can_be_shared_and_what_no_job_tried_fails() {
    let fixture = Fixture::new(EACH_IS_NOTICED);
    let output = fixture.home.path().join("output");
    let mut first = fixture.script(&["build", "main"]);
    let built = first.env("GITHUB_OUTPUT", &output).output().unwrap();
    assert!(built.status.success(), "{}", stderr_of(&built));
    assert_eq!(
        fs::read_to_string(output).unwrap(),
        "any=true\nparts=[1, 2, 3, 4, 5, 6]\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.repo.path().join(FILE)).unwrap(),
        CODE
    );
    // The next jobs have the checkout and what this one has left.
    fs::remove_dir_all(fixture.repo.path().join("target")).unwrap();

    for (step, is_enough) in [
        (["reach", "1/2"], false),
        (["reach", "2/2"], false),
        (["try", "1/2"], false),
        (["try", "2/2"], true),
    ] {
        let run = fixture.run(&[step[0], step[1], "--jobs", "1"]);
        assert!(run.status.success(), "{step:?} {}", stderr_of(&run));

        let report = fixture.run(&["report"]);

        let shown = stdout_of(&report);
        assert_eq!(report.status.success(), is_enough, "{step:?} {shown}");
        assert_eq!(shown.contains("### Not tried"), !is_enough, "{shown}");
        let some_did_not_run = shown.contains("### Did not run without a mutant");
        assert_eq!(some_did_not_run, step == ["reach", "1/2"], "{shown}");
    }
    assert!(fixture.repo.path().join("target/debug").is_dir());
    assert_eq!(fixture.runs().len(), 8);
}

#[test]
fn a_change_without_mutants_passes_and_one_that_could_not_be_built_does_not() {
    let fixture = Fixture::new("");
    fs::write(fixture.home.path().join("list"), "[]").unwrap();
    assert!(fixture.run(&["build", "main"]).status.success());
    let report = fixture.run(&["report"]);
    assert_eq!(report.status.code(), Some(1), "no test ran");
    let shown = stdout_of(&report);
    assert!(
        shown.contains("- `nook-core far::unrelated` did not pass\n"),
        "{shown}"
    );

    assert!(fixture.run(&["reach", "1/1"]).status.success());
    let report = fixture.run(&["report"]);
    assert!(report.status.success(), "{}", stderr_of(&report));
    assert!(stdout_of(&report).ends_with("The change has no mutants.\n"));

    fs::remove_dir_all(fixture.repo.path().join("mutants.out")).unwrap();
    let report = fixture.run(&["report"]);
    assert_eq!(report.status.code(), Some(1), "{}", stdout_of(&report));
}

#[test]
fn arguments_that_mean_nothing_are_refused() {
    for arguments in [
        &[][..],
        &["reach"],
        &["try", "0/2"],
        &["main", "other"],
        &["--shard"],
    ] {
        let output = Fixture::new("").run(arguments);
        assert_eq!(output.status.code(), Some(64), "{arguments:?}");
        assert!(stderr_of(&output).starts_with("usage: "));
    }
}

#[test]
fn a_base_that_does_not_exist_is_an_error() {
    let output = Fixture::new("").run(&["missing"]);
    assert!(!output.status.success());
    assert!(stderr_of(&output).contains("missing"));
}

/// A process and a directory like those of another run.
struct Bystander<'a> {
    home: &'a Path,
    process: Child,
}

impl<'a> Bystander<'a> {
    fn start(home: &'a Path) -> Self {
        fs::create_dir(home.join("nkm.other")).expect("the directory should be created");
        let process = Command::new("/bin/sh")
            .args(["-c", &format!("exec {}", run_until_stopped())])
            .current_dir(home.join("nkm.other"))
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the process should start");
        Self { home, process }
    }

    fn assert_untouched(&mut self) {
        let ended = self.process.try_wait();
        assert_eq!(ended.expect("the process can be asked for"), None);
        assert!(self.home.join("nkm.other").is_dir());
    }
}

impl Drop for Bystander<'_> {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Leaves a home that cannot be deleted at once, a daemon of nook, and a process in a session of
/// its own that ignores every polite signal. The test is run twice, and the script can stop the second
/// run anywhere, so the files with their numbers are never empty.
fn leaves(home: &str, ends: &str) -> String {
    format!(
        "run::check::tests::near:0) reaches 0 1 ;;\n\
         run::check::tests::near:1)\n\
         mkdir -p \"$NOOK_TEST_TMP/nk1/locked/inner\"\n\
         chmod 0 \"$NOOK_TEST_TMP/nk1/locked\"\n\
         export HOME=\"$NOOK_TEST_TMP/nk1\"\n\
         '{nook}' daemon start || exit 99\n\
         cat \"$HOME/.nook/daemon.lock\" > '{home}/daemon.new'\n\
         {detaches} pid '{home}/detached.new'\n\
         {waits}\n\
         mv '{home}/daemon.new' '{home}/daemon'\n\
         mv '{home}/detached.new' '{home}/detached'\n\
         touch '{home}/ready'\n\
         {ends} ;;\n\
         run::check::tests::near:2) exit 1 ;;",
        nook = env!("CARGO_BIN_EXE_nook"),
        detaches = stay_after("ignore HUP ignore INT ignore TERM fork setsid"),
        waits = wait_until_written(&format!("'{home}/detached.new'")),
    )
}

#[test]
fn what_is_gone_from_the_code_is_gone_from_the_copy_too() {
    let fixture = Fixture::new(EACH_IS_NOTICED);
    let old = "crates/old/src/lib.rs";
    fixture.repo.write(old, "");
    assert!(fixture.run(&["main"]).status.success());
    let copy = fixture.repo.path().join("target/mutants/code");
    assert!(copy.join(old).is_file());

    fs::remove_dir_all(fixture.repo.path().join("crates/old")).unwrap();
    assert!(fixture.run(&["main"]).status.success());

    assert!(copy.join(FILE).is_file());
    assert!(!copy.join("crates/old").exists());
}

#[test]
fn nothing_is_left_of_a_test_also_when_the_script_is_stopped() {
    for is_stopped in [false, true] {
        let other = TempHome::new();
        let mut bystander = Bystander::start(other.path());
        let records = TempHome::new();
        let ends = if is_stopped {
            run_until_stopped()
        } else {
            "exit 1".to_owned()
        };
        let tests = leaves(&records.path().display().to_string(), &ends);
        let fixture = Fixture::new(&tests);
        let mut script = fixture.script(&["main"]);
        let mut script = script.stdout(Stdio::null()).process_group(0).spawn();
        let script = script.as_mut().expect("the script should start");

        if is_stopped {
            let ready = records.path().join("ready");
            wait_until(LONG, || fs::metadata(&ready));
            let group = Pid::from_child(script);
            signal_group(group, Signal::TERM).expect("the script should run");
        }
        let status = script.wait().expect("the script can be waited for");
        kill_process_group(script.id());

        assert_eq!(status.code(), Some(if is_stopped { 143 } else { 0 }));
        for name in ["daemon", "detached"] {
            let pid = fs::read_to_string(records.path().join(name)).expect("it was written");
            let pid = Pid::from_raw(pid.trim().parse().expect("it is a pid"));
            wait_until_gone(pid.expect("it is not 0"));
        }
        fixture.assert_no_files_are_left();
        bystander.assert_untouched();
    }
}

#[test]
fn the_diff_has_what_changed_since_the_branch_left_the_base() {
    let fixture = Fixture::new("");
    let repo = &fixture.repo;
    repo.git(&["checkout", "-q", "main"]);
    for name in ["one", "two"] {
        let code = format!("fn moved_{name}() {{}}\n").repeat(9);
        repo.write(format!("crates/nook-core/src/{name}.rs"), &code);
    }
    repo.commit("files that move");
    repo.git(&["checkout", "-q", "-b", "moves"]);
    for name in ["one", "two"] {
        let [from, to] = ["", "new_"].map(|new| format!("crates/nook-core/src/{new}{name}.rs"));
        let code = fs::read_to_string(repo.path().join(&from)).expect("it was written");
        repo.write(&to, format!("{code}fn added_{name}() {{}}\n"));
        repo.git(&["rm", "-q", &from]);
    }
    repo.commit("a change");
    repo.git(&["checkout", "-q", "main"]);
    repo.write("crates/nook-core/src/of_main.rs", "fn of_main() {}\n");
    repo.commit("another change");
    repo.git(&["checkout", "-q", "moves"]);
    // cargo-mutants compares the diff with the files, so it has to have this too.
    repo.write("crates/nook-core/src/lib.rs", "fn not_committed() {}\n");
    // Without the prefixes, cargo-mutants would not find the files.
    repo.git(&["config", "diff.noprefix", "true"]);
    // With so many files that have moved and got another name, Git would no longer see that.
    repo.git(&["config", "diff.renameLimit", "1"]);
    fs::write(fixture.home.path().join("list"), "[]").unwrap();

    assert!(fixture.run(&["build", "main"]).status.success());

    let diff = fs::read_to_string(repo.path().join("mutants.out/diff")).unwrap();
    let added = diff.lines().filter(|line| line.starts_with('+'));
    let added: Vec<_> = added.filter(|line| !line.starts_with("+++")).collect();
    let expected = [
        "+fn not_committed() {}",
        "+fn added_one() {}",
        "+fn added_two() {}",
    ];
    assert_eq!(added, expected);
    assert!(
        diff.contains("+++ b/crates/nook-core/src/new_one.rs"),
        "{diff}"
    );
}
