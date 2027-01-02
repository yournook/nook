//! The login shell of the person in a terminal of nook, in the worktree of a task or in the clone of
//! a project.
//!
//! It is no agent. [`crate::service::peer`] takes what runs in it for a person, so only a person may
//! open it, type in it, or read it. Nothing of it is kept: neither what it prints nor, once it is
//! over, that it ran.

use std::ffi::{OsStr, OsString};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{io, iter};

use nook_protocol::open_terminal::{InUse, TerminalOf, TerminalState};
use nook_protocol::project::ProjectName;
use nook_protocol::task::{TaskId, event::StartedBy};
use tokio::process::Command;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use crate::Error;
use crate::run::seats::{Alone, Over, Seats};
use crate::run::step::TERM;
use crate::run::terminal::{Attachment, Terminal, TerminalSize};
use crate::system::environment::{Environment, FALLBACK_SHELL, TASK_VARIABLES};
use programs::{AtPrompt, Line};

pub(crate) mod programs;

/// How long the programs in a terminal have to end by themselves once it is closed.
pub(crate) const HANG_UP_TIME: Duration = Duration::from_secs(2);

/// How often it looks whether a program that nobody watches has ended.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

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

    pub(crate) fn has_started(&self, pgid: u32, line: Line) {
        self.at_prompt.set_shell(pgid, line);
    }

    /// `None` if it is about to end.
    pub(crate) fn attach(&self, size: TerminalSize) -> Option<Attachment> {
        (!self.is_ending()).then(|| self.terminal.attach(size))
    }

    /// Call this where it may block.
    pub(crate) fn state(&self) -> Result<TerminalState, Error> {
        let programs = self.programs().map_err(|error| {
            Error::failed("could not find out what runs in a terminal of nook", error)
        })?;
        Ok(TerminalState {
            clients: self.terminal.clients(),
            programs,
        })
    }

    fn programs(&self) -> io::Result<Vec<String>> {
        self.at_prompt.programs(self.terminal.is_typed())
    }

    /// Fails if the terminal is in use. Every way that ends one without the person who opened it goes
    /// through this or [`busy`](Self::busy). For a lead, one that is open is always in use.
    fn ensure_unused(&self, by: StartedBy, refusal: &dyn Fn(&str) -> String) -> Result<(), Error> {
        let in_use = match by {
            _ if self.is_ending() => None,
            StartedBy::Lead => Some(InUse::for_a_lead()),
            StartedBy::Person => self.state()?.in_use(),
        };
        in_use.map_or(Ok(()), |InUse { now, kept }| {
            Err(Error::TerminalInUse {
                text: refusal(kept),
                now: refusal(&now),
            })
        })
    }

    /// The name of what has to end before a daemon may that `by` wants to end. `None` if nothing
    /// has to, also if somebody looks at a shell that waits for a command: that comes back with the
    /// next daemon. Call this where it may block.
    pub(crate) fn busy(&self, by: StartedBy) -> Option<String> {
        let programs = match by {
            _ if self.is_ending() => return None,
            StartedBy::Lead => self.at_prompt.shell_name(),
            StartedBy::Person => self.programs(),
        };
        match programs {
            Ok(programs) => programs.into_iter().next(),
            Err(error) => {
                tracing::warn!(%error, "taking a terminal for a busy one");
                Some("something".to_owned())
            }
        }
    }

    /// Returns each time that nobody uses the terminal anymore, after somebody has looked at it.
    pub(crate) async fn until_left(self: &Arc<Self>) {
        let mut clients = self.terminal.client_count();
        // It can only fail once the shell is gone, and nobody asks then.
        let _ = clients.wait_for(|&count| count > 0).await;
        loop {
            let _ = clients.wait_for(|&count| count == 0).await;
            let this = Arc::clone(self);
            let is_free =
                spawn_blocking(move || this.state().is_ok_and(|state| state.in_use().is_none()));
            if is_free
                .await
                .expect("looking into a terminal does not panic")
            {
                return;
            }
            sleep(LOOK_AGAIN).await;
        }
    }

    /// Whether `only` this paired device has opened it, or any.
    pub(crate) fn is_of_device(&self, only: Option<&str>) -> bool {
        let device = self.device.as_deref();
        device.is_some_and(|device| only.is_none_or(|only| only == device))
    }

    pub(crate) fn is_ending(&self) -> bool {
        self.ends.load(Ordering::SeqCst)
    }

    pub(crate) fn set_ending(&self) {
        self.ends.store(true, Ordering::SeqCst);
        self.at_prompt.set_ending();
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

/// Whoever has this may take away where the shell is: nobody uses the terminal there, and nobody can
/// open or show one.
pub(crate) struct Unused {
    pub(crate) shell: Option<Arc<Shell>>,
    _alone: Alone,
}

/// Each has the time that it needs to end, and all of them have it at once.
pub(crate) async fn end_all(shells: impl Iterator<Item = &Arc<Shell>> + Clone) {
    for shell in shells.clone() {
        shell.stop();
    }
    for shell in shells {
        shell.until_over().await;
    }
}

impl Terminals {
    /// Fails if somebody uses the terminal of the task, with what they can do. Call this where it
    /// may block. Only a person can ask for what needs this.
    pub(crate) fn ensure_unused(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let shell = self.seat(&of_task(project, id)).program();
        let unused = |shell: Arc<Shell>| shell.ensure_unused(StartedBy::Person, &not_free(id));
        shell.map_or(Ok(()), unused)
    }

    /// Fails if the terminal of the task is [in use](Shell::ensure_unused) for who wants to take away
    /// the worktree. Otherwise it stays so. Call this where it may block.
    pub(crate) fn hold_unused(
        &self,
        project: &ProjectName,
        id: TaskId,
        by: StartedBy,
    ) -> Result<Unused, Error> {
        self.hold(&of_task(project, id), by, &not_free(id))
    }

    /// Like [`hold_unused`](Self::hold_unused), for the clone of a project and its `tasks`.
    pub(crate) fn hold_project(
        &self,
        project: &ProjectName,
        tasks: impl Iterator<Item = TaskId>,
        by: StartedBy,
    ) -> Result<Vec<Unused>, Error> {
        let all = iter::once(None).chain(tasks.map(Some));
        let hold = |task| {
            let of = TerminalOf {
                project: project.clone(),
                task,
            };
            self.hold(&of, by, &|why| {
                let place = match task {
                    Some(task) => format!("task {task}"),
                    None => "its clone".to_owned(),
                };
                let close = close_command(task);
                format!(
                    "the project was not removed, because {place} is not free: {why}; `{close}` \
                     ends that"
                )
            })
        };
        all.map(hold).collect()
    }

    fn hold(
        &self,
        of: &TerminalOf,
        by: StartedBy,
        refusal: &dyn Fn(&str) -> String,
    ) -> Result<Unused, Error> {
        let seat = self.seat(of);
        let alone = seat.alone_now();
        let shell = seat.program();
        if let Some(shell) = &shell {
            shell.ensure_unused(by, refusal)?;
        }
        Ok(Unused {
            shell,
            _alone: alone,
        })
    }
}

fn not_free(id: TaskId) -> impl Fn(&str) -> String {
    move |why| {
        let close = close_command(Some(id));
        format!("the worktree of task {id} is not free: {why}; `{close}` ends that")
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
