//! Tests of `scripts/mutants.sh`, the gate "mutants" of this repository, with a fake
//! `cargo` that leaves behind what killed tests leave.

use std::fs;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use nook_test_support::{
    TempHome, kill_process_group, run_until_stopped, wait_until, wait_while, write_executable,
};
use rustix::process::{Pid, Signal, kill_process_group as signal_group, test_kill_process};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/mutants.sh");
const LONG: Duration = Duration::from_secs(30);

fn wait_until_gone(pid: Pid) {
    wait_until(LONG, || match test_kill_process(pid) {
        Ok(()) => Err(format!("{pid:?} still runs")),
        Err(_) => Ok(()),
    });
}

/// The script, running with the fake `cargo`.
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
    /// Starts the script. The fake `cargo` leaves a home that cannot be deleted at
    /// once, a copy of the source code, a daemon of nook, and a process in a session
    /// of its own that ignores every polite signal. Then it runs `ends`.
    fn start(ends: &str) -> Self {
        let home = TempHome::new();
        let path = |name: &str| home.path().join(name);
        for directory in ["bin", "check"] {
            fs::create_dir(path(directory)).expect("the directory should be created");
        }
        fs::write(path("diff"), "").expect("the diff should be written");
        let cargo = format!(
            "#!/bin/sh\n\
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
            waits = wait_while("[ ! -s \"$records/detached\" ]"),
        );
        write_executable(&path("bin/cargo"), &cargo);
        let tools = std::env::var("PATH").expect("PATH is set");
        let script = home
            .command(SCRIPT)
            .env(
                "PATH",
                format!("{}:{tools}", home.path().join("bin").display()),
            )
            .env("NOOK_TEST_TMP", home.path())
            .env("NOOK_DIFF", path("diff"))
            .env("NOOK_CHECK_DIR", path("check"))
            .args(["--shard", "0/2"])
            .stdin(Stdio::null())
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
    let mut run = Run::start("exit 2");

    let status = run.script.wait().expect("the script can be waited for");

    assert_eq!(status.code(), Some(2));
    run.assert_nothing_is_left();
    bystander.assert_untouched();
    let arguments = run.record("arguments");
    assert!(arguments.starts_with("mutants --no-config "), "{arguments}");
    assert!(arguments.ends_with(" --shard 0/2"), "{arguments}");
    // SIGINT still stops what the tests start.
    assert_eq!(run.record("interrupted"), "130");
}

#[test]
fn the_script_leaves_nothing_behind_when_it_is_stopped() {
    let other = TempHome::new();
    let mut bystander = Bystander::start(other.path());
    let mut run = Run::start(&run_until_stopped());
    run.wait_until_ready();

    let group = Pid::from_child(&run.script);
    signal_group(group, Signal::TERM).expect("the script should run");
    let status = run.script.wait().expect("the script can be waited for");

    assert_eq!(status.code(), Some(143), "{:?}", status.signal());
    run.assert_nothing_is_left();
    bystander.assert_untouched();
}

/// Nook sends SIGKILL to the group of a gate some seconds after SIGTERM.
#[test]
fn the_script_cleans_up_also_when_it_is_killed_after_it_was_asked_to_stop() {
    let mut run = Run::start(&run_until_stopped());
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
