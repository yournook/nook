//! Tests of `scripts/mutants.sh`, the gate "mutants" of this repository, with a fake
//! `cargo` that leaves behind what killed tests leave, and with one that writes the
//! results of two passes.

use std::fs;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use nook_test_support::{
    TempHome, kill_process_group, run_until_stopped, wait_until, wait_until_written,
    write_executable,
};
use rustix::process::{Pid, Signal, kill_process_group as signal_group, test_kill_process};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/mutants.sh");
const LONG: Duration = Duration::from_secs(30);

/// Lets the fake `cargo` end the first pass at once.
const END_THE_FIRST_PASS: &str = "case \"$*\" in *--iterate*) ;; *) exit 0;; esac";

fn wait_until_gone(pid: Pid) {
    wait_until(LONG, || match test_kill_process(pid) {
        Ok(()) => Err(format!("{pid:?} still runs")),
        Err(_) => Ok(()),
    });
}

/// The script, with the text `cargo` as the program `cargo`.
fn script(home: &TempHome, cargo: &str) -> Command {
    let path = |name: &str| home.path().join(name);
    for directory in ["bin", "check"] {
        fs::create_dir(path(directory)).expect("the directory should be created");
    }
    fs::write(path("diff"), "").expect("the diff should be written");
    write_executable(&path("bin/cargo"), cargo);
    command(home, "check")
}

/// The script with the `cargo` that [`script`] wrote, with the directory `check` of the
/// home as `NOOK_CHECK_DIR`, and without the files of a stopped run.
fn command(home: &TempHome, check: &str) -> Command {
    let path = |name: &str| home.path().join(name);
    let tools = std::env::var("PATH").expect("PATH is set");
    let mut script = home.command(SCRIPT);
    script
        .env("PATH", format!("{}:{tools}", path("bin").display()))
        .env("NOOK_TEST_TMP", home.path())
        .env("NOOK_DIFF", path("diff"))
        .env("NOOK_CHECK_DIR", path(check))
        .env_remove("NOOK_STOPPED_CHECK_DIR")
        .stdin(Stdio::null());
    script
}

/// The script, running with a fake `cargo` that leaves something behind.
struct Run {
    home: TempHome,
    script: Child,
}

impl Drop for Run {
    fn drop(&mut self) {
        kill_process_group(self.script.id());
        let _ = self.script.wait();
    }
}

