//! The line that says that there is a newer version, at most once a day.
//!
//! A command only reads the last answer. If that is old, it starts a process that asks for the next
//! one and that nobody waits for.

use std::io::{self, IsTerminal as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::SystemTime;

use nook_client::data_dir;
use nook_client::update::{Version, is_wanted, keep_answer, look, other_command, own_program};
use nook_core::system::paths::NookDir;
use rustix::process::{getpgrp, getpid};

use super::release::Source;

/// Only if a person has typed the command.
pub fn show() {
    if is_typed() {
        // What goes wrong here is not about the command, which has done its work.
        let _ = look_and_tell();
    }
}

fn is_typed() -> bool {
    !std::env::args_os().any(|arg| arg == "--json")
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        // A shell gives each command that somebody types a process group of its own. What a
        // script runs is in that of the script.
        && getpgrp() == getpid()
}

fn look_and_tell() -> anyhow::Result<()> {
    let nook = data_dir::own()?;
    if !is_wanted(&nook) {
        return Ok(());
    }
    let found = look(&nook, SystemTime::now())?;
    let program = own_program()?;
    if let Some(newer) = found.newer {
        let command = other_command(&program).unwrap_or("nook self update");
        let own = Version::own();
        writeln!(
            io::stderr(),
            "nook {newer} is available, and this is {own}. Run `{command}` to get it."
        )?;
    }
    if found.is_due {
        Command::new(program)
            .args(["self", "ask"])
            .current_dir("/")
            // Ctrl-C in the terminal does not reach it.
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

pub fn ask(nook: &NookDir) -> anyhow::Result<()> {
    let source = Source::from_environment()?;
    let newest = source.newest()?;
    // Without them, a screen still tells of the version, with the address of its page.
    let notes = { (newest > Version::own()).then(|| source.notes(newest)) }.and_then(Result::ok);
    Ok(keep_answer(nook, newest, notes.as_deref())?)
}
