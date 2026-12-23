//! The shell commands that wait, as the scripts of tests use them.

mod common;

use std::fs;
use std::io::{BufRead as _, BufReader};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::KillOnDrop;
use nook_test_support::{
    FakeAgent, FakeGitHub, Step, TempHome, Terminal, TerminalOptions, child_processes,
    end_with_the_parent, keep_printing, live_processes_in_group, run_until_stopped,
    wait_for_a_new_second, wait_for_window_size, wait_until, wait_until_exists, wait_until_written,
    wait_while_exists, wait_while_larger, wait_with_traps,
};

const LONG: Duration = Duration::from_secs(30);
const DIR_VAR: &str = "NOOK_WAITING_SCRIPTS_DIR";

/// Starts `script` in `dir` and in a process group of its own.
fn start(dir: &Path, script: &str) -> Child {
    Command::new("/bin/sh")
        .args(["-c", script])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("the script should start")
}

/// Checks that the shell with the pid `script` comes to wait in a single process.
#[track_caller]
fn assert_waits_in_one_process(script: u32) {
    let waiting = wait_until(LONG, || match child_processes(script)[..] {
        [process] => Ok(process),
        ref others => Err(others.to_vec()),
    });
    // A wait that starts a process in each round has another one, or none, at some of these.
    for _ in 0..5 {
        assert_eq!(child_processes(script), [waiting]);
        assert_eq!(child_processes(waiting), [0_u32; 0]);
    }
}

/// Goes in front of a wait in a script, whose perl then has the clock of [`stop_clock`].
const STOPPED_CLOCK: &str = "export PERL5LIB=\"$PWD\" PERL5OPT=-MClock";

/// Writes a clock that stands still until there is a file `new-second` in `dir`.
fn stop_clock(dir: &Path) {
    let clock = "package Clock; $^T = 1000; \
                 *CORE::GLOBAL::time = sub () { -e 'new-second' ? 1001 : 1000 }; 1;";
    fs::write(dir.join("Clock.pm"), clock).unwrap();
}

fn wait_until_gone(group: u32) {
    wait_until(LONG, || match live_processes_in_group(group) {
        left if left.is_empty() => Ok(()),
        left => Err(left),
    });
}

/// Checks that `waits` waits in a single process from before `change`, and that the script
/// goes on after it.
#[track_caller]
fn assert_waits_for(waits: &str, prepare: impl FnOnce(&Path), change: impl FnOnce(&Path)) {
    let home = TempHome::new();
    let dir = home.path();
    prepare(dir);
    let mut script = start(dir, &format!("{waits}; exit 7"));
    let _group = KillOnDrop(script.id());

    assert_waits_in_one_process(script.id());
    change(dir);

    let status = script.wait().expect("the script can be waited for");
    assert_eq!(status.code(), Some(7), "{waits}");
}

#[test]
fn a_script_waits_in_one_process_until_a_file_changes() {
    let write = |text: &'static str| move |dir: &Path| fs::write(dir.join("a file"), text).unwrap();
    let remove = |dir: &Path| fs::remove_file(dir.join("a file")).unwrap();

    assert_waits_for(&wait_until_exists("'a file'"), |_| {}, write(""));
    assert_waits_for(&wait_while_exists("\"$PWD/a file\""), write(""), remove);
    assert_waits_for(&wait_until_written("'a file'"), write(""), write("text"));
    assert_waits_for(
        &wait_while_larger("'a file'", 4),
        write("12345"),
        write("1234"),
    );
}

#[test]
fn the_traps_of_a_script_run_while_it_waits() {
    let home = TempHome::new();
    let waits = wait_with_traps(&wait_until_exists("go"));
    let script = format!("set -e; trap 'mkdir trapped' USR1; mkdir ready; {waits}; exit 7");
    let mut script = start(home.path(), &script);
    let _group = KillOnDrop(script.id());
    let is_there = |name: &str| fs::metadata(home.path().join(name)).map_err(|error| error.kind());
    wait_until(LONG, || is_there("ready"));

    // Also a second time, after the first one has interrupted it.
    for _ in 0..2 {
        let sent = Command::new("kill")
            .args(["-s", "USR1", &script.id().to_string()])
            .status();
        assert!(sent.expect("kill should run").success());
        wait_until(LONG, || is_there("trapped"));
        fs::remove_dir(home.path().join("trapped")).unwrap();
        assert_eq!(script.try_wait().unwrap(), None);
    }
    fs::write(home.path().join("go"), "").unwrap();

    assert_eq!(script.wait().unwrap().code(), Some(7));
}

#[test]
fn a_script_prints_as_often_as_it_is_told_to() {
    let output = Command::new("/bin/sh")
        .args(["-c", &keep_printing("it's $1\n", 3)])
        .output()
        .expect("the script should run");

    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"it's $1\nit's $1\nit's $1\n");
}

