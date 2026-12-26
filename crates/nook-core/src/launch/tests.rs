use std::fs;
use std::path::Path;
use std::process::Stdio;

use nook_test_support::{TempHome, is_live_process, write_executable};
use pty_process::Pty;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

use super::{Launch, Launched, Output, never_ran};
use crate::error::describe;
use crate::spawn;
use crate::supervisor::{Spawned, Supervisor};
use crate::terminal::TerminalSize;

/// Writes down what a process can see of how it was started. It gets the name of the file for that
/// first. Its ID is there only in comparison with the group and the session that it leads.
const LOOKS: &str = r#"
use POSIX qw(:signal_h :unistd_h);
open(my $out, '>', shift @ARGV) or die;
print $out "args ", join(" ", map("<$_>", @ARGV)), "\n";
print $out "$_=$ENV{$_}\n" for sort keys %ENV;
print $out "in ", getcwd(), "\n";
print $out "leads ", (getpgrp() == $$ ? 1 : 0), "\n";
for my $fd (0 .. 255) {
    next if $fd == fileno($out);
    my @stat = POSIX::fstat($fd) or next;
    # The number of the pipe that tells what a step left depends on the files of the daemon.
    # Each terminal has another device.
    my $device = isatty($fd) ? "terminal" : $stat[6];
    print $out "file ", ($fd > 9 ? "pipe" : $fd), " mode $stat[2] device $device\n";
}
my $blocked = POSIX::SigSet->new;
sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $blocked);
for my $signal (1 .. 31) {
    next if $signal == SIGKILL || $signal == SIGSTOP;
    my $old = POSIX::SigAction->new;
    sigaction($signal, undef, $old);
    print $out "signal $signal ", $old->handler, " ", $blocked->ismember($signal), "\n";
}
for my $fd (0 .. 2) {
    print $out "terminal $fd ", (ttyname($fd) ? 1 : 0), " ";
    print $out (isatty($fd) && tcgetpgrp($fd) == $$ ? 1 : 0), "\n";
}
if (isatty(0)) {
    print $out "size ", `stty size`;
    print $out "typed ", scalar <STDIN>;
}
close($out);
exit 7;
"#;

fn null() -> Output {
    Output::To([Stdio::null(), Stdio::null()])
}

/// `program` with the environment and the directory of a step.
fn command(program: &str, args: &[&str], dir: &Path) -> Command {
    let mut command = Command::new(program);
    command.args(args).current_dir(dir).env_clear();
    command.env("PATH", "/usr/bin:/bin");
    command
}

fn launch(command: &Command, output: Output) -> (Spawned, Launch) {
    let launched = Supervisor::new().launch(command, output, false);
    launched.unwrap()
}

/// What [`LOOKS`] sees in `home`, once with the wait and once without. `start` starts it, and gets
/// whether it waits.
async fn both(
    home: &TempHome,
    mut start: impl AsyncFnMut(Command, bool) -> (Spawned, Option<Launch>, Option<Pty>),
) -> [String; 2] {
    let mut seen = [const { String::new() }; 2];
    for (waits, seen) in [true, false].into_iter().zip(&mut seen) {
        let file = home.path().join("seen");
        let args = ["-e", LOOKS, file.to_str().unwrap()];
        let mut looks = command("perl", &args, home.path());
        looks.args(["", "a b", "--flag", "two\nlines", "__launch"]);
        looks.env("EMPTY", "").env("LINES_OF_IT", "one\ntwo");
        let (process, launch, _terminal) = start(looks, waits).await;
        if let Some(launch) = launch {
            assert!(matches!(launch.let_go().await.unwrap(), Launched::Runs));
        }
        assert_eq!(process.wait().await.unwrap().code(), Some(7));
        *seen = fs::read_to_string(&file).unwrap();
        fs::remove_file(file).unwrap();
    }
    seen
}

#[tokio::test]
async fn a_command_sees_nothing_of_the_wait() {
    let home = TempHome::new();
    let [waited, direct] = both(&home, async |mut command, waits| {
        if waits {
            let (process, launch) = launch(&command, null());
            return (process, Some(launch), None);
        }
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let process = Supervisor::new().spawn(command, None);
        (process.unwrap(), None, None)
    })
    .await;

    assert_eq!(waited, direct);
    let args = "args <> <a b> <--flag> <two\nlines> <__launch>\nEMPTY=\nLINES_OF_IT=one\ntwo\n";
    assert!(waited.starts_with(args), "{waited}");
    assert!(waited.contains("\nleads 1\n"), "{waited}");
    assert!(waited.contains("\nterminal 0 0 0\n"), "{waited}");
}

