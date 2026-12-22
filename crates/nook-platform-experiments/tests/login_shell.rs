use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use nook_platform_experiments::{KillOnDrop, os_version, report, version_of};
use nook_test_support::{
    TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
};

const EXPERIMENT: &str = "login-shell";

const DEADLINE: Duration = Duration::from_secs(10);

const HANG_DEADLINE: Duration = Duration::from_secs(2);

const MARKER: &str = "NOOK_ENV_BEGIN";

fn print_marker_then_env() -> String {
    format!(r"printf '{MARKER}\0'; env -0")
}

fn position_after_marker(stdout: &[u8]) -> Option<usize> {
    let marker = format!("{MARKER}\0");
    let marker = marker.as_bytes();
    let start = stdout
        .windows(marker.len())
        .position(|window| window == marker)?;
    Some(start + marker.len())
}

/// `setsid(1)` is not on macOS; Perl is on both platforms.
const SETSID: &str = "use POSIX; POSIX::setsid() or die $!; exec @ARGV or die $!";

fn shells() -> Vec<PathBuf> {
    ["zsh", "bash"]
        .iter()
        .map(|name| {
            ["/bin", "/usr/bin"]
                .iter()
                .map(|dir| Path::new(dir).join(name))
                .find(|path| path.exists())
                .unwrap_or_else(|| panic!("{name} should be installed in /bin or /usr/bin"))
        })
        .collect()
}

fn name(shell: &Path) -> String {
    let name = shell.file_name().expect("a shell path has a file name");
    name.to_string_lossy().into_owned()
}

/// Writes the same login profile for `zsh` and `bash` in `home`. It sets
/// `NOOK_PROFILE`, runs `line`, then sets `NOOK_PROFILE_END`, so the
/// environment shows whether the profile ran past `line`.
fn write_profile(home: &Path, line: &str) {
    let profile = format!("export NOOK_PROFILE=loaded\n{line}\nexport NOOK_PROFILE_END=reached\n");
    for file in [".zprofile", ".bash_profile"] {
        fs::write(home.join(file), &profile).expect("the profile should be written");
    }
}

#[derive(Debug, Clone, Copy)]
enum Outcome {
    Finished(ExitStatus),
    TimedOut,
}

struct Run {
    outcome: Outcome,
    stdout: Vec<u8>,
    stderr: String,
    elapsed: Duration,
}

impl Run {
    fn env(&self) -> Option<BTreeMap<String, String>> {
        let start = position_after_marker(&self.stdout)?;
        let env = self.stdout[start..]
            .split(|&byte| byte == 0)
            .filter(|entry| !entry.is_empty())
            .filter_map(|entry| {
                let entry = String::from_utf8_lossy(entry);
                let (key, value) = entry.split_once('=')?;
                Some((key.to_owned(), value.to_owned()))
            })
            .collect();
        Some(env)
    }

    fn printed_before_marker(&self) -> String {
        let end = position_after_marker(&self.stdout)
            .map_or(self.stdout.len(), |after| after - MARKER.len() - 1);
        String::from_utf8_lossy(&self.stdout[..end]).into_owned()
    }

    fn succeeded(&self) -> bool {
        matches!(self.outcome, Outcome::Finished(status) if status.success())
    }

    fn exit_code(&self) -> Option<i32> {
        match self.outcome {
            Outcome::Finished(status) => status.code(),
            Outcome::TimedOut => None,
        }
    }
}

/// Runs `shell -l -c command` with `home` as `HOME`, stdin closed, and no
/// terminal.
fn run_login_shell(shell: &Path, home: &Path, command: &str, deadline: Duration) -> Run {
    let start = Instant::now();
    let mut child = Command::new("perl")
        .args(["-e", SETSID, "--"])
        .arg(shell)
        .args(["-l", "-c", command])
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("SHELL", shell)
        .env("USER", "nook")
        .env("LOGNAME", "nook")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the login shell should start");
    // After setsid, the shell leads its own process group.
    let pgid = child.id();
    let _cleanup = KillOnDrop {
        groups: vec![pgid],
        pids: Vec::new(),
    };

    let mut stdout_pipe = child.stdout.take().expect("stdout is piped");
    let mut stderr_pipe = child.stderr.take().expect("stderr is piped");
    let stdout = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout_pipe.read_to_end(&mut bytes).map(|_| bytes)
    });
    let stderr = thread::spawn(move || {
        let mut text = String::new();
        stderr_pipe.read_to_string(&mut text).map(|_| text)
    });

    let mut finished = false;
    while !finished && start.elapsed() < deadline {
        finished = child
            .try_wait()
            .expect("the shell's status should be read")
            .is_some();
        if !finished {
            thread::sleep(Duration::from_millis(5));
        }
    }
    let elapsed = start.elapsed();
    if !finished {
        kill_process_group(pgid);
    }
    let status = child.wait().expect("the shell should be reaped");
    if !finished {
        wait_until(DEADLINE, || {
            match live_processes_in_group(pgid).as_slice() {
                [] => Ok(()),
                members => Err(format!("the hung shell's group still has {members:?}")),
            }
        });
    }
    Run {
        outcome: if finished {
            Outcome::Finished(status)
        } else {
            Outcome::TimedOut
        },
        stdout: stdout
            .join()
            .expect("stdout thread")
            .expect("stdout should be read"),
        stderr: stderr
            .join()
            .expect("stderr thread")
            .expect("stderr should be read"),
        elapsed,
    }
}

