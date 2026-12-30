//! What the scripts of tests run, in one program: the fake agents, and a helper that waits, stays, or
//! leaves its session. The first argument says which. `nook-test-support` has the functions with which
//! tests use it, and its `README.md` the rules.
//!
//! It depends on no crate of Nook, see `Cargo.toml`.

mod claude;
mod codex;
mod files;
mod lead;
mod listen;
mod look;
mod stay;
mod wait;

use std::fmt::Display;
use std::io::{Write as _, stdout};
use std::process::exit;

/// Does what the arguments of this process say.
pub fn run() {
    // Not `args`, which would panic for what is no UTF-8.
    let mut args = std::env::args_os().map(|arg| arg.to_string_lossy().into_owned());
    let args: Vec<String> = args.by_ref().skip(1).collect();
    let Some((name, args)) = args.split_first() else {
        fail("no command");
    };
    match name.as_str() {
        "claude" => claude::run(args),
        "codex" => codex::run(args),
        "lead" => lead::run(args),
        "listen" => listen::run(args),
        "look" => look::run(args),
        "now" => say(format!("{}\n", wait::now().as_millis())),
        "print" => wait::print(args),
        "stay" => stay::run(args),
        "wait" => wait::run(args),
        _ => fail(format!("there is no command {name:?}")),
    }
}

/// Ends the process, which can do nothing without what is missing.
fn fail(why: impl Display) -> ! {
    eprintln!("nook-fakes: {why}");
    exit(255)
}

/// Prints `text` at once. If nobody can read it anymore, the process ends, as one does that gets
/// SIGPIPE, which no program in Rust gets.
fn say(text: impl AsRef<[u8]>) {
    let mut out = stdout().lock();
    let said = out.write_all(text.as_ref()).and_then(|()| out.flush());
    if said.is_err() {
        exit(1);
    }
}