impl Run {
    /// Starts the script. The fake `cargo` runs `begins`. Then it leaves a home that
    /// cannot be deleted at once, a copy of the source code, a daemon of nook, and a
    /// process in a session of its own that ignores every polite signal. Then it runs
    /// `ends`.
    fn start(arguments: &[&str], begins: &str, ends: &str) -> Self {
        let home = TempHome::new();
        let cargo = format!(
            "#!/bin/sh\n\
             {begins}\n\
             records='{records}'\n\
             echo \"$@\" > \"$records/arguments\"\n\
             echo \"$NOOK_TEST_TMP\" > \"$records/run\"\n\
             sh -c 'kill -INT $$'; echo $? > \"$records/interrupted\"\n\
             mkdir -p \"$TMPDIR/cargo-mutants-copy\" \"$NOOK_TEST_TMP/nk1/locked/inner\"\n\
             chmod 0 \"$NOOK_TEST_TMP/nk1/locked\"\n\
             export HOME=\"$NOOK_TEST_TMP/nk1\"\n\
             '{nook}' daemon start || exit 99\n\
             cat \"$HOME/.nook/daemon.lock\" > \"$records/daemon\"\n\
             export runs=\"exec {runs}\"\n\
             perl -e 'use POSIX; $SIG{{$_}} = q(IGNORE) for qw(HUP INT TERM); \
             fork and exit; setsid(); open(F, q(>), $ARGV[0]); print F $$; close F; \
             exec $ENV{{runs}}' \"$records/detached\"\n\
             {waits}\n\
             touch \"$records/ready\"\n\
             {ends}\n",
            records = home.path().display(),
            nook = env!("CARGO_BIN_EXE_nook"),
            runs = run_until_stopped(),
            waits = wait_until_written("\"$records/detached\""),
        );
        let script = script(&home, &cargo)
            .args(arguments)
            .stdout(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the script should start");
        Self { home, script }
    }

    fn wait_until_ready(&self) {
        wait_until(LONG, || {
            fs::metadata(self.home.path().join("ready")).map_err(|error| error.kind())
        });
    }

    fn record(&self, name: &str) -> String {
        fs::read_to_string(self.home.path().join(name))
            .unwrap_or_else(|error| panic!("{name} should be recorded: {error}"))
            .trim()
            .to_owned()
    }

    fn pid(&self, name: &str) -> Pid {
        let pid = self.record(name).parse().expect("it should be a pid");
        Pid::from_raw(pid).expect("it should not be 0")
    }

    /// Checks that what the fake `cargo` started and wrote is gone.
    fn assert_nothing_is_left(&self) {
        // Killed before the script ended. The system may need a moment to reap them.
        for name in ["daemon", "detached"] {
            wait_until_gone(self.pid(name));
        }
        let run = PathBuf::from(self.record("run"));
        assert_eq!(run.parent(), Some(self.home.path()));
        assert!(!run.exists(), "{} is left", run.display());
    }
}

/// A process and a directory like those of the run, but of another one.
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
        let ended = self
            .process
            .try_wait()
            .expect("the process can be asked for");
        assert_eq!(ended, None);
        assert!(self.home.join("nkm.other").is_dir());
    }
}

impl Drop for Bystander<'_> {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn the_script_leaves_nothing_behind_and_exits_like_cargo_mutants() {
    let other = TempHome::new();
    let mut bystander = Bystander::start(other.path());
    let mut run = Run::start(&["--shard", "0/2"], "", "exit 2");

    let status = run.script.wait().expect("the script can be waited for");

    assert_eq!(status.code(), Some(2));
    run.assert_nothing_is_left();
    bystander.assert_untouched();
    let arguments = run.record("arguments");
    assert!(arguments.starts_with("mutants --no-config "), "{arguments}");
    // With extra arguments, the pass with all tests is the only one.
    assert!(
        arguments.ends_with(
            " --test-package nook-agent,nook-cli,nook-client,nook-core,nook-presets,nook-shell,nook-test-reader,nook-test-support,nook-tui \
             --shard 0/2"
        ),
        "{arguments}"
    );
    // SIGINT still stops what the tests start.
    assert_eq!(run.record("interrupted"), "130");
}

#[test]
fn the_script_leaves_nothing_behind_when_it_is_stopped_in_either_pass() {
    let other = TempHome::new();
    let mut bystander = Bystander::start(other.path());
    for (begins, is_second) in [("", false), (END_THE_FIRST_PASS, true)] {
        let mut run = Run::start(&[], begins, &run_until_stopped());
        run.wait_until_ready();

        let group = Pid::from_child(&run.script);
        signal_group(group, Signal::TERM).expect("the script should run");
        let status = run.script.wait().expect("the script can be waited for");

        assert_eq!(status.code(), Some(143), "{:?}", status.signal());
        run.assert_nothing_is_left();
        bystander.assert_untouched();
        let arguments = run.record("arguments");
        assert_eq!(arguments.contains("--iterate"), is_second, "{arguments}");
    }
}

/// Nook sends SIGKILL to the group of a gate some seconds after SIGTERM.
#[test]
fn the_script_cleans_up_also_when_it_is_killed_after_it_was_asked_to_stop() {
    let mut run = Run::start(&[], "", &run_until_stopped());
    run.wait_until_ready();
    let directory = PathBuf::from(run.record("run"));
    let group = Pid::from_child(&run.script);

    signal_group(group, Signal::TERM).expect("the script should run");
    // Once the first process of the run is gone, the clean-up is under way.
    wait_until_gone(run.pid("detached"));
    // An error means that the script has ended already.
    let _ = signal_group(group, Signal::KILL);
    let _ = run.script.wait();

    wait_until(LONG, || {
        if directory.exists() {
            Err("the directory is left")
        } else {
            Ok(())
        }
    });
    run.assert_nothing_is_left();
}

