//! A server that starts an `sshd` for each connection, for the case `ssh` of scripts/e2e.sh.

use std::fs::File;
use std::io;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::process::{Command, exit};
use std::thread::{scope, sleep, spawn};
use std::time::Duration;

use rustix::process::{Signal, kill_current_process_group, setpgid};
use signal_hook::consts::SIGTERM;
use signal_hook::iterator::Signals;

use crate::fail;
use crate::files::write;
use crate::wait::Test;

const ANY_PORT: &str = "127.0.0.1:0";

/// `listen <test> <sshd> <config> <log> <file for the port>`: passes on the bytes of each connection.
/// Once it is gone, so is every `ssh` and `sshd`. It ends with the script, also if something kills that.
pub(crate) fn run(args: &[String]) {
    let [script, sshd, config, log, port] = args else {
        fail("listen needs the script, sshd, its configuration, a log, and a file for the port");
    };
    let script = Test::of(script);
    // From here on, a signal to the group reaches only what this starts.
    setpgid(None, None).unwrap_or_else(|error| fail(error));
    let mut signals = Signals::new([SIGTERM]).unwrap_or_else(|error| fail(error));
    spawn(move || {
        signals.forever().next();
        let _ = kill_current_process_group(Signal::TERM);
        exit(0);
    });
    spawn(move || {
        while script.is_there() {
            sleep(Duration::from_secs(1));
        }
        let _ = kill_current_process_group(Signal::TERM);
    });
    let listener = TcpListener::bind(ANY_PORT).unwrap_or_else(|error| fail(error));
    let address = listener.local_addr().unwrap_or_else(|error| fail(error));
    write(port, address.port().to_string());
    for client in listener.incoming().flatten() {
        let mut command = Command::new(sshd);
        command.args(["-i", "-e", "-f", config]);
        let log = File::options().append(true).create(true).open(log);
        command.stderr(log.unwrap_or_else(|error| fail(error)));
        spawn(move || {
            if let Err(error) = serve(&client, command) {
                eprintln!("could not serve a connection: {error}");
            }
        });
    }
}

fn serve(client: &TcpStream, mut sshd: Command) -> io::Result<()> {
    // The sshd of macOS asks for the address of the other end, so a pair of sockets is not enough.
    let between = TcpListener::bind(ANY_PORT)?;
    let of_sshd = TcpStream::connect(between.local_addr()?)?;
    let (server, other) = between.accept()?;
    if of_sshd.local_addr()? != other {
        return Err(io::Error::other("somebody else connected"));
    }
    sshd.stdin(OwnedFd::from(of_sshd.try_clone()?));
    let mut child = sshd.stdout(OwnedFd::from(of_sshd)).spawn()?;
    // It has the ends of sshd, which are to close with that.
    drop(sshd);
    scope(|scope| {
        scope.spawn(|| pass_on(client, &server));
        pass_on(&server, client);
    });
    child.wait().map(drop)
}

/// Passes on what `from` says until one of both has ended, and ends both then.
fn pass_on(mut from: &TcpStream, mut to: &TcpStream) {
    let _ = io::copy(&mut from, &mut to);
    for end in [from, to] {
        let _ = end.shutdown(Shutdown::Both);
    }
}
