//! The process group is recorded before the program is let go. So a daemon that is killed at any
//! point leaves what the next one needs to stop it, see [`crate::run::recovery::lead`].

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use nook_agent::Arg;
use nook_protocol::event::ProcessGroupStarted;
use nook_protocol::lead::LeadOf;
use tokio::process::Command;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::Scheduler;
use crate::Error;
use crate::records::config::{self, PROMPT};
use crate::records::note::read_end;
use crate::records::task::conversations::Conversation;
use crate::records::task_log::{self, Trimmer};
use crate::repository::project::group::GroupKey;
use crate::repository::project::{ProjectName, Registry};
use crate::run::account::{InUse, Wanted};
use crate::run::lead::{self, Program, Record, Seat};
use crate::run::recovery;
use crate::run::recovery::event::Leader;
use crate::run::seats::Alone;
use crate::run::step::TERM;
use crate::run::terminal::{self, Attachment, Host, Screen, Terminal, TerminalSize};
use crate::system::boot::boot_id;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::launch::{Launched, Output};
use crate::system::left::{Trace, group};
use crate::system::supervisor::{Role, Spawned};
use plan::Plan;

const PRINTED_LIMIT: usize = 1 << 14;

struct Running<'h> {
    program: Arc<Program>,
    process: Spawned,
    /// Only what the program has started keeps the other end.
    _trace: Option<Trace>,
    screen: Screen<'h>,
    trimmer: Trimmer,
    record: Record,
    resumed: Option<Conversation>,
    /// Nobody can remove the account until this is dropped.
    _account: Option<InUse>,
}