/// What `cargo mutants` finds in one pass, and its exit code.
#[derive(Default)]
struct Pass {
    code: i32,
    caught: &'static [&'static str],
    missed: &'static [&'static str],
    timeout: &'static [&'static str],
    unviable: &'static [&'static str],
    /// What it prints after the line that names the pass.
    prints: String,
    /// Whether it waits to be stopped once it has written its results.
    stops: bool,
}

/// What cargo-mutants prints once the tests passed on the unchanged code.
fn baseline_passed(test: &str) -> String {
    format!("ok       Unmutated baseline in 3.2s build + {test} test\n")
}

/// A fake `cargo` that writes its results like cargo-mutants: it moves the earlier ones
/// to `mutants.out.old`, and writes nothing if there is nothing to try. It does in each
/// pass what [`plan`] wrote into the directory `<NOOK_CHECK_DIR>.plan`, and records
/// there what it was given.
fn passes_cargo() -> String {
    format!(
        "#!/bin/sh\n\
         cd \"$NOOK_CHECK_DIR.plan\" || exit 99\n\
         case \"$*\" in *--package=*) pass=first;; *) pass=second;; esac\n\
         echo \"$@\" > \"$pass.arguments\"\n\
         cat \"$NOOK_CHECK_DIR/mutants.out/caught.txt\" > \"$pass.before\" 2>/dev/null\n\
         echo \"cargo in the $pass pass\"\n\
         [ ! -e \"$pass.prints\" ] || cat \"$pass.prints\"\n\
         [ -d \"$pass\" ] || exit 0\n\
         rm -rf \"$NOOK_CHECK_DIR/mutants.out.old\"\n\
         [ ! -d \"$NOOK_CHECK_DIR/mutants.out\" ] || \
         mv \"$NOOK_CHECK_DIR/mutants.out\" \"$NOOK_CHECK_DIR/mutants.out.old\"\n\
         cp -R \"$pass\" \"$NOOK_CHECK_DIR/mutants.out\"\n\
         if [ -e \"$pass.stops\" ]; then echo 'ready to be stopped'; exec {waits}; fi\n\
         exit \"$(cat \"$pass.code\")\"\n",
        waits = run_until_stopped(),
    )
}

/// Writes what the fake `cargo` of [`passes_cargo`] does in each pass of the run whose
/// `NOOK_CHECK_DIR` is the directory `check` of the home. A pass that is `None` finds
/// nothing to try.
fn plan(home: &TempHome, check: &str, first: Option<&Pass>, second: Option<&Pass>) {
    let plan = home.path().join(format!("{check}.plan"));
    let write = |name: &str, text: &str| {
        fs::write(plan.join(name), text).expect("the file should be written");
    };
    fs::create_dir_all(&plan).expect("the directory should be created");
    for (name, pass) in [("first", first), ("second", second)] {
        let Some(pass) = pass else { continue };
        fs::create_dir(plan.join(name)).expect("the directory should be created");
        write(&format!("{name}.code"), &pass.code.to_string());
        write(&format!("{name}.prints"), &pass.prints);
        if pass.stops {
            write(&format!("{name}.stops"), "");
        }
        for (list, mutants) in [
            ("caught", pass.caught),
            ("missed", pass.missed),
            ("timeout", pass.timeout),
            ("unviable", pass.unviable),
        ] {
            write(&format!("{name}/{list}.txt"), &lines(mutants));
        }
    }
}

/// `mutants` as the text of a list of cargo-mutants, one in each line.
fn lines(mutants: &[&str]) -> String {
    mutants.iter().flat_map(|mutant| [mutant, "\n"]).collect()
}

