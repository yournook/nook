//! Starting, showing, and ending the [lead](crate::run::lead) of a project.
//!
//! The process group is recorded before the program is let go. So a daemon that is killed at any point
//! leaves what the next one needs to stop it, see [`crate::run::recovery::lead`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_agent::{Arg, LeadContext, LeadStart};
use nook_protocol::event::ProcessGroupStarted;
use tokio::process::Command;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::Scheduler;
use crate::Error;
use crate::records::config::{self, PROMPT, load_project};
use crate::records::note::read_end;
use crate::records::task::conversations::Conversation;
use crate::records::task_log::{self, Trimmer};
use crate::repository::project::{ProjectName, Registry};
use crate::run::account::{InUse, Wanted};
use crate::run::lead::{ABOUT, ASKS_BEFORE, Alone, Program, Record, Seat};
use crate::run::operation;
use crate::run::recovery;
use crate::run::recovery::event::Leader;
use crate::run::step::TERM;
use crate::run::terminal::{self, Attachment, Host, Screen, Terminal, TerminalSize};
use crate::run::worktree::main_worktree;
use crate::system::boot::boot_id;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::launch::{Launched, Output, never_ran};
use crate::system::left::{Trace, group};
use crate::system::supervisor::{Role, Spawned};

/// How much of the end of what the program printed Nook reads.
const PRINTED_LIMIT: usize = 1 << 14;

/// A program that runs, and what belongs to it.
struct Running<'h> {
    program: Arc<Program>,
    process: Spawned,
    /// Only what the program has started keeps the other end.
    _trace: Option<Trace>,
    screen: Screen<'h>,
    trimmer: Trimmer,
    record: Record,
    /// The conversation in which it was to go on.
    resumed: Option<Conversation>,
    /// Nobody can remove the account until this is dropped.
    _account: Option<InUse>,
}

/// What a start has found out.
struct Plan {
    dir: PathBuf,
    agent: config::Agent,
    environment: Environment,
    /// The conversation in which the agent goes on, or `None` for a new one.
    conversation: Option<Conversation>,
}

impl Scheduler {
    /// Starts the lead of `project` unless its program runs. A client can attach then. It goes on in
    /// its last conversation if Nook knows how. Of two that come at once, the second one finds the
    /// program of the first.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if the program does not run and cannot start: the project
    /// is stopped, no agent can run interactively, what an earlier daemon has left still runs, or the
    /// daemon ends.
    pub async fn start_lead(&self, project: ProjectName) -> Result<(), Error> {
        let seat = self.seat_of(&project).await?;
        let alone = seat.alone().await;
        if let Some(program) = seat.program() {
            if !program.is_ending() {
                return Ok(());
            }
            program.until_over().await;
        }
        let (tell, told) = oneshot::channel();
        let runs = self.clone().run_lead(project, seat, alone, tell);
        self.0.leads.run(runs)?;
        // Without an answer, the daemon has ended it.
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    /// Attaches a client to the lead of `project`, as [`attach`](Self::attach) does for a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if the program of its lead does not run.
    pub async fn attach_lead(
        &self,
        project: ProjectName,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        let program = self.seat_of(&project).await?.program();
        let attached = program.and_then(|program| program.attach(size));
        attached.ok_or_else(|| {
            Error::other("the lead of this project does not run; `nook lead` starts it")
        })
    }

    /// Ends the conversation with the lead of `project` for good, so that the next talk begins a new
    /// one. Its program ends, whatever it does. Returns whether there was something to end.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if something of the program can still run.
    pub async fn clear_lead(&self, project: ProjectName) -> Result<bool, Error> {
        let seat = self.seat_of(&project).await?;
        self.lead_goes_on(async move |this| {
            let _alone = seat.alone().await;
            this.end_lead(&project, &seat).await
        })
        .await
    }

    /// Does `work` to its end, also if the client is gone.
    pub(super) async fn lead_goes_on<T: Send + 'static, F>(
        &self,
        work: impl FnOnce(Self) -> F + Send + 'static,
    ) -> Result<T, Error>
    where
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        let (tell, told) = oneshot::channel();
        let does = work(self.clone());
        self.0.leads.run(async move {
            let _ = tell.send(does.await);
        })?;
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    /// Ends the program of the lead of `project` and deletes what Nook knows of its conversation.
    /// Returns whether there was something. The caller holds the seat.
    pub(super) async fn end_lead(&self, project: &ProjectName, seat: &Seat) -> Result<bool, Error> {
        if let Some(program) = seat.program() {
            program.stop();
            program.until_over().await;
        }
        self.stop_left(project).await?;
        let dir = self.0.nook.lead(project);
        self.blocking(move |_| task_log::delete(&dir)).await
    }