impl Scheduler {
    /// Of two that come at once, the second one finds the program of the first.
    ///
    /// Returns what [`Program::projects`] has.
    pub async fn start_lead(&self, of: LeadOf) -> Result<Vec<ProjectName>, Error> {
        let seat = self.seat_of(&of).await?;
        let alone = seat.alone().await;
        if let Some(program) = seat.program() {
            if !program.is_ending() {
                return Ok(program.projects.clone());
            }
            program.until_over().await;
        }
        let (tell, told) = oneshot::channel();
        let runs = self.clone().run_lead(of, seat, alone, tell);
        self.0.leads.run(runs)?;
        // Without an answer, the daemon has ended it.
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    pub async fn attach_lead(&self, of: LeadOf, size: TerminalSize) -> Result<Attachment, Error> {
        let program = self.seat_of(&of).await?.program();
        let attached = program.and_then(|program| program.attach(size));
        attached.ok_or_else(|| Error::other("this lead does not run; `nook lead` starts it"))
    }

    /// Ends the conversation for good, and its program, whatever it does. Returns whether there was
    /// something to end.
    pub async fn clear_lead(&self, of: LeadOf) -> Result<bool, Error> {
        let seat = self.seat_of(&of).await?;
        self.lead_goes_on(async move |this| {
            let _alone = seat.alone().await;
            this.end_lead(&of, &seat).await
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

    pub(super) async fn end_lead(&self, of: &LeadOf, seat: &Seat) -> Result<bool, Error> {
        if let Some(program) = seat.program() {
            program.stop();
            program.until_over().await;
        }
        self.stop_left(of).await?;
        let of = of.clone();
        self.blocking(move |this| lead::forget(&this.0.nook, &of))
            .await
    }

    pub(super) async fn seat_of(&self, of: &LeadOf) -> Result<Arc<Seat>, Error> {
        let wanted = of.clone();
        let is_there = self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            match wanted {
                LeadOf::Project(name) => registry.find_by_name(&name).map(drop),
                LeadOf::Group(id) => registry.find_group(&GroupKey::Id(id)).map(drop),
            }
        });
        is_there.await?;
        Ok(self.0.leads.seat(of))
    }

    async fn run_lead(
        self,
        of: LeadOf,
        seat: Arc<Seat>,
        alone: Alone,
        tell: oneshot::Sender<Result<Vec<ProjectName>, Error>>,
    ) {
        // Dropped last, because the session is over for the clients then.
        let (mut host, terminal) = terminal::channel();
        // The futures of a start and of a run are large.
        let started = Box::pin(self.start_program(&of, &seat, (&mut host, terminal))).await;
        let running = match started {
            Ok(running) => running,
            Err(error) => {
                let _ = tell.send(Err(Error::other(format!(
                    "the lead cannot start: {}",
                    describe(&error)
                ))));
                self.look_at_gates_of(seat.take_works_in()).await;
                return;
            }
        };
        let _ = tell.send(Ok(running.program.projects.clone()));
        drop(alone);
        let program = Arc::clone(&running.program);
        Box::pin(self.run_to_its_end(&of, running)).await;
        // The next lead can have the seat from here on, with projects of its own.
        let projects = seat.take_works_in();
        seat.set_program(None);
        self.look_at_gates_of(projects).await;
        program.set_over();
    }

    /// What the lead finds in the `nook.toml` of its projects is what counts.
    async fn plan_and_watch(&self, of: &LeadOf, seat: &Seat) -> Result<Plan, Error> {
        let wanted = of.clone();
        let plan = self.blocking(move |this| this.plan_lead(&wanted));
        let plan = plan.await?;
        let projects = works_in(of, &plan.projects);
        // First, so that a task that ends just now leaves the projects watched.
        seat.set_works_in(projects.clone());
        self.watch_gates(projects).await;
        Ok(plan)
    }

    async fn look_at_gates_of(&self, projects: Vec<ProjectName>) {
        for project in projects {
            self.look_at_gates_after(&project).await;
        }
    }

    async fn start_program<'h>(
        &self,
        of: &LeadOf,
        seat: &Seat,
        (host, terminal): (&'h mut Host, Terminal),
    ) -> Result<Running<'h>, Error> {
        self.stop_left(of).await?;
        let plan = self.plan_and_watch(of, seat).await?;
        let account = self.account_of(&plan).await?;
        let logs = self.0.nook.lead(of);
        let start = plan.start(&logs)?;
        let Plan {
            dir,
            file,
            projects,
            agent,
            environment,
            conversation,
            ..
        } = plan;
        let environment = match &account {
            Some(account) => environment.with_overrides(&account.variables),
            None => environment,
        };
        let mut record = Record {
            agent: agent.name.clone(),
            kind: agent.kind,
            account: account.as_ref().and_then(|account| account.used.clone()),
            session: start.session,
            process: None,
        };
        let files = start.files;
        let (of_logs, of_group) = (logs.clone(), dir.clone());
        let created = self.blocking(move |_| {
            if let Some(text) = file {
                lead::group::tell(&of_group, &text)?;
            }
            task_log::write_agent_files(&of_logs, &files)?;
            task_log::create(&of_logs, "agent")
        });
        let ([log, _], trimmer) = created.await?;
        let supervisor = &self.0.supervisor;
        let command = command_of(&agent, start.args, &environment, of, &dir);
        let boot_id =
            boot_id().map_err(|source| Error::failed("could not read the boot ID", source))?;
        let (pts, screen) = host.open(&logs, Some(log))?;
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
        let program = Program::new(terminal, projects);
        let launched = match self.write_lead(of, &record).await {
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
                tracing::info!(%of, pgid, "started a lead");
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
                supervisor.never_ran(process, &program).await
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
        let _ = self.write_lead(of, &record).await;
        Err(error)
    }

    async fn account_of(&self, plan: &Plan) -> Result<Option<InUse>, Error> {
        let Some(kind) = plan.agent.kind else {
            return Ok(None);
        };
        let wanted = plan.conversation.as_ref();
        let wanted = wanted.map_or(Wanted::Chosen, Wanted::Of);
        tokio::select! {
            biased;
            account = self.0.accounts.begin(kind, wanted, &plan.environment) => {
                account.map(Some).map_err(|error| {
                    let error = describe(&error);
                    Error::other(format!(
                        "{error}; `nook {}` gives up its conversation, so that a new one can begin",
                        plan.clears
                    ))
                })
            }
            () = self.0.supervisor.stopping() => Err(Error::daemon_stopping()),
        }
    }

    /// Nothing of the program runs after this, unless it left its process group and its session.
    async fn run_to_its_end(&self, of: &LeadOf, running: Running<'_>) {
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
                    tracing::error!(%of, %error, "ending a lead");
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
        tokio::select! {
            () = supervisor.left_to_shutdown(pgid) => {}
            never = screen.forever() => match never {},
        }
        if let Err(error) = screen.finish() {
            tracing::error!(%of, %error, "could not record the end of a session");
        }
        trimmer.finish().await;
        match stopped {
            Ok(()) => record.process = None,
            // The next start stops it or is refused.
            Err(error) => tracing::error!(%of, %error, "the program of a lead may still run"),
        }
        let is_known = match resumed {
            Some(conversation) => {
                let logs = self.0.nook.lead(of);
                let says = self.blocking(move |_| says_it_is_lost(&conversation, &logs));
                !(has_failed && says.await)
            }
            // An agent keeps nothing of a conversation without a message.
            None => was_told,
        };
        if !is_known {
            record.session = None;
        }
        if let Err(error) = self.write_lead(of, &record).await {
            let error = describe(&error);
            tracing::error!(%of, error, "could not record the end of a lead");
        }
    }

    async fn write_lead(&self, of: &LeadOf, record: &Record) -> Result<(), Error> {
        let (file, record) = (self.0.nook.lead_record(of), record.clone());
        self.blocking(move |_| record.write(&file)).await
    }

    /// The caller holds the seat, and no program runs that this daemon has started for it.
    ///
    /// Fails if an earlier one can still run, because two would be in one conversation.
    async fn stop_left(&self, of: &LeadOf) -> Result<(), Error> {
        let of = of.clone();
        let stopping = self.blocking(move |this| {
            let nook = &this.0.nook;
            let record = Record::read(&nook.lead_record(&of))?;
            let ran = record.and_then(|record| record.process);
            Ok::<_, Error>(ran.and_then(|ran| {
                Handle::current().block_on(recovery::lead::stop_left(nook, &of, &ran))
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

/// The projects whose clones it has.
fn works_in(of: &LeadOf, of_group: &[ProjectName]) -> Vec<ProjectName> {
    match of {
        LeadOf::Project(name) => vec![name.clone()],
        LeadOf::Group(_) => of_group.to_vec(),
    }
}

fn says_it_is_lost(conversation: &Conversation, logs: &Path) -> bool {
    let resume = conversation.kind.and_then(|kind| kind.resume());
    let printed = read_end(&task_log::agent_stdout(logs), PRINTED_LIMIT);
    let said = resume.zip(printed.ok());
    said.is_some_and(|(resume, (printed, _))| (resume.is_lost)(&conversation.session, &printed))
}

fn command_of(
    agent: &config::Agent,
    args: Vec<Arg>,
    environment: &Environment,
    of: &LeadOf,
    dir: &Path,
) -> Command {
    let mut command = std::process::Command::new(&agent.command);
    let args = args.into_iter().filter_map(|arg| match arg {
        Arg::Nook(arg) => Some(arg),
        Arg::User(arg) => (!arg.contains(PROMPT)).then_some(arg),
    });
    environment.apply_outside_tasks(&mut command, of.as_str());
    command.args(args).env("TERM", TERM).current_dir(dir);
    command.into()
}

mod plan;
#[cfg(test)]
mod tests;