/// The test that is killed. It starts a script for each way to wait, prints their process
/// groups, and waits as well.
#[test]
#[ignore = "runs only as the killed test of `nothing_is_left_when_a_test_is_killed_while_scripts_wait`"]
fn killed_test_fixture() {
    let Some(dir) = std::env::var_os(DIR_VAR) else {
        return;
    };
    end_with_the_parent();
    let dir = Path::new(&dir);
    fs::write(dir.join("there"), "text").unwrap();
    stop_clock(dir);
    // If the command only ended without ending the shell, the script would go on.
    let mut scripts: Vec<Child> = [
        wait_until_exists("never"),
        wait_while_exists("there"),
        wait_until_written("never"),
        wait_while_larger("there", 1),
        format!("{STOPPED_CLOCK}; {}", wait_for_a_new_second()),
        // The input is no terminal, so it never has this size.
        wait_for_window_size(30, 90),
        wait_with_traps(&wait_until_exists("never")),
        keep_printing(".", 6000),
    ]
    .iter()
    .map(|waits| start(dir, &format!("{waits}; {waits}; touch went-on")))
    .collect();
    scripts.push(start(dir, &run_until_stopped()));

    let agent = FakeAgent::new()
        .step(Step::IgnoreSigterm)
        .step(Step::Background(vec![Step::WaitForFile(dir.join("never"))]))
        .step(Step::RunUntilStopped)
        .write_to(&dir.join("agent"));
    scripts.push(start(dir, &format!("exec '{}'", agent.path().display())));

    let github = FakeGitHub::new(dir);
    github.hang(true);
    let gh = "echo '{}' | github/bin/gh api --hostname github.com graphql --input -";
    scripts.push(start(dir, gh));
    wait_until(LONG, || fs::metadata(dir.join("github/hanging")));

    for script in &scripts {
        waiting_process_in_group(script.id());
    }

    // As a test does that runs its own binary as another process, such as a daemon.
    let other = Command::new(std::env::current_exe().unwrap())
        .args(["other_process_fixture", "--exact", "--ignored"])
        .env(DIR_VAR, dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0)
        .spawn();
    scripts.push(other.unwrap());
    wait_until(LONG, || fs::metadata(dir.join("other-runs")));

    let groups: Vec<String> = { scripts.iter() }
        .map(|script| script.id().to_string())
        .collect();
    println!("\ngroups {}", groups.join(" "));
    loop {
        std::thread::park();
    }
}

/// Waits until `perl`, which every way to wait runs, is in the process group.
fn waiting_process_in_group(group: u32) {
    wait_until(LONG, || {
        let ps = Command::new("ps")
            .args(["-A", "-o", "pgid=", "-o", "command="])
            .output()
            .expect("ps should run");
        let found = String::from_utf8_lossy(&ps.stdout).lines().any(|line| {
            let (pgid, command) = line.trim().split_once(' ').unwrap_or_default();
            pgid.parse() == Ok(group) && command.contains("perl")
        });
        found.then_some(()).ok_or(group)
    });
}

/// Another process of the killed test, which would run forever.
#[test]
#[ignore = "runs only as the other process of `killed_test_fixture`"]
fn other_process_fixture() {
    let Some(dir) = std::env::var_os(DIR_VAR) else {
        return;
    };
    end_with_the_parent();
    fs::write(Path::new(&dir).join("other-runs"), "").unwrap();
    loop {
        std::thread::park();
    }
}

/// `cargo mutants` and nextest kill a test that runs too long with `SIGKILL`, so it stops
/// nothing and deletes nothing.
#[test]
fn nothing_is_left_when_a_test_is_killed_while_scripts_wait() {
    let home = TempHome::new();
    let mut test = Command::new(std::env::current_exe().unwrap())
        .args(["killed_test_fixture", "--exact", "--ignored", "--nocapture"])
        .env(DIR_VAR, home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let groups: Vec<KillOnDrop> = BufReader::new(test.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find_map(|line| {
            let groups = line.strip_prefix("groups ")?.split(' ');
            Some(
                groups
                    .map(|group| KillOnDrop(group.parse().unwrap()))
                    .collect(),
            )
        })
        .expect("the test should print what it started");
    for group in &groups {
        assert_ne!(live_processes_in_group(group.0), [0_u32; 0]);
    }

    test.kill().unwrap();
    // A process that nobody has waited for still has its pid.
    assert_eq!(test.wait().unwrap().signal(), Some(9));

    for group in &groups {
        wait_until_gone(group.0);
    }
    assert!(!home.path().join("went-on").exists());
}

#[test]
fn a_script_waits_as_long_as_the_second_lasts() {
    assert_waits_for(
        &format!("{STOPPED_CLOCK}; {}", wait_for_a_new_second()),
        stop_clock,
        |dir| fs::write(dir.join("new-second"), "").unwrap(),
    );
}

#[test]
fn a_script_waits_for_a_new_second() {
    let script = format!("date +%s; {}; date +%s", wait_for_a_new_second());
    let output = Command::new("/bin/sh")
        .args(["-c", &script])
        .output()
        .expect("the script should run");

    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let seconds: Vec<u64> = text.lines().map(|line| line.parse().unwrap()).collect();
    assert!(seconds[1] > seconds[0], "{seconds:?}");
}

/// The size is that of the terminal, also if it changes while the script waits.
#[test]
fn a_script_waits_for_the_size_of_its_terminal() {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        &format!(
            "{}; echo first; {}; echo second",
            wait_for_window_size(30, 90),
            wait_for_window_size(20, 60)
        ),
    ]);
    let mut terminal = Terminal::spawn(command, &TerminalOptions::default().size(30, 90));

    terminal.wait_for_text(LONG, "first");
    assert_waits_in_one_process(terminal.pid());
    assert!(!terminal.screen_text().contains("second"));
    terminal.resize(20, 60);

    assert!(terminal.wait_for_exit(LONG).success());
    terminal.wait_for_text(LONG, "second");
}