/// The script after it ended, with the `cargo` of [`passes_cargo`].
struct Passes {
    home: TempHome,
    /// The directory of the home that was `NOOK_CHECK_DIR`.
    check: &'static str,
    output: Output,
}

impl Passes {
    /// A pass that is `None` finds nothing to try. `earlier` are the mutants that a
    /// previous run in the same directory caught.
    fn run(first: Option<&Pass>, second: Option<&Pass>, earlier: &[&str]) -> Self {
        let home = TempHome::new();
        let mut script = script(&home, &passes_cargo());
        plan(&home, "check", first, second);
        if !earlier.is_empty() {
            let results = home.path().join("check/mutants.out");
            fs::create_dir(&results).expect("the directory should be created");
            fs::write(results.join("caught.txt"), lines(earlier))
                .expect("the file should be written");
        }
        let output = script.output().expect("the script should run");
        Self {
            home,
            check: "check",
            output,
        }
    }

    /// What the fake `cargo` recorded in the pass `pass`, such as its arguments, or
    /// `None` if it did not run in it.
    fn of_pass(&self, pass: &str, record: &str) -> Option<String> {
        self.record(&format!("{}.plan/{pass}.{record}", self.check))
    }
}

/// A run of the script that Nook stopped at its limit while a pass waited.
struct Stopped {
    home: TempHome,
}

impl Stopped {
    fn run(first: Option<&Pass>, second: Option<&Pass>) -> Self {
        let home = TempHome::new();
        let mut script = script(&home, &passes_cargo());
        plan(&home, "check", first, second);
        let mut script = script
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the script should start");
        let check = home.path().join("check");
        wait_until(LONG, || {
            let logs = ["first-pass.log", "second-pass.log"].map(|log| check.join(log));
            let is_ready = logs.iter().any(|log| {
                fs::read_to_string(log).is_ok_and(|text| text.contains("ready to be stopped"))
            });
            if is_ready {
                Ok(())
            } else {
                Err("no pass waits yet")
            }
        });
        signal_group(Pid::from_child(&script), Signal::TERM).expect("the script should run");
        let status = script.wait().expect("the script can be waited for");
        assert_eq!(status.code(), Some(143), "{:?}", status.signal());
        Self { home }
    }

    /// Runs the script again with `arguments` and the files of the stopped run, as Nook
    /// does when the user gives the gate more time.
    fn go_on(self, arguments: &[&str], first: Option<&Pass>, second: Option<&Pass>) -> Passes {
        fs::create_dir(self.home.path().join("again")).expect("the directory should be created");
        plan(&self.home, "again", first, second);
        let output = command(&self.home, "again")
            .args(arguments)
            .env("NOOK_STOPPED_CHECK_DIR", self.home.path().join("check"))
            .output()
            .expect("the script should run");
        Passes {
            home: self.home,
            check: "again",
            output,
        }
    }
}

impl Passes {
    /// Checks the exit code, and returns what the script printed.
    fn assert_code(&self, code: i32) -> String {
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&self.output.stdout),
            String::from_utf8_lossy(&self.output.stderr)
        );
        assert_eq!(self.output.status.code(), Some(code), "{shown}");
        shown
    }

    /// What is in a file, or `None` if it does not exist.
    fn record(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.home.path().join(name)).ok()
    }
}

