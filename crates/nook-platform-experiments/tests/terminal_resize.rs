use std::process::Command;
use std::time::Duration;

use nook_platform_experiments::{TerminalSession, os_version, report};

const EXPERIMENT: &str = "terminal-resize";
const DEADLINE: Duration = Duration::from_secs(10);

/// Prints when it starts and on `SIGWINCH`. In the foreground, it also prints
/// the size of the terminal each time, and reads lines. A job in the background
/// must not call `stty`: the one of Ubuntu 26.04 also sets the terminal, which
/// stops the job.
const PROGRAM: &str = r#"
$| = 1;
my ($name, $test) = @ARGV;
sub size { return "" if $name eq "background"; my $size = `stty size < /dev/tty`; chomp $size; $size }
$SIG{WINCH} = sub { print "$name SIGWINCH ", size(), "\n" };
print "$name start ", size(), "\n";
if ($name eq "background") { sleep 1 while kill 0, $test; exit }
while (1) {
    my $line = <STDIN>;
    next if !defined $line;
    chomp $line;
    print "$name read $line ", size(), "\n";
}
"#;

#[tokio::test]
async fn a_new_size_reaches_the_foreground_group() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let mut command = Command::new("bash");
    command.args([
        "-c",
        r#"set -m; perl -e "$1" background "$2" & perl -e "$1" foreground; exit"#,
        "bash",
        PROGRAM,
        &std::process::id().to_string(),
    ]);
    let mut session = TerminalSession::start(command, 24, 80);
    session.read_text(DEADLINE, "foreground start 24 80").await;
    session.read_text(DEADLINE, "background start").await;
    report(
        EXPERIMENT,
        "a size set before the start is there from the start",
    );

    session.resize(24, 80);
    session.send(b"one\r").await;
    session
        .read_text(DEADLINE, "foreground read one 24 80")
        .await;
    let output = String::from_utf8_lossy(&session.output).into_owned();
    assert!(!output.contains("SIGWINCH"), "{output:?}");
    report(EXPERIMENT, "setting the same size again sends no SIGWINCH");

    session.resize(50, 132);
    session
        .read_text(DEADLINE, "foreground SIGWINCH 50 132")
        .await;
    session.send(b"two\r").await;
    session
        .read_text(DEADLINE, "foreground read two 50 132")
        .await;
    let output = String::from_utf8_lossy(&session.output).into_owned();
    assert!(!output.contains("background SIGWINCH"), "{output:?}");
    report(
        EXPERIMENT,
        "a new size sends SIGWINCH to the foreground group only",
    );
}
