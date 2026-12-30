//! The line that says that there is a newer version, at most once a day.
//!
//! A command only reads the last answer. If that one is old, it starts a process that asks for
//! the next one and that nobody waits for, so a later command tells it.

use std::io::{self, IsTerminal as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::SystemTime;

use nook_core::records::config::home_settings;
use nook_core::system::paths::NookDir;
use nook_core::system::update::{Version, keep_answer, look};
use rustix::process::{getpgrp, getpid};

use super::release::Source;
use super::{is_from_homebrew, is_in_task, own_program};

/// The environment variable that turns this off, if it is not empty.
const NO_UPDATE_CHECK: &str = "NOOK_NO_UPDATE_CHECK";

/// Tells the user of a newer version after a command, if a person has typed that command.
pub fn show() {
    if is_wanted() {
        // What goes wrong here is not about the command, which has done its work.
        let _ = look_and_tell();
    }
}

fn is_wanted() -> bool {
    std::env::var_os(NO_UPDATE_CHECK).is_none_or(|value| value.is_empty())
        && !is_in_task()
        && !std::env::args_os().any(|arg| arg == "--json")
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        // A shell gives each command that somebody types a process group of its own. What a
        // script runs is in that of the script.
        && getpgrp() == getpid()
}

fn look_and_tell() -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    if !home_settings(&nook)?.update.check {
        return Ok(());
    }
    let found = look(&nook, SystemTime::now())?;
    let program = own_program()?;
    if let Some(newer) = found.newer {
        let command = if is_from_homebrew(&program) {
            "brew upgrade nook"
        } else {
            "nook self update"
        };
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

/// Asks for the newest version, and keeps the answer for [`show`].
pub fn ask(nook: &NookDir) -> anyhow::Result<()> {
    let newest = Source::from_environment()?.newest()?;
    Ok(keep_answer(nook, newest)?)
}