#[test]
fn the_second_pass_decides_about_the_mutants_that_the_first_did_not_catch() {
    let first = Pass {
        code: 3,
        caught: &[
            "crates/nook-core/src/a.rs:1:1: one",
            "crates/nook-core/src/a.rs:2:1: two",
            "crates/nook-tui/src/b.rs:1:1: three",
        ],
        missed: &["crates/nook-core/src/a.rs:5:1: five"],
        timeout: &[
            "crates/nook-core/src/a.rs:3:1: six",
            "crates/nook-core/src/a.rs:4:1: four",
        ],
        unviable: &["crates/nook-tui/src/b.rs:2:1: seven"],
        ..Pass::default()
    };
    let second = Pass {
        code: 3,
        caught: &["crates/nook-core/src/a.rs:4:1: four"],
        missed: &["crates/nook-core/src/a.rs:5:1: five"],
        timeout: &["crates/nook-core/src/a.rs:3:1: six"],
        // The first pass does not try this crate.
        unviable: &["crates/nook-client/src/c.rs:1:1: eight"],
        ..Pass::default()
    };

    let passes = Passes::run(Some(&first), Some(&second), &[]);

    let shown = passes.assert_code(3);
    for line in [
        "nook-core: its own tests caught 2 mutants and left 3\n",
        "nook-tui: its own tests caught 1 mutants and left 0\n",
    ] {
        assert!(shown.contains(line), "{shown}");
    }
    assert!(
        shown.ends_with(
            "cargo in the second pass\n\
             Both passes: 8 mutants, 4 caught, 1 missed, 1 timed out, 2 unviable\n\
             Timed out: 2 in the first pass, 1 in the second\n\
             missed: crates/nook-core/src/a.rs:5:1: five\n"
        ),
        "{shown}"
    );
    // What the first pass did not catch is not decided yet, so its output is in a file.
    assert!(!shown.contains("cargo in the first pass"), "{shown}");
    let log = passes.record("check/first-pass.log");
    assert_eq!(log.as_deref(), Some("cargo in the first pass\n"));

    let first = passes
        .of_pass("first", "arguments")
        .expect("it should start");
    let second = passes
        .of_pass("second", "arguments")
        .expect("it should start");
    for arguments in [&first, &second] {
        assert!(arguments.starts_with("mutants --no-config "), "{arguments}");
        assert!(
            arguments.contains(" --cargo-arg=--config-file="),
            "{arguments}"
        );
    }
    assert!(
        first.ends_with(
            " --package=nook-agent --package=nook-cli --package=nook-core --package=nook-presets \
             --package=nook-shell --package=nook-test-reader --package=nook-test-support --package=nook-tui\n"
        ),
        "{first}"
    );
    assert!(!first.contains("--test-package"), "{first}");
    assert!(
        second.ends_with(
            " --test-package nook-agent,nook-cli,nook-client,nook-core,nook-presets,nook-shell,nook-test-reader,nook-test-support,nook-tui \
             --iterate\n"
        ),
        "{second}"
    );
    assert!(!second.contains("--package="), "{second}");
    // Only something that hangs may reach the limit of the second pass, which runs all
    // tests for a mutant that none of them catches.
    assert!(first.contains(" --minimum-test-timeout 120 "), "{first}");
    assert!(second.contains(" --minimum-test-timeout 900 "), "{second}");
}

#[test]
fn the_script_passes_if_the_first_pass_leaves_nothing() {
    let first = Pass {
        caught: &["crates/nook-core/src/a.rs:1:1: one"],
        ..Pass::default()
    };

    let passes = Passes::run(Some(&first), None, &[]);

    let shown = passes.assert_code(0);
    assert!(
        shown.ends_with(
            "Both passes: 1 mutants, 1 caught, 0 missed, 0 timed out, 0 unviable\n\
             Timed out: 0 in the first pass, 0 in the second\n"
        ),
        "{shown}"
    );
}

/// `cargo mutants` exits with 4 then.
#[test]
fn the_script_fails_if_the_tests_fail_on_the_unchanged_code_in_either_pass() {
    let broken = Pass {
        code: 4,
        ..Pass::default()
    };
    let left = Pass {
        code: 2,
        missed: &["crates/nook-core/src/a.rs:1:1: one"],
        ..Pass::default()
    };

    let passes = Passes::run(Some(&broken), Some(&Pass::default()), &[]);
    let shown = passes.assert_code(4);
    assert!(shown.ends_with("cargo in the first pass\n"), "{shown}");
    assert_eq!(passes.of_pass("second", "arguments"), None);

    let passes = Passes::run(Some(&left), Some(&broken), &[]);
    let shown = passes.assert_code(4);
    assert!(shown.ends_with("cargo in the second pass\n"), "{shown}");
}

