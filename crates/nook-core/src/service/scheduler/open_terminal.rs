//! The terminals of the person, see [`crate::run::shell`].

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use nook_protocol::open_terminal::{self, BusyTerminal, OpenTerminals, Opened, TerminalOf};
use nook_protocol::task::event::StartedBy;
use tokio::sync::{oneshot, watch};

use super::Scheduler;
use crate::Error;
use crate::records::config::load_project;
use crate::records::task::{Task, TaskId};
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::seats::{Alone, Seat};
use crate::run::shell::programs::Line;
use crate::run::shell::{self, HANG_UP_TIME, Shell};
use crate::run::terminal::{self, Attachment, Host, Screen, TerminalSize};
use crate::run::worktree::main_worktree;
use crate::system::error::describe;
use crate::system::private;
use crate::system::supervisor::Spawned;
use crate::system::supervisor::hang_up::hang_up;

struct Running<'h> {
    process: Spawned,
    line: Line,
    screen: Screen<'h>,
}

impl Scheduler {
    /// Of two that come at once, the second one finds the shell of the first.
    /// `device` is the paired one that asks, if one does.
    pub async fn open_terminal(
        &self,
        of: TerminalOf,
        device: Option<String>,
    ) -> Result<Opened, Error> {
        let seat = self.0.terminals.seat(&of);
        let alone = seat.alone().await;
        // Looked up now, because whoever removes a worktree holds the seat.
        let wanted = of.clone();
        let (dir, agent_works) = self.blocking(move |this| this.place_of(&wanted)).await?;
        let opened = |was_open| Opened {
            was_open,
            agent_works,
        };
        if let Some(shell) = seat.program() {
            if !shell.is_ending() {
                return Ok(opened(true));
            }
            shell.until_over().await;
        }
        let (tell, told) = oneshot::channel();
        let runs = self
            .clone()
            .run_shell(of, (dir, device), (seat, alone), tell);
        self.0.terminals.run(runs)?;
        // Without an answer, the daemon has ended it.
        let started = told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()));
        started.map(|()| opened(false))
    }

    pub async fn attach_terminal(
        &self,
        of: TerminalOf,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        let seat = self.0.terminals.seat(&of);
        // Not while somebody takes away the worktree because nobody uses the terminal.
        let _alone = seat.alone().await;
        let attached = seat.program().and_then(|shell| shell.attach(size));
        attached.ok_or_else(|| Error::other("this terminal is not open; `nook terminal` opens it"))
    }

    /// Ends the shell and everything that runs in it. Returns whether there was one.
    pub async fn close_terminal(&self, of: TerminalOf) -> Result<bool, Error> {
        let seat = self.0.terminals.seat(&of);
        let _alone = seat.alone().await;
        let shell = seat.program();
        if let Some(shell) = &shell {
            shell.end().await;
        }
        Ok(shell.is_some())
    }

    /// Returns whether there was one. Nobody can type in them anymore then, but what runs in them
    /// can take a moment to end.
    pub async fn close_terminals_of_device(&self, device: &str) -> bool {
        let mut was_open = false;
        for seat in self.0.terminals.all() {
            // One that opens just now counts too.
            let _alone = seat.alone().await;
            let shell = seat.program().filter(|shell| shell.is_of_device(device));
            if let Some(shell) = shell {
                shell.stop();
                was_open = true;
            }
        }
        was_open
    }

    /// Changes each time that one opens or closes.
    pub(crate) fn terminal_changes(&self) -> watch::Receiver<()> {
        self.0.terminals_changed.subscribe()
    }

    pub(super) fn has_terminal(&self, project: &ProjectName, id: TaskId) -> bool {
        self.0
            .terminals
            .seat(&shell::of_task(project, id))
            .program()
            .is_some()
    }

    pub(crate) fn open_terminals(&self, project: &ProjectName) -> OpenTerminals {
        let all = self.0.terminals.programs().into_iter();
        let mut open = OpenTerminals::default();
        for (of, _) in all.filter(|(of, _)| of.project == *project) {
            match of.task {
                Some(task) => open.tasks.push(task),
                None => open.clone = true,
            }
        }
        open.tasks.sort_unstable();
        open
    }

    /// Those that a daemon which `by` wants to end has to wait for. Call this where it may block.
    pub(super) fn busy_terminals(&self, by: StartedBy) -> Vec<BusyTerminal> {
        let all = self.0.terminals.programs().into_iter();
        let busy = all.filter_map(|(of, shell)| {
            let program = shell.busy(by)?;
            Some(BusyTerminal { of, program })
        });
        let mut busy: Vec<_> = busy.collect();
        busy.sort_by(|a, b| (&a.of.project, a.of.task).cmp(&(&b.of.project, b.of.task)));
        busy
    }

    /// Returns the directory and whether an agent works in it.
    fn place_of(&self, of: &TerminalOf) -> Result<(PathBuf, bool), Error> {
        let Some(id) = of.task else {
            let project = Registry::load(&self.0.nook)?.find_by_name(&of.project)?;
            return Ok((self.clone_dir(&project)?, false));
        };
        load_project(&self.0.nook, &of.project)?;
        let store = self.open_store(&of.project)?;
        let (task, history) = (store.task(id)?, store.history(id)?);
        if !history.has_recorded_worktree() || !task.worktree.is_dir() {
            return Err(Error::other(no_worktree(&task)));
        }
        let agent_works = open_terminal::agent_works(task.state);
        Ok((task.worktree, agent_works))
    }

    fn clone_dir(&self, project: &Project) -> Result<PathBuf, Error> {
        let dir = main_worktree(&self.0.nook.project_lock(&project.name), &project.git_dir)?;
        if !dir.is_dir() {
            return Err(Error::other(format!(
                "no terminal was opened, because the clone {} is not there",
                dir.display()
            )));
        }
        Ok(dir)
    }

    async fn run_shell(
        self,
        of: TerminalOf,
        (dir, device): (PathBuf, Option<String>),
        (seat, alone): (Arc<Seat<Shell>>, Alone),
        tell: oneshot::Sender<Result<(), Error>>,
    ) {
        // Dropped last, because the session is over for the clients then.
        let (mut host, terminal) = terminal::channel();
        let shell = Shell::new(terminal, device);
        let running = match self.start_shell(&of, dir, &mut host).await {
            Ok(running) => running,
            Err(error) => {
                let error = describe(&error);
                let error = Error::other(format!("no terminal was opened: {error}"));
                let _ = tell.send(Err(error));
                return;
            }
        };
        let Running {
            process,
            line,
            screen,
        } = running;
        shell.has_started(process.pgid, line);
        seat.set_program(Some(Arc::clone(&shell)));
        self.0.terminals_changed.send_replace(());
        drop(alone);
        let _ = tell.send(Ok(()));
        tokio::select! {
            () = self.run_shell_to_its_end(&of, &shell, process, screen) => {}
            never = self.wake_when_left(&of, &shell) => match never {},
        }
        seat.set_program(None);
        shell.set_over();
        self.0.terminals_changed.send_replace(());
        self.wake_what_waits_for(&of);
    }

    async fn wake_when_left(&self, of: &TerminalOf, shell: &Arc<Shell>) -> Infallible {
        loop {
            shell.until_left().await;
            self.wake_what_waits_for(of);
        }
    }

    fn wake_what_waits_for(&self, of: &TerminalOf) {
        if let Some(id) = of.task {
            self.close_soon(&of.project, id);
            self.0.to_start.notify_one();
            self.0.to_push.notify_one();
        }
    }

    async fn start_shell<'h>(
        &self,
        of: &TerminalOf,
        dir: PathBuf,
        host: &'h mut Host,
    ) -> Result<Running<'h>, Error> {
        let name = match of.task {
            Some(task) => format!("terminal-{task}.recording"),
            None => "terminal.recording".to_owned(),
        };
        let project = self.0.nook.project_dir(&of.project);
        let recording = project.join(name);
        let created = self.blocking(move |_| private::create_dir(&project)).await;
        created.map_err(|error| Error::failed("could not make a directory for it", error))?;
        let (pts, screen) = host.open_for_shell(&recording)?;
        let line = { screen.line() }.map_err(|error| Error::failed("could not use it", error))?;
        let command = shell::command(&self.0.environment, &dir);
        let process = self.0.supervisor.spawn(command, Some(pts))?;
        Ok(Running {
            process,
            line,
            screen,
        })
    }

    /// Nothing that the shell has started runs after this, unless it left its session.
    async fn run_shell_to_its_end(
        &self,
        of: &TerminalOf,
        shell: &Shell,
        process: Spawned,
        mut screen: Screen<'_>,
    ) {
        let supervisor = &self.0.supervisor;
        let pgid = process.pgid;
        tokio::select! {
            biased;
            _ = process.wait() => {}
            _ = screen.until_over(Duration::MAX) => {}
            // Otherwise a shell would take all of the time that the daemon has to stop.
            () = supervisor.stopping() => {}
        }
        shell.set_ending();
        let ends = async {
            hang_up(pgid, HANG_UP_TIME).await;
            let stopped = supervisor.stop(pgid).await;
            supervisor.left_to_shutdown(pgid).await;
            stopped
        };
        // No program can finish its exit while nobody reads its output.
        let stopped = tokio::select! {
            stopped = ends => stopped,
            never = screen.forever() => match never {},
        };
        if let Err(error) = stopped {
            tracing::error!(?of, %error, "something of a terminal may still run");
        }
        if let Err(error) = screen.finish() {
            tracing::error!(?of, %error, "could not record the end of a terminal");
        }
    }
}

fn no_worktree(task: &Task) -> String {
    let id = task.id;
    if task.state.is_closed() {
        return format!(
            "task {id} is closed, so it has no worktree anymore; `nook terminal` opens a terminal in \
             the clone"
        );
    }
    format!(
        "task {id} is {} and has no worktree yet; open the terminal once its agent has started, or \
         use `nook terminal` for the clone",
        task.state
    )
}

#[cfg(test)]
mod tests;
