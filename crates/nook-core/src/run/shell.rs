//! The login shell of the person in a terminal of nook, in the worktree of a task or in the clone of
//! a project.
//!
//! It is no agent. [`crate::service::peer`] takes what runs in it for a person, so only a person may
//! open it, type in it, or read it. Nothing of it is kept: neither what it prints nor that it ran.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use nook_protocol::open_terminal::{TerminalOf, TerminalState};
use nook_protocol::project::ProjectName;
use nook_protocol::task::TaskId;
use tokio::process::Command;

use crate::Error;
use crate::run::seats::{Alone, Over, Seats};
use crate::run::step::TERM;
use crate::run::terminal::{Attachment, Terminal, TerminalSize};
use crate::system::environment::{Environment, FALLBACK_SHELL, TASK_VARIABLES};
use programs::AtPrompt;

pub(crate) mod programs;

/// How long the programs in a terminal have to end by themselves once it is closed.
pub(crate) const HANG_UP_TIME: Duration = Duration::from_secs(2);

pub(crate) type Terminals = Seats<TerminalOf, Shell>;

/// It is there from right before the shell starts until nothing of it runs anymore.
#[derive(Debug)]
pub struct Shell {
    terminal: Terminal,
    /// The paired device that opened it.
    device: Option<String>,
    at_prompt: Arc<AtPrompt>,
    ends: AtomicBool,
    over: Over,
}

impl Shell {
    pub(crate) fn new(mut terminal: Terminal, device: Option<String>) -> Arc<Self> {
        let at_prompt = Arc::<AtPrompt>::default();
        terminal.at_prompt = Some(Arc::clone(&at_prompt));
        Arc::new(Self {
            terminal,
            device,
            at_prompt,
            ends: AtomicBool::new(false),
            over: Over::default(),
        })
    }

    pub(crate) fn has_started(&self, pgid: u32) {
        self.at_prompt.set_shell(pgid);
    }

    /// `None` if it is about to end.
    pub(crate) fn attach(&self, size: TerminalSize) -> Option<Attachment> {
        (!self.is_ending()).then(|| self.terminal.attach(size))
    }

    /// Call this where it may block.
    pub(crate) fn state(&self) -> Result<TerminalState, Error> {
        let programs = self.at_prompt.programs().map_err(|error| {
            Error::failed("could not find out what runs in a terminal of nook", error)
        })?;
        Ok(TerminalState {
            clients: self.terminal.clients(),
            programs,
        })
    }

    pub(crate) fn is_of_device(&self, device: &str) -> bool {
        self.device.as_deref() == Some(device)
    }

    pub(crate) fn is_ending(&self) -> bool {
        self.ends.load(Ordering::SeqCst)
    }

    pub(crate) fn set_ending(&self) {
        self.ends.store(true, Ordering::SeqCst);
    }

    pub(crate) fn stop(&self) {
        self.set_ending();
        self.terminal.finish();
    }

    pub(crate) fn set_over(&self) {
        self.over.set();
    }

    pub(crate) async fn until_over(&self) {
        self.over.wait().await;
    }

    pub(crate) async fn end(&self) {
        self.stop();
        self.until_over().await;
    }
}

/// Whoever has this may take away the worktree: nobody uses the terminal in it, and nobody can open
/// or show one.
pub(crate) struct Unused {
    pub(crate) shell: Option<Arc<Shell>>,
    _alone: Alone,
}

impl Terminals {
    /// Fails if somebody uses the terminal of the task, with what they can do. Call this where it
    /// may block.
    pub(crate) fn ensure_unused(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let shell = self.seat(&of_task(project, id)).program();
        shell.map_or(Ok(()), |shell| ensure_unused(&shell, id))
    }

    /// Like [`ensure_unused`](Self::ensure_unused), and it stays so.
    pub(crate) fn hold_unused(&self, project: &ProjectName, id: TaskId) -> Result<Unused, Error> {
        let seat = self.seat(&of_task(project, id));
        let alone = seat.alone_now();
        let shell = seat.program();
        if let Some(shell) = &shell {
            ensure_unused(shell, id)?;
        }
        Ok(Unused {
            shell,
            _alone: alone,
        })
    }
}

fn ensure_unused(shell: &Shell, id: TaskId) -> Result<(), Error> {
    match shell.state()?.in_use() {
        None => Ok(()),
        Some(why) => Err(Error::refused(format!(
            "the worktree of task {id} is not free: {why}; `{}` ends that",
            close_command(Some(id))
        ))),
    }
}

pub(crate) fn of_task(project: &ProjectName, id: TaskId) -> TerminalOf {
    TerminalOf {
        project: project.clone(),
        task: Some(id),
    }
}

pub(crate) fn close_command(task: Option<TaskId>) -> String {
    match task {
        Some(task) => format!("nook terminal {task} --close"),
        None => "nook terminal --close".to_owned(),
    }
}

/// `environment` is that of the login shell of the person. What a project sets for its agents is not
/// for the person.
pub(crate) fn command(environment: &Environment, dir: &Path) -> Command {
    let of =
        |name: &str| { environment.variables().get(OsStr::new(name)) }.filter(|it| !it.is_empty());
    let shell = of("SHELL").map_or_else(|| FALLBACK_SHELL.into(), OsString::clone);
    let mut command = std::process::Command::new(&shell);
    environment.apply_alone(&mut command);
    for name in TASK_VARIABLES {
        command.env_remove(name);
    }
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|name| of(name).is_none())
    {
        // As other terminals do. Without it, a shell takes each byte of a character for one.
        command.env("LC_CTYPE", UTF_8);
    }
    // The dash makes it a login shell.
    let mut name = OsString::from("-");
    name.push(Path::new(&shell).file_name().unwrap_or(&shell));
    command.arg0(name).env("TERM", TERM).current_dir(dir);
    command.into()
}

const UTF_8: &str = if cfg!(target_os = "macos") {
    "UTF-8"
} else {
    "C.UTF-8"
};

#[cfg(test)]
mod tests;