#[test]
fn the_script_fails_if_the_second_pass_leaves_a_mutant_out() {
    let first = Pass {
        code: 2,
        missed: &[
            "crates/nook-core/src/a.rs:1:1: one",
            "crates/nook-core/src/a.rs:2:1: two",
        ],
        ..Pass::default()
    };
    let second = Pass {
        caught: &["crates/nook-core/src/a.rs:1:1: one"],
        ..Pass::default()
    };

    for (second, left_out) in [
        (
            Some(&second),
            "these mutants:\ncrates/nook-core/src/a.rs:2:1: two\n",
        ),
        (
            None,
            "these mutants:\ncrates/nook-core/src/a.rs:1:1: one\n\
             crates/nook-core/src/a.rs:2:1: two\n",
        ),
    ] {
        let shown = Passes::run(Some(&first), second, &[]).assert_code(1);
        assert!(shown.ends_with(left_out), "{shown}");
    }
}

/// `--iterate` would skip what it caught, although the code may have changed since.
#[test]
fn the_script_does_not_use_the_results_of_an_earlier_run() {
    let second = Pass {
        code: 2,
        missed: &["crates/nook-client/src/c.rs:1:1: one"],
        ..Pass::default()
    };

    let passes = Passes::run(
        None,
        Some(&second),
        &["crates/nook-client/src/c.rs:1:1: one"],
    );

    let shown = passes.assert_code(2);
    assert_eq!(passes.of_pass("second", "before").as_deref(), Some(""));
    assert!(
        shown.ends_with(
            "Both passes: 1 mutants, 0 caught, 1 missed, 0 timed out, 0 unviable\n\
             Timed out: 0 in the first pass, 0 in the second\n\
             missed: crates/nook-client/src/c.rs:1:1: one\n"
        ),
        "{shown}"
    );
}

const ONE: &str = "crates/nook-core/src/a.rs:1:1: one";
const TWO: &str = "crates/nook-core/src/a.rs:2:1: two";
const THREE: &str = "crates/nook-core/src/a.rs:3:1: three";
const FOUR: &str = "crates/nook-core/src/a.rs:4:1: four";

/// A first pass that leaves three mutants to the second.
const LEAVES_THREE: Pass = Pass {
    code: 2,
    caught: &[ONE],
    missed: &[TWO, THREE],
    timeout: &[FOUR],
    unviable: &[],
    prints: String::new(),
    stops: false,
};

#[test]
fn going_on_after_a_stop_in_the_second_pass_skips_what_was_caught_and_names_every_miss() {
    let stopped = Stopped::run(
        Some(&LEAVES_THREE),
        Some(&Pass {
            caught: &[TWO],
            missed: &[THREE],
            prints: baseline_passed("30.1s"),
            stops: true,
            ..Pass::default()
        }),
    );
    // A test that catches THREE only sometimes.
    let passes = stopped.go_on(
        &[],
        Some(&LEAVES_THREE),
        Some(&Pass {
            code: 2,
            caught: &[THREE],
            missed: &[FOUR],
            ..Pass::default()
        }),
    );

    let shown = passes.assert_code(2);
    assert!(
        shown.ends_with(
            "Both passes: 4 mutants, 2 caught, 2 missed, 0 timed out, 0 unviable\n\
             Timed out: 1 in the first pass, 0 in the second\n\
             missed: crates/nook-core/src/a.rs:3:1: three\n\
             missed: crates/nook-core/src/a.rs:4:1: four\n"
        ),
        "{shown}"
    );
    // The first pass had ended.
    assert_eq!(passes.of_pass("first", "arguments"), None);
    let second = passes
        .of_pass("second", "arguments")
        .expect("it should start");
    // Five times 30.1 s is less than the minimum of the second pass.
    assert!(
        second.ends_with(" --iterate --baseline skip --timeout 900\n"),
        "{second}"
    );
    // A run that goes on from this one gets the same limit.
    let timeout = passes.record("again/second-pass.timeout");
    assert_eq!(timeout.as_deref(), Some("900\n"));
    // --iterate skips what either pass caught.
    assert_eq!(
        passes.of_pass("second", "before").as_deref(),
        Some(format!("{ONE}\n{TWO}\n").as_str())
    );
}

