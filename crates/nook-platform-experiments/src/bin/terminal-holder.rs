//! Stands in for a daemon that owns the terminal of an agent: runs a
//! shell script on a new pseudo-terminal, prints the process ID of the shell,
//! and then does nothing until it is killed.

use std::process::Command;
use std::thread;

use nook_platform_experiments::TerminalSession;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(args.next().expect("usage: terminal-holder <script> [args]"))
        .arg("sh")
        .args(args);
    let session = TerminalSession::start(command, 24, 80);
    println!("{}", session.sid);
    loop {
        thread::park();
    }
}