    pub(super) async fn seat_of(&self, project: &ProjectName) -> Result<Arc<Seat>, Error> {
        let name = project.clone();
        self.blocking(move |this| Registry::load(&this.0.nook)?.find_by_name(&name).map(drop))
            .await?;
        Ok(self.0.leads.seat(project))
    }

    /// Runs the lead of `project` from its start until its end is recorded. `tell` hears once it runs,
    /// or why it does not.
    async fn run_lead(
        self,
        project: ProjectName,
        seat: Arc<Seat>,
        alone: Alone,
        tell: oneshot::Sender<Result<(), Error>>,
    ) {
        // Dropped last, because the session is over for the clients then.
        let (mut host, terminal) = terminal::channel();
        // The futures of a start and of a run are large.
        let started = Box::pin(self.start_program(&project, &seat, (&mut host, terminal))).await;
        let running = match started {
            Ok(running) => running,
            Err(error) => {
                let _ = tell.send(Err(Error::other(format!(
                    "the lead cannot start: {}",
                    describe(&error)
                ))));
                return;
            }
        };
        // The program goes on if the client is gone.
        let _ = tell.send(Ok(()));
        drop(alone);
        let program = Arc::clone(&running.program);
        Box::pin(self.run_to_its_end(&project, running)).await;
        seat.set_program(None);
        program.set_over();
    }