fn describe(run: &Run) -> String {
    let status = match run.outcome {
        Outcome::Finished(status) => status.to_string(),
        Outcome::TimedOut => "did not finish".to_owned(),
    };
    format!(
        "{status} in {:?}, stdout before the marker {:?}, stderr {:?}",
        run.elapsed,
        run.printed_before_marker(),
        run.stderr.trim()
    )
}

#[test]
fn a_clean_profile_loads_without_stdin_or_terminal() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let home = TempHome::new();
    write_profile(home.path(), "");
    for shell in shells() {
        let shell_name = name(&shell);
        report(
            EXPERIMENT,
            &format!(
                "{}: {}",
                shell.display(),
                version_of(&shell.to_string_lossy(), &["--version"])
            ),
        );

        let tty = run_login_shell(&shell, home.path(), "tty", DEADLINE);
        report(
            EXPERIMENT,
            &format!(
                "{shell_name} `tty`: {}",
                String::from_utf8_lossy(&tty.stdout).trim()
            ),
        );
        assert!(
            !tty.succeeded() && tty.exit_code().is_some(),
            "the shell should have no terminal"
        );

        let mut times: Vec<Duration> = (0..10)
            .map(|_| {
                let run = run_login_shell(&shell, home.path(), &print_marker_then_env(), DEADLINE);
                assert!(run.succeeded(), "{}", describe(&run));
                let env = run.env().expect("the marker should be printed");
                assert_eq!(env.get("NOOK_PROFILE").map(String::as_str), Some("loaded"));
                assert_eq!(
                    env.get("NOOK_PROFILE_END").map(String::as_str),
                    Some("reached")
                );
                assert!(run.printed_before_marker().is_empty(), "{}", describe(&run));
                run.elapsed
            })
            .collect();
        times.sort();
        report(
            EXPERIMENT,
            &format!(
                "{shell_name} -l -c 'env -0' over 10 runs: min {:?}, median {:?}, max {:?}",
                times[0], times[5], times[9]
            ),
        );
    }
}

#[test]
fn text_a_profile_prints_comes_before_the_environment() {
    let home = TempHome::new();
    write_profile(home.path(), "echo 'Welcome from the profile'");
    for shell in shells() {
        let run = run_login_shell(&shell, home.path(), &print_marker_then_env(), DEADLINE);
        report(
            EXPERIMENT,
            &format!("{} profile prints: {}", name(&shell), describe(&run)),
        );
        assert!(run.succeeded());
        assert_eq!(run.printed_before_marker(), "Welcome from the profile\n");
        let first = run
            .stdout
            .split(|&byte| byte == 0)
            .next()
            .unwrap_or_default();
        assert!(String::from_utf8_lossy(first).starts_with("Welcome"));
        let env = run.env().expect("the marker should be printed");
        assert_eq!(
            env.get("NOOK_PROFILE_END").map(String::as_str),
            Some("reached")
        );
    }
}

#[test]
fn a_profile_that_reads_stdin_or_the_terminal_does_not_wait() {
    let home = TempHome::new();
    for (case, line) in [
        ("reads stdin", "read answer; export NOOK_READ=$?"),
        (
            "reads /dev/tty",
            "read answer < /dev/tty; export NOOK_READ=$?",
        ),
    ] {
        write_profile(home.path(), line);
        for shell in shells() {
            let run = run_login_shell(&shell, home.path(), &print_marker_then_env(), DEADLINE);
            let env = run.env().unwrap_or_default();
            report(
                EXPERIMENT,
                &format!(
                    "{} profile {case}: {}; NOOK_READ={:?}, NOOK_PROFILE_END={:?}",
                    name(&shell),
                    describe(&run),
                    env.get("NOOK_READ"),
                    env.get("NOOK_PROFILE_END")
                ),
            );
            assert!(
                matches!(run.outcome, Outcome::Finished(_)),
                "the shell should not wait for input"
            );
        }
    }
}

#[test]
fn a_profile_that_hangs_needs_a_timeout() {
    let home = TempHome::new();
    write_profile(home.path(), &run_until_stopped());
    for shell in shells() {
        let run = run_login_shell(&shell, home.path(), &print_marker_then_env(), HANG_DEADLINE);
        report(
            EXPERIMENT,
            &format!("{} profile hangs: {}", name(&shell), describe(&run)),
        );
        assert!(
            matches!(run.outcome, Outcome::TimedOut),
            "the shell should still wait after {HANG_DEADLINE:?}"
        );
        assert!(run.env().is_none(), "no environment should be printed");
    }
}

#[test]
fn a_profile_that_exits_with_an_error_prints_no_environment() {
    let home = TempHome::new();
    write_profile(home.path(), "exit 3");
    for shell in shells() {
        let run = run_login_shell(&shell, home.path(), &print_marker_then_env(), DEADLINE);
        report(
            EXPERIMENT,
            &format!("{} profile exits 3: {}", name(&shell), describe(&run)),
        );
        assert_eq!(run.exit_code(), Some(3));
        assert!(run.env().is_none(), "no environment should be printed");
    }
}

#[test]
fn a_failing_command_in_a_profile_does_not_stop_it() {
    let home = TempHome::new();
    write_profile(home.path(), "false");
    for shell in shells() {
        let run = run_login_shell(&shell, home.path(), &print_marker_then_env(), DEADLINE);
        report(
            EXPERIMENT,
            &format!("{} profile runs `false`: {}", name(&shell), describe(&run)),
        );
        assert!(run.succeeded());
        let env = run.env().expect("the marker should be printed");
        assert_eq!(
            env.get("NOOK_PROFILE_END").map(String::as_str),
            Some("reached")
        );
    }
}