/// Also gets the size and the input that came while it waited.
#[tokio::test]
async fn a_command_on_a_terminal_sees_nothing_of_the_wait() {
    let home = TempHome::new();
    let [waited, direct] = both(&home, async |command, waits| {
        let (mut pty, terminal) = spawn::open_terminal(TerminalSize::DEFAULT).unwrap();
        let (process, launch) = if waits {
            let (process, launch) = launch(&command, Output::Terminal(terminal));
            (process, Some(launch))
        } else {
            let process = Supervisor::new().spawn(command, Some(terminal));
            (process.unwrap(), None)
        };
        pty.resize(pty_process::Size::new(33, 101)).unwrap();
        pty.write_all(b"early\n").await.unwrap();
        (process, launch, Some(pty))
    })
    .await;

    // The other one can have looked before the terminal got another size.
    let but_size = |seen: &str| {
        let lines = seen.lines().filter(|line| !line.starts_with("size "));
        lines.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(but_size(&waited), but_size(&direct));
    for part in ["leads 1", "terminal 0 1 1", "size 33 101", "typed early"] {
        assert!(waited.contains(&format!("\n{part}\n")), "{part}: {waited}");
    }
}

#[tokio::test]
async fn a_process_that_is_not_let_go_ends_and_never_runs_its_command() {
    let home = TempHome::new();
    let touch = |name| command("touch", &[name], home.path());
    let (first, launch_first) = launch(&touch("first"), null());
    let (second, launch_second) = launch(&touch("second"), null());
    let second_id = second.pgid;

    // The second process does not hold the socket of the first one.
    drop(launch_first);
    assert_eq!(first.wait().await.unwrap().code(), Some(1));
    assert!(!home.path().join("first").exists());
    assert!(is_live_process(second_id), "it still waits");

    assert!(matches!(launch_second.let_go().await, Ok(Launched::Runs)));
    assert!(second.wait().await.unwrap().success());
    assert!(home.path().join("second").exists());
}

#[tokio::test]
async fn a_command_that_cannot_start_has_the_error_that_it_has_without_the_wait() {
    let home = TempHome::new();
    let locked = home.path().join("locked");
    fs::write(&locked, "").unwrap();
    let gone = home.path().join("gone");
    for (program, dir, says) in [
        ("no-such-program", home.path(), "(os error 2)"),
        ("/no/such/program", home.path(), "(os error 2)"),
        (locked.to_str().unwrap(), home.path(), "(os error 13)"),
        ("true", &gone, "(os error 2)"),
    ] {
        let command = || command(program, &[], dir);
        let direct = Supervisor::new().spawn(command(), None).unwrap_err();
        let waited = match Supervisor::new().launch(&command(), null(), false) {
            Ok((process, launch)) => {
                let error = launch.let_go().await.unwrap_err();
                assert_eq!(process.wait().await.unwrap().code(), Some(1));
                error
            }
            Err(error) => error,
        };
        let waited = describe(&waited);
        assert_eq!(waited, describe(&direct));
        let start = format!("could not start {program:?}: ");
        assert!(
            waited.starts_with(&start) && waited.ends_with(says),
            "{waited}"
        );
    }
}

#[tokio::test]
async fn a_command_does_not_start_without_the_program_that_waits() {
    let home = TempHome::new();
    let supervisor = Supervisor::with_program(home.path().join("nook"));
    let command = command("true", &[], home.path());
    let error = supervisor.launch(&command, null(), false).unwrap_err();
    assert_eq!(
        describe(&error),
        "could not start \"true\": could not find the nook executable, which starts it"
    );
}

/// As if `nook` was replaced by one that does not know how to wait, or by something else.
#[tokio::test]
async fn a_program_that_does_not_wait_does_not_pass_for_the_command() {
    let home = TempHome::new();
    let nook = home.path().join("nook");
    let supervisor = Supervisor::with_program(nook.clone());
    let command = command("true", &[], home.path());
    let replaced = "; was nook replaced while the daemon ran?";
    for (script, ended, asks) in [
        ("exit 0", "exited with code 0", replaced),
        ("exit 2", "exited with code 2", replaced),
        // This says nothing about the program, because anybody can have sent the signal.
        ("kill -TERM $$", "was killed by signal 15", ""),
    ] {
        write_executable(&nook, &format!("#!/bin/sh\n{script}\n"));
        let (process, launch) = supervisor.launch(&command, null(), false).unwrap();
        let Launched::Ended { program } = launch.let_go().await.unwrap() else {
            panic!("{script}");
        };
        let error = never_ran(&program, process.wait().await.unwrap());
        let expected = format!("could not start \"true\": the nook that starts it {ended}{asks}");
        assert_eq!(describe(&error), expected);
    }
}