    /// Starts the program on the terminal. If this fails, none runs.
    async fn start_program<'h>(
        &self,
        project: &ProjectName,
        seat: &Seat,
        (host, terminal): (&'h mut Host, Terminal),
    ) -> Result<Running<'h>, Error> {
        self.stop_left(project).await?;
        let name = project.clone();
        let plan = self.blocking(move |this| this.plan_lead(&name)).await?;
        let Plan {
            dir,
            agent,
            environment,
            conversation,
        } = plan;
        let supervisor = &self.0.supervisor;
        let wanted = conversation.as_ref().map_or(Wanted::Chosen, Wanted::Of);
        let account = self.account_of(&agent, wanted, &environment).await?;
        let environment = match &account {
            Some(account) => environment.with_overrides(&account.variables),
            None => environment,
        };
        let logs = self.0.nook.lead(project);
        let start = lead_start(&agent, conversation.as_ref(), &dir, &logs)?;
        let mut record = Record {
            agent: agent.name.clone(),
            kind: agent.kind,
            account: account.as_ref().and_then(|account| account.used.clone()),
            session: start.session,
            process: None,
        };
        let files = start.files;
        let of_logs = logs.clone();
        let created = self.blocking(move |_| {
            task_log::write_agent_files(&of_logs, &files)?;
            task_log::create(&of_logs, "agent")
        });
        let ([log, _], trimmer) = created.await?;
        let command = command_of(&agent, start.args, &environment, project, &dir);
        let boot_id =
            boot_id().map_err(|source| Error::failed("could not read the boot ID", source))?;
        let (pts, screen) = host.open(&logs, log)?;
        let role = Role::Lead { asks: start.asks };
        let (mut process, launch) =
            supervisor.launch(&command, Output::Terminal(pts), Some(role))?;
        let (pgid, trace) = (process.pgid, process.trace.take());
        let leader = Leader {
            pgid,
            // It still waits, so it is there to be asked about.
            started: group::started(pgid).await,
            mark: trace.as_ref().and_then(Trace::mark),
        };
        record.process = Some(ProcessGroupStarted::new(leader, boot_id));
        let program = Program::new(terminal);
        let launched = match self.write_lead(project, &record).await {
            Ok(()) => {
                program.terminal.watch.begin_session(false);
                seat.set_program(Some(Arc::clone(&program)));
                launch.let_go().await
            }
            Err(error) => {
                // The process ends without having run the command.
                drop(launch);
                Err(error)
            }
        };
        let error = match launched {
            Ok(Launched::Runs) => {
                tracing::info!(%project, pgid, "started a lead");
                return Ok(Running {
                    program,
                    process,
                    _trace: trace,
                    screen,
                    trimmer,
                    record,
                    resumed: conversation,
                    _account: account,
                });
            }
            Ok(Launched::Ended { program }) => {
                // Nobody reads the output, so the process could not finish its exit.
                drop(screen);
                match process.wait().await {
                    // The shutdown signals what waits too.
                    _ if supervisor.is_stopping() => Error::daemon_stopping(),
                    Ok(status) => never_ran(&program, status),
                    Err(error) => error,
                }
            }
            Err(error) => {
                drop(screen);
                error
            }
        };
        seat.set_program(None);
        program.set_ending();
        program.set_over();
        // The next start stops it otherwise.
        if supervisor.stop(pgid).await.is_ok() {
            record.process = None;
        }
        if conversation.is_none() {
            record.session = None;
        }
        let _ = self.write_lead(project, &record).await;
        Err(error)
    }

    /// The account with which `agent` starts, if its kind has accounts.
    async fn account_of(
        &self,
        agent: &config::Agent,
        wanted: Wanted<'_>,
        environment: &Environment,
    ) -> Result<Option<InUse>, Error> {
        let Some(kind) = agent.kind else {
            return Ok(None);
        };
        tokio::select! {
            biased;
            account = self.0.accounts.begin(kind, wanted, environment) => {
                account.map(Some).map_err(|error| cannot_go_on(&error))
            }
            () = self.0.supervisor.stopping() => Err(Error::daemon_stopping()),
        }
    }

    /// Finds out where the lead of `project` runs, with which agent, and in which conversation.
    fn plan_lead(&self, name: &ProjectName) -> Result<Plan, Error> {
        let nook = &self.0.nook;
        let (project, loaded) = load_project(nook, name)?;
        if let Some(stop) = self.open_store(name)?.stop()? {
            return Err(Error::ProjectStopped { stop });
        }
        let agents = &loaded.config.agents;
        let can = |agent: &&config::Agent| agent.check_interactive(false).is_ok();
        let agent = match (agents.iter().find(can), agents.first()) {
            (Some(agent), _) => agent.clone(),
            (None, Some(first)) => {
                return Err(first.check_interactive(false).unwrap_err());
            }
            (None, None) => {
                return Err(Error::other(
                    "there is no [[agent]] in nook.toml or ~/.nook/nook.toml",
                ));
            }
        };
        let conversation = Record::read(&nook.lead_record(name))?
            .and_then(|record| record.conversation())
            .filter(|it| it.agent == agent.name && it.kind == agent.kind)
            .filter(|it| {
                let resume = agent.kind.and_then(|kind| kind.resume());
                let args = agent.interactive_args.as_deref().unwrap_or_default();
                resume.is_some_and(|resume| (resume.check)(args, None, &it.session).is_ok())
            });
        Ok(Plan {
            dir: main_worktree(&nook.project_lock(name), &project.git_dir)?,
            agent,
            environment: self.0.environment.with_overrides(&loaded.config.env),
            conversation,
        })
    }

    /// Waits until the program ends, by itself or because somebody wants that, and records it. Nothing
    /// of it runs then, unless it left its process group and its session.
    async fn run_to_its_end(&self, project: &ProjectName, running: Running<'_>) {
        let Running {
            program,
            process,
            _trace,
            mut screen,
            trimmer,
            mut record,
            resumed,
            _account,
        } = running;
        let supervisor = &self.0.supervisor;
        let pgid = process.pgid;
        let has_failed = tokio::select! {
            biased;
            exit = process.wait() => !exit.is_ok_and(|status| status.success()),
            end = screen.until_over(Duration::MAX) => {
                if let Err(error) = end {
                    tracing::error!(%project, %error, "ending a lead");
                }
                false
            }
        };
        program.set_ending();
        let was_told = program.terminal.watch.end_session();
        // The program cannot finish its exit while nobody reads its output.
        let stopped = tokio::select! {
            stopped = supervisor.stop(pgid) => stopped,
            never = screen.forever() => match never {},
        };
        let groups = [pgid];
        tokio::select! {
            () = supervisor.left_to_shutdown(&groups) => {}
            never = screen.forever() => match never {},
        }
        if let Err(error) = screen.finish() {
            tracing::error!(%project, %error, "could not record the end of a session");
        }
        trimmer.finish().await;
        match stopped {
            Ok(()) => record.process = None,
            // The next start stops it or is refused.
            Err(error) => tracing::error!(%project, %error, "the program of a lead may still run"),
        }
        let is_known = match resumed {
            Some(conversation) => {
                let logs = self.0.nook.lead(project);
                let says = self.blocking(move |_| says_it_is_lost(&conversation, &logs));
                !(has_failed && says.await)
            }
            // An agent keeps nothing of a conversation without a message.
            None => was_told,
        };
        if !is_known {
            record.session = None;
        }
        if let Err(error) = self.write_lead(project, &record).await {
            let error = describe(&error);
            tracing::error!(%project, error, "could not record the end of a lead");
        }
    }

    async fn write_lead(&self, project: &ProjectName, record: &Record) -> Result<(), Error> {
        let (file, record) = (self.0.nook.lead_record(project), record.clone());
        self.blocking(move |_| record.write(&file)).await
    }

    /// Stops what an earlier program of the lead of `project` has left as far as Nook knows. The caller
    /// holds the seat, and no program runs that this daemon has started for it.
    ///
    /// # Errors
    ///
    /// Fails if it can still run, because two would be in one conversation.
    async fn stop_left(&self, project: &ProjectName) -> Result<(), Error> {
        let project = project.clone();
        let stopping = self.blocking(move |this| {
            let nook = &this.0.nook;
            let record = Record::read(&nook.lead_record(&project))?;
            let ran = record.and_then(|record| record.process);
            Ok::<_, Error>(ran.and_then(|ran| {
                Handle::current().block_on(recovery::lead::stop_left(nook, &project, &ran))
            }))
        });
        match stopping.await? {
            None => Ok(()),
            Some(why) => Err(Error::other(format!(
                "its program of an earlier talk is not over, because {why}; nook could not prove \
                 that this is the program, or could not stop it; end it yourself and try again"
            ))),
        }
    }
}