#[test]
fn a_pass_goes_on_without_the_tests_on_the_unchanged_code_only_if_they_passed() {
    for (prints, skips) in [
        (String::new(), None),
        (
            "FAILED   Unmutated baseline in 3.2s build + 2.0s test\n".to_owned(),
            None,
        ),
        // Five times as long is less than the minimum.
        (
            baseline_passed("2.0s"),
            Some(" --baseline skip --timeout 120"),
        ),
        (
            baseline_passed("24.1s"),
            Some(" --baseline skip --timeout 121"),
        ),
    ] {
        let stopped = Stopped::run(
            Some(&Pass {
                caught: &[ONE],
                missed: &[TWO],
                prints,
                stops: true,
                ..Pass::default()
            }),
            None,
        );
        let passes = stopped.go_on(
            &[],
            Some(&Pass {
                code: 2,
                missed: &[TWO],
                ..Pass::default()
            }),
            Some(&Pass {
                caught: &[TWO],
                prints: baseline_passed("1.0s"),
                ..Pass::default()
            }),
        );

        let shown = passes.assert_code(0);
        assert!(
            shown.ends_with(
                "Both passes: 2 mutants, 2 caught, 0 missed, 0 timed out, 0 unviable\n\
                 Timed out: 0 in the first pass, 0 in the second\n"
            ),
            "{shown}"
        );
        let first = passes
            .of_pass("first", "arguments")
            .expect("it should start");
        let expected = format!(
            " --package=nook-agent --package=nook-cli --package=nook-core --package=nook-presets \
             --package=nook-shell --package=nook-test-reader --package=nook-test-support --package=nook-tui --iterate{}\n",
            skips.unwrap_or_default()
        );
        assert!(first.ends_with(&expected), "{first}");
        assert_eq!(
            passes.of_pass("first", "before").as_deref(),
            Some(format!("{ONE}\n").as_str())
        );
        // The second pass did not run before, so it runs its tests on the unchanged code.
        let second = passes
            .of_pass("second", "arguments")
            .expect("it should start");
        assert!(second.ends_with(" --iterate\n"), "{second}");
        // A run that goes on from this one leaves them out again.
        let timeout = passes.record("again/first-pass.timeout");
        let given = skips.map(|skips| skips.rsplit(' ').next().unwrap_or_default().to_owned());
        assert_eq!(timeout.map(|timeout| timeout.trim().to_owned()), given);
    }
}

#[test]
fn a_run_with_arguments_does_not_go_on() {
    let stopped = Stopped::run(
        Some(&LEAVES_THREE),
        Some(&Pass {
            caught: &[TWO],
            prints: baseline_passed("30.1s"),
            stops: true,
            ..Pass::default()
        }),
    );
    let passes = stopped.go_on(
        &["--shard", "0/2"],
        None,
        Some(&Pass {
            caught: &[ONE, TWO, THREE, FOUR],
            ..Pass::default()
        }),
    );

    let shown = passes.assert_code(0);
    assert!(!shown.contains("Going on"), "{shown}");
    let second = passes
        .of_pass("second", "arguments")
        .expect("it should start");
    assert!(second.ends_with(" --shard 0/2\n"), "{second}");
    assert_eq!(passes.of_pass("second", "before").as_deref(), Some(""));
}