fn cannot_go_on(error: &Error) -> Error {
    let error = describe(error);
    Error::other(format!(
        "{error}; `nook lead clear` gives up its conversation, so that a new one can begin"
    ))
}

/// Whether the agent, which was to go on in `conversation`, says in its log that it does not know it.
fn says_it_is_lost(conversation: &Conversation, logs: &Path) -> bool {
    let resume = conversation.kind.and_then(|kind| kind.resume());
    let printed = read_end(&task_log::agent_stdout(logs), PRINTED_LIMIT);
    let said = resume.zip(printed.ok());
    said.is_some_and(|(resume, (printed, _))| (resume.is_lost)(&conversation.session, &printed))
}

/// How `agent` starts as a lead in `dir`.
fn lead_start(
    agent: &config::Agent,
    conversation: Option<&Conversation>,
    dir: &Path,
    logs: &Path,
) -> Result<LeadStart, Error> {
    let args = agent.interactive_args()?;
    let Some(kind) = agent.kind else {
        return Ok(LeadStart::unchanged(args));
    };
    let new = operation::new_uuid()
        .map_err(|error| Error::failed("could not make an ID for the conversation", error))?;
    let start = kind.lead(&LeadContext {
        args,
        dir,
        files: &task_log::agent_files(logs),
        conversation: match conversation {
            Some(conversation) => nook_agent::Conversation::Resumed(&conversation.session),
            None => nook_agent::Conversation::New(&new),
        },
        about: ABOUT,
        asks_before: &ASKS_BEFORE.map(str::to_owned),
    });
    start.map_err(Error::other)
}

/// The program of `agent` with `args` in `dir`. There is no prompt, so what stands for one is left out.
fn command_of(
    agent: &config::Agent,
    args: Vec<Arg>,
    environment: &Environment,
    project: &ProjectName,
    dir: &Path,
) -> Command {
    let mut command = std::process::Command::new(&agent.command);
    let args = args.into_iter().filter_map(|arg| match arg {
        Arg::Nook(arg) => Some(arg),
        Arg::User(arg) => (!arg.contains(PROMPT)).then_some(arg),
    });
    environment.apply_outside_tasks(&mut command, project);
    command.args(args).env("TERM", TERM).current_dir(dir);
    command.into()
}

#[cfg(test)]
mod tests;
