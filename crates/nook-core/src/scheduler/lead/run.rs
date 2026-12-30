//! The program of a lead, from its start to its end.
//!
//! The conversation is recorded before the program starts, and its process group before it is let
//! go. So a daemon that is killed at any point leaves what the next one needs, see `left.rs`.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_agent::{Arg, Kind, Reader, StartContext};
use nook_shell::Rules;
use tokio::process::Command;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use super::Scheduler;
use super::copies::{LatestOf, kept_in};
use super::hear::ended_because;
use crate::Error;
use crate::account::{InUse, Wanted, check_lead};
use crate::config::{self, Config, PROMPT, load_home};
use crate::environment::{Environment, TaskVariables};
use crate::error::{describe, describe_exit};
use crate::launch::{Launched, Output, never_ran};
use crate::lead::copy::{LOOK_LIMIT, changes, next_conversation};
use crate::lead::decide::{
    Begin, Ending, GoesOn, InTurn, begin, choose, choose_for_group, knows, next_number,
};
use crate::lead::key::{LeadKey, Owner};
use crate::lead::program::Program;
use crate::lead::protocol::Lead;
use crate::lead::record::{Known, Record, Talk};
use crate::lead::seat::{Alone, Seat};
use crate::lead::wake::Wake;
use crate::left::{Trace, group};
use crate::no_push::without_push;
use crate::operation::{self, Guard, add_rules};
use crate::project::{Project, ProjectName, Registry};
use crate::recovery::boot_id;
use crate::recovery::event::Leader;
use crate::resume::lead::goes_on;
use crate::resume::{self, Conversation};
use crate::step::TERM;
use crate::supervisor::Spawned;
use crate::task_git::file_error;
use crate::task_log::{self, Trimmer};
use crate::terminal::{self, Host, Screen, Terminal};

/// How long Nook takes at most to answer the program at the end of each turn, after it has looked at
/// the copy.
const BEFORE_END: Duration = Duration::from_mins(1);

/// How often Nook looks whether a program has been alone for long enough, if that is not less.
const IDLE_POLL: Duration = Duration::from_secs(30);

/// The variable with the directories above which Git looks for no repository.
const CEILING: &str = "GIT_CEILING_DIRECTORIES";

/// What a start has found out, with the copies up to date.
struct Plan {
    /// What people call the project or the group.
    name: String,
    projects: Vec<Project>,
    settings: SettingsOfLead,
    kind: Kind,
    begin: Begin,
    record: Record,
}

/// The settings that a lead runs with. Those of one project do not count for a lead that reads others
/// too, apart from what it forbids.
struct SettingsOfLead {
    agent: config::Agent,
    /// See [`Talk::agent_of`].
    agent_of: Option<ProjectName>,
    env: BTreeMap<String, String>,
    forbid: Rules,
}

impl SettingsOfLead {
    /// Those of a group. What its projects forbid comes with the copies.
    fn of_group(home: Config, owner: &Owner, latest: &LatestOf) -> Result<Self, Error> {
        let agents = owner.projects.iter().filter_map(|it| {
            let found = latest[&it.name].as_ref().ok()?;
            Some((&it.name, &*found.loaded.config.agents))
        });
        let (agent, agent_of) = choose_for_group(&home.agents, agents)?;
        Ok(Self {
            agent: agent.clone(),
            agent_of: agent_of.cloned(),
            env: home.env,
            forbid: home.forbid,
        })
    }
}

/// What is ready to run.
struct Prepared {
    command: Command,
    log: File,
    trimmer: Trimmer,
    program: Arc<Program>,
    record: Record,
    /// What the client gets once it runs.
    lead: Lead,
    boot_id: String,
    resumed: Option<Resumed>,
}

/// What the program goes on with, to find out why if it cannot.
struct Resumed {
    conversation: Conversation,
    agent: config::Agent,
    environment: Environment,
    logs: PathBuf,
    /// How long the log was before the program started. The earlier ones of the conversation are in
    /// it too, and one of them can have failed in another way.
    earlier: u64,
}

/// A program that runs, and what belongs to it.
struct Running<'h> {
    program: Arc<Program>,
    process: Spawned,
    trace: Option<Trace>,
    screen: Screen<'h>,
    trimmer: Trimmer,
    resumed: Option<Resumed>,
    /// Nobody can remove the account until this is dropped.
    _account: InUse,
}

/// How a program ended, for the record.
struct Ended {
    ending: Ending,
    /// Whether the person sent it a message, as the terminal saw it or as its hook has shown.
    was_told: bool,
    /// See [`Talk::lost`].
    lost: Option<String>,
    stopped: Result<(), Error>,
    /// What it started and what still runs, if there is something.
    left: Option<String>,
}

/// What the environment of a lead is made of.
struct Variables {
    project: Environment,
    account: BTreeMap<String, String>,
    /// See [`StartContext::of_user`].
    of_user: Option<BTreeMap<OsString, OsString>>,
}

impl Variables {
    fn new(project: Environment, account: &InUse) -> Self {
        Self {
            project,
            account: account.variables.clone(),
            of_user: account.of_user().cloned(),
        }
    }
}

impl Scheduler {
    /// Runs the program of `lead` from its start until everything about its end is recorded. `tell`
    /// gets the lead once it runs, or why it does not. If it is to `wake` it, it starts with that message.
    pub(super) async fn run_lead(
        self,
        lead: LeadKey,
        seat: Arc<Seat>,
        alone: Alone,
        tell: oneshot::Sender<Result<Lead, Error>>,
        wake: Option<Arc<Wake>>,
    ) {
        // Dropped last, because the session is over for the clients then.
        let (mut host, terminal) = terminal::channel();
        let started = self.start_program(&lead, &seat, (&mut host, &terminal), wake);
        // The futures of a start and of a run are large.
        let running = match Box::pin(started).await {
            Ok((shown, running)) => {
                // The program goes on if the client is gone.
                let _ = tell.send(Ok(shown));
                running
            }
            Err(error) => {
                let of = lead.clone();
                self.blocking(move |this| this.take_back_start(&of)).await;
                self.0.leads.tell();
                let _ = tell.send(Err(error));
                return;
            }
        };
        drop(alone);
        let program = Arc::clone(&running.program);
        let ended = Box::pin(self.run_to_its_end(running, &terminal)).await;
        let _alone = seat.alone().await;
        let of = Arc::clone(&program);
        self.blocking(move |this| {
            this.record_end(&lead, &of, ended);
        })
        .await;
        seat.set_program(None);
        self.0.leads.tell();
        program.set_over();
    }

    /// Starts the program of `key` on the terminal. The caller holds the [`Seat::alone`]. If this
    /// fails, no program runs.
    async fn start_program<'h>(
        &self,
        key: &LeadKey,
        seat: &Seat,
        (host, terminal): (&'h mut Host, &Terminal),
        wake: Option<Arc<Wake>>,
    ) -> Result<(Lead, Running<'h>), Error> {
        { self.stop_left(key).await }.map_err(|error| not_started(&describe(&error)))?;
        let of = key.clone();
        let gets_message = wake.is_some();
        let plan = self.blocking(move |this| this.plan_lead(&of, gets_message));
        let plan = plan.await?;
        let environment = self.0.environment.with_overrides(&plan.settings.env);
        let conversation = match plan.begin {
            Begin::Resumed => plan.record.talk.as_ref().and_then(Talk::conversation),
            _ => None,
        };
        let wanted = conversation.as_ref().map_or(Wanted::Chosen, Wanted::Of);
        let supervisor = &self.0.supervisor;
        let account = tokio::select! {
            biased;
            account = self.0.accounts.begin(plan.kind, wanted, &environment) => account?,
            () = supervisor.stopping() => return Err(Error::daemon_stopping()),
        };
        let logs = self.logs_of(key, &plan.record);
        let (of, shown) = (key.clone(), terminal.clone());
        let (used, variables) = (account.used.clone(), Variables::new(environment, &account));
        let prepared = self.blocking(move |this| {
            let mut plan = plan;
            talk_of(&mut plan.record).account = used;
            this.prepare_lead(&of, plan, variables, shown, wake)
        });
        let Prepared {
            command,
            log,
            trimmer,
            program,
            mut record,
            lead,
            boot_id,
            resumed,
        } = prepared.await?;
        let (pts, screen) = host.open(&logs, log)?;
        let (mut process, launch) = supervisor.launch(&command, Output::Terminal(pts), true)?;
        let (pgid, trace) = (process.pgid, process.trace.take());
        let leader = Leader {
            pgid,
            // It still waits, so it is there to be asked about.
            started: group::started(pgid).await,
            mark: trace.as_ref().and_then(Trace::mark),
        };
        talk_of(&mut record).begin(leader, boot_id);
        let (mut record, written) = self.write_lead(key, record).await;
        let launched = match written {
            Ok(()) => {
                // Its hook can talk as soon as it runs.
                terminal.watch.begin_session(false);
                seat.set_program(Some(Arc::clone(&program)));
                self.0.leads.tell();
                launch.let_go().await
            }
            Err(error) => {
                // The process ends without having run the command.
                drop(launch);
                Err(error)
            }
        };
        let runs = match launched {
            Ok(Launched::Runs) => {
                let given_up = self.give_up_earlier(key, &mut record).await;
                given_up.map(|()| (process, screen))
            }
            Ok(Launched::Ended { program }) => {
                // Nobody reads the output, so the process could not finish its exit.
                drop(screen);
                Err(match process.wait().await {
                    // The shutdown signals what waits too.
                    _ if supervisor.is_stopping() => Error::daemon_stopping(),
                    Ok(status) => never_ran(&program, status),
                    Err(error) => error,
                })
            }
            Err(error) => {
                drop(screen);
                Err(error)
            }
        };
        let (process, screen) = match runs {
            Ok(runs) => runs,
            Err(error) => {
                seat.set_program(None);
                program.close();
                program.set_over();
                self.end_failed_start(key, record, pgid).await;
                return Err(error);
            }
        };
        tracing::info!(lead = %key, pgid, "started a lead");
        // What there is to say stays in the record until a client is attached, because this one can be
        // gone by now.
        let running = Running {
            program,
            process,
            trace,
            screen,
            trimmer,
            resumed,
            _account: account,
        };
        Ok((lead, running))
    }

    /// Finds out what the next program of `lead` starts with, and brings each copy to the commit that
    /// a new task would start with. Records the conversation. Fails if it is to get a message and its agent
    /// has no place for one.
    fn plan_lead(&self, lead: &LeadKey, gets_message: bool) -> Result<Plan, Error> {
        let nook = &self.0.nook;
        let registry = Registry::load(nook)?;
        let owner = lead.owner(&registry)?;
        let names = owner.projects.iter().map(|it| &it.name);
        let mut latest = self.look_up(names, Instant::now() + LOOK_LIMIT);
        let mut settings = self.settings_of_lead(lead, &owner, &mut latest)?;
        let kind = { settings.agent.kind }.expect("only an agent with a kind can be the lead");
        if gets_message {
            // As the person wrote the arguments. Of those of Codex, a lead keeps none with a message in it.
            settings.agent.check_interactive(true)?;
        }
        settings.agent = as_lead(settings.agent)?;
        let agent = &settings.agent;
        let file = nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        if record.is_removed {
            // Of the project that had this name before. The earlier daemon was ended meanwhile.
            self.finish_removal(lead)?;
            record = Record::read(&file)?;
        }
        self.let_go(lead, &mut record, &owner)?;
        let begin = begin(record.talk.as_ref(), |talk| {
            let of = { talk.agent_of.as_ref() }.and_then(|of| latest.get(of));
            // Another project can have an agent of the same name, and the one of this project is there
            // again later. An agent for all projects comes first in any case.
            if settings.agent_of.is_some() && of.is_some_and(Result::is_err) {
                let unread = unread(&owner, &latest);
                return GoesOn::NotNow(format!(
                    "its agent {:?} is not there, and Nook cannot read all projects: {}; clear the \
                     conversation to begin a new one without them",
                    talk.agent,
                    unread.join("; ")
                ));
            }
            goes_on(talk, agent, &self.0.accounts, &settings.env)
        });
        let begin = begin.map_err(|why| {
            Error::other(format!(
                "the lead cannot go on in its conversation now: {why}"
            ))
        })?;
        if let Begin::Anew(why) = &begin {
            let number = next_number(record.last, next_conversation(nook, lead)?);
            // The numbers can have gaps, but without the record, nobody knows of a better one.
            let earlier = if record.last == 0 {
                number - 1
            } else {
                record.last
            };
            let mut has_changes = false;
            if earlier > 0 {
                // Its program can have been stopped just now, and nobody has looked since.
                let caught = self.take_out_all(lead, &mut record, earlier)?;
                // Whoever cleared a conversation knows of the changes in it.
                let is_cleared = record.talk.is_none() && earlier == record.last;
                let has_some = || !changes(nook, lead, earlier).is_ok_and(|it| it.is_empty());
                has_changes = !caught.is_empty() || (!is_cleared && has_some());
            }
            let gone = || format!("{} was gone", file.display());
            let why = { why.clone() }.or_else(|| (record.last == 0 && number > 1).then(gone));
            let says = why.map(|why| format!("The lead begins a new conversation, because {why}."));
            let kept = has_changes.then(|| kept_in(nook, lead, earlier));
            record.begin_anew(number, says.into_iter().chain(kept).collect());
        }
        let talk = talk_of(&mut record);
        (talk.agent, talk.kind) = (agent.name.clone(), agent.kind);
        talk.agent_of.clone_from(&settings.agent_of);
        let number = talk.number;
        let known = knows(&talk.projects, &owner.projects);
        let knew = std::mem::replace(&mut talk.projects, known.clone());
        say_who_joined(&mut record, &knew, &known);
        record.write(&file)?;
        // The start can still fail, and the next one does not find out again what this keeps.
        self.settle_each(lead, &mut record, number, &known, |record, name| {
            self.update_copy(lead, record, number, name, &latest[name], &[])
        })?;
        reads_something(&record, &known)?;
        // Those of a project that cannot be read now too, as far as Nook has ever read them.
        for copied in record.copies.values() {
            add_rules(&mut settings.forbid.own, &copied.forbid);
        }
        let projects = { known.iter() }.map(|it| registry.find_by_name(&it.name));
        let projects = projects.collect::<Result<Vec<_>, _>>()?;
        let name = match lead {
            LeadKey::Project(_) => projects[0].display_name.to_string(),
            LeadKey::Group(_) => owner.label,
        };
        Ok(Plan {
            name,
            projects,
            settings,
            kind,
            begin,
            record,
        })
    }

    /// Fails if the program of the agent `name`, which `command` starts, says that it cannot be a lead.
    /// It is asked each time, because a person can install another one at any time.
    fn check_version(&self, kind: Kind, name: &str, command: Command) -> Result<(), Error> {
        let Some(check) = kind.lead().and_then(|lead| lead.check_version) else {
            return Ok(());
        };
        let checks = check_lead(name, command, check);
        let checked = Handle::current().block_on(async {
            tokio::select! {
                biased;
                checked = checks => checked,
                () = self.0.supervisor.stopping() => Err(Error::daemon_stopping()),
            }
        });
        checked.map_err(|error| not_started(&describe(&error)))
    }

    /// What `lead`, that of `owner`, runs with. That of a project needs its project for that, which must
    /// not be stopped.
    fn settings_of_lead(
        &self,
        lead: &LeadKey,
        owner: &Owner,
        latest: &mut LatestOf,
    ) -> Result<SettingsOfLead, Error> {
        let LeadKey::Project(name) = lead else {
            return SettingsOfLead::of_group(load_home(&self.0.nook)?, owner, latest)
                .map_err(|error| with_unread(&error, owner, latest));
        };
        let found = latest.remove(name).expect("it was asked for its commit");
        let found = found.map_err(|it| it.error)?;
        if let Some(stop) = self.open_store(name)?.stop()? {
            return Err(Error::ProjectStopped { stop });
        }
        let config = &found.loaded.config;
        let settings = SettingsOfLead {
            agent: choose(&config.agents)?.clone(),
            agent_of: None,
            env: config.env.clone(),
            forbid: config.forbid.clone(),
        };
        latest.insert(name.clone(), Ok(found));
        Ok(settings)
    }

    /// Makes everything ready that the program needs. It gets the environment of its settings with
    /// that of its account.
    fn prepare_lead(
        &self,
        lead: &LeadKey,
        plan: Plan,
        variables: Variables,
        terminal: Terminal,
        wake: Option<Arc<Wake>>,
    ) -> Result<Prepared, Error> {
        let Plan {
            name,
            projects,
            settings: SettingsOfLead { agent, forbid, .. },
            kind,
            begin,
            mut record,
        } = plan;
        // Before the program starts, so that a failure leaves none.
        let boot_id =
            boot_id().map_err(|source| Error::failed("could not read the boot ID", source))?;
        let (logs, hooks) = (self.logs_of(lead, &record), self.hooks());
        // The rules of the agent need its path without links.
        let runs_in = self.0.nook.lead_runs_in(lead);
        let runs_in = fs::canonicalize(&runs_in).map_err(|error| file_error(&runs_in, &error))?;
        let path = runs_in
            .to_str()
            .ok_or_else(|| Error::non_utf8_path(&runs_in))?;
        let (copy, branch) = one_copy(lead, &runs_in, &record)?;
        let environment = variables.project.with_overrides(&variables.account);
        let environment = environment.with_overrides(&ceiling(&environment, &copy)?);
        let talk = talk_of(&mut record);
        let config_of_git = self.0.nook.lead_git_config(lead, talk.number);
        // Both run Git in the copy, whose Git directory is still the one that Nook has just made.
        let environment = without_push(&environment, &copy, &config_of_git)?;
        let guard = Guard::new(forbid, hooks.dir(), &copy, &environment, true)?;

        if let Some(check) = kind.reads_others() {
            let reader = Reader {
                args: agent.interactive_args()?,
                sandbox: agent.sandbox.as_ref(),
                environment: environment.variables(),
                temporary: None,
            };
            check(path, &reader).map_err(|why| not_started(&why))?;
        }
        let conversation = match begin {
            Begin::Resumed => talk.conversation(),
            Begin::Anew(_) | Begin::Again => None,
        };
        let new = operation::new_uuid()
            .map_err(|error| Error::failed("could not make an ID for the conversation", error))?;
        let start = kind.start(&StartContext {
            args: agent.interactive_args()?,
            sandbox: agent.sandbox.as_ref(),
            environment: environment.variables(),
            of_user: variables.of_user.as_ref(),
            temporary: None,
            worktree: &runs_in,
            reads: &[path],
            files: &task_log::agent_files(&logs),
            nook: hooks.program()?,
            conversation: match &conversation {
                Some(conversation) => nook_agent::Conversation::Resumed(&conversation.session),
                None => nook_agent::Conversation::New(&new),
            },
            before_end: Some(BEFORE_END),
            is_lead: true,
        });
        let start = start.map_err(|why| not_started(&why))?;
        // The copy is up to date by now, because the program can be a script in it.
        let none = (vec![], None);
        let asks = command_of(lead, &agent, none, &environment, &runs_in, &branch);
        self.check_version(kind, &agent.command, asks)?;
        if conversation.is_none() {
            (talk.session, talk.transcript) = (start.session, None);
        }
        // Each kind that can be a lead gets one.
        task_log::write_agent_files(&logs, &start.files)?;
        let ([log, _], trimmer) = if let Begin::Anew(_) = begin {
            task_log::create(&logs, "agent")?
        } else {
            task_log::go_on(&logs, "agent", "the lead starts again")?
        };

        let secret = operation::new_secret()
            .map_err(|error| Error::failed("could not make a secret for the agent", error))?;
        let environment = environment.with_overrides(&start.env);
        let environment = environment.with_overrides(&for_hooks(&secret, hooks.dir()));
        let args = (start.args, wake.as_ref().map(|wake| wake.text.as_str()));
        let command = command_of(lead, &agent, args, &environment, &runs_in, &branch);
        let said = (record.said.clone(), start.doubt);
        let talk = talk_of(&mut record);
        let program = Program::new(secret, terminal, guard, (name, projects), talk, said);
        if let Some(wake) = wake {
            let mut args = command.as_std().get_args().filter_map(OsStr::to_str);
            let sent = args.find(|arg| arg.contains(&wake.text));
            let sent = sent.unwrap_or(&wake.text).to_owned();
            program.wake(wake, sent);
        }
        Ok(Prepared {
            command,
            resumed: conversation.map(|conversation| Resumed {
                conversation,
                agent,
                environment: variables.project,
                logs,
                earlier: length_of(&log),
            }),
            log,
            trimmer,
            lead: self.lead_of(lead, &record, Some(&program))?,
            program,
            record,
            boot_id,
        })
    }

    /// The directory of the conversation in `record`.
    fn logs_of(&self, lead: &LeadKey, record: &Record) -> PathBuf {
        let number = record.conversation();
        self.0.nook.lead_conversation(lead, number)
    }

    /// Stops the group `pgid` of a start of `lead` that failed, and notes in `record` that it is over.
    async fn end_failed_start(&self, lead: &LeadKey, mut record: Record, pgid: u32) {
        let talk = talk_of(&mut record);
        // Whoever wanted to talk gets the error.
        talk.is_over = true;
        match self.0.supervisor.stop(pgid).await {
            Ok(()) => talk.process = None,
            Err(error) => {
                tracing::error!(%error, "could not stop a process of a failed start");
            }
        }
        // If it cannot be written, the next step or the next daemon finds that nothing runs.
        let _ = self.write_lead(lead, record).await;
    }

    /// Records that the conversation before that in `record` is over, because the program of the new one
    /// runs. If this fails, `record` is as before, and the program must not go on: a later daemon would
    /// go back to the old conversation.
    async fn give_up_earlier(&self, lead: &LeadKey, record: &mut Record) -> Result<(), Error> {
        let mut without = record.clone();
        if !without.end_earlier(SystemTime::now()) {
            return Ok(());
        }
        let (without, written) = self.write_lead(lead, without).await;
        written?;
        *record = without;
        Ok(())
    }

    /// Writes `record`, and returns it with whether that worked. A failure is in the log.
    async fn write_lead(&self, lead: &LeadKey, record: Record) -> (Record, Result<(), Error>) {
        let lead = lead.clone();
        self.blocking(move |this| {
            let written = record.write(&this.0.nook.lead_record(&lead));
            if let Err(error) = &written {
                let error = describe(error);
                tracing::error!(%lead, error, "could not record a lead");
            }
            (record, written)
        })
        .await
    }

    /// Waits until the program ends, or ends it if nobody is there or somebody wants that. Nothing of
    /// it runs then, unless it left its process groups.
    async fn run_to_its_end(&self, running: Running<'_>, terminal: &Terminal) -> Ended {
        let Running {
            program,
            process,
            trace,
            mut screen,
            trimmer,
            resumed,
            _account,
        } = running;
        let supervisor = &self.0.supervisor;
        let pgid = process.pgid;
        let limit = self.0.leads.idle_limit();
        let exit = tokio::select! {
            // One that has exited did so by itself, even if Nook wants to end it at the same moment.
            biased;
            exit = process.wait() => Exit::Itself(exit),
            end = screen.until_over(Duration::MAX) => Exit::Nook(end.err()),
            never = end_once_idle(&program, limit) => match never {},
        };
        let mut in_turn = program.in_turn();
        let ends = program.close();
        // The terminal does not know every way to send one. A turn that its hook tells of shows it too.
        let was_told = terminal.watch.end_session() || program.has_begun();
        if !was_told {
            // It counts as working then, but without a message there is no answer.
            in_turn = InTurn::No;
        }
        let ending = exit.ending(ends, supervisor.is_stopping(), in_turn);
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
            tracing::error!(%error, "could not record the end of a session");
        }
        trimmer.finish().await;
        let left = match trace {
            Some(trace) if stopped.is_ok() && !supervisor.is_stopping() => trace.left().await,
            _ => None,
        };
        let left = left.map(|left| {
            let left = left
                .iter()
                .map(|it| format!("process {} ({})", it.pid, it.command));
            left.collect::<Vec<_>>().join(", ")
        });
        let lost = match resumed {
            Some(it) if !program.is_heard() && ending.has_failed() => self.why_lost(&it).await,
            _ => None,
        };
        Ended {
            ending,
            was_told,
            lost,
            stopped,
            left,
        }
    }

    /// Why the agent could not go on, which has failed without a word to Nook, if it says so.
    async fn why_lost(&self, resumed: &Resumed) -> Option<String> {
        let Resumed {
            conversation,
            agent,
            environment,
            logs,
            earlier,
        } = resumed;
        let accounts = &self.0.accounts;
        let lost = resume::was_lost(
            conversation,
            agent,
            accounts,
            environment,
            true,
            logs,
            *earlier,
        );
        let asks = lost.await?;
        Some(resume::without_question(&asks).to_owned())
    }

    /// Records how `program` ended, after a last look at the copies. The caller holds the
    /// [`Seat::alone`].
    fn record_end(&self, lead: &LeadKey, program: &Program, ended: Ended) {
        if let Err(error) = self.try_record_end(lead, program, ended) {
            // The next talk finds the same, or the next daemon goes on with it.
            let error = describe(&error);
            tracing::error!(%lead, error, "could not record the end of a lead");
        }
    }

    fn try_record_end(&self, lead: &LeadKey, program: &Program, ended: Ended) -> Result<(), Error> {
        let Ended {
            ending,
            was_told,
            lost,
            stopped,
            left,
        } = ended;
        tracing::info!(%lead, ?ending, "a lead has ended");
        let file = self.0.nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        program.take_told(&mut record);
        if let Some(sentence) = ending.sentence() {
            record.say(sentence);
        }
        if let Some(left) = left {
            record.say(format!(
                "What the lead started still runs, and Nook does not stop it: {left}."
            ));
        }
        if program.hears_messages() {
            record.is_silent = false;
        } else if was_told {
            record.is_silent = true;
        }
        if let Err(error) = &stopped {
            // The next step stops it or is refused, and only that knows whether it is over by then.
            let error = describe(error);
            tracing::error!(%lead, error, "the program of a lead may still run");
        }
        let Some(talk) = &mut record.talk else {
            // Somebody has moved the record away. What is in the copy is kept with the next talk.
            return record.write(&file);
        };
        program.note(talk);
        // Its hook can have missed one.
        talk.has_message |= was_told;
        talk.lost = lost;
        talk.is_over = true;
        let number = talk.number;
        record.write(&file)?;
        if stopped.is_err() {
            // While it can still run, the copies stay as they are.
            return Ok(());
        }
        self.look_once_more(lead, &mut record, number);
        talk_of(&mut record).process = None;
        record.write(&file)
    }

    /// Looks at the copies of a lead whose program is over, and keeps in `record` what there is to say.
    pub(super) fn look_once_more(&self, lead: &LeadKey, record: &mut Record, conversation: u32) {
        if let Err(error) = self.take_out_all(lead, record, conversation) {
            record.say(format!(
                "Nook could not look at what the lead has changed at the end, and tries it again \
                 with the next talk: {}.",
                describe(&error)
            ));
        }
    }
}

/// The conversation of a lead that starts or has ended.
fn talk_of(record: &mut Record) -> &mut Talk {
    { record.talk.as_mut() }.expect("a lead that starts has a conversation")
}

/// Has `record` say which projects a conversation that `knew` some has `known` only from now on.
fn say_who_joined(record: &mut Record, knew: &[Known], known: &[Known]) {
    let is_new = |it: &&Known| knew.iter().all(|before| before.name != it.name);
    for joined in known.iter().filter(|_| !knew.is_empty()).filter(is_new) {
        record.say(format!(
            "The lead also reads {} from now on, because it has joined the group.",
            joined.label
        ));
    }
}

/// The `agent` with the arguments and the sandbox that it has as a lead, from here on for everything
/// that looks at it.
fn as_lead(mut agent: config::Agent) -> Result<config::Agent, Error> {
    let lead = { agent.kind.and_then(|kind| kind.lead()) }.expect("it was chosen because it can");
    let sandbox = agent.sandbox.take().unwrap_or_default();
    let settled = (lead.settle)(agent.interactive_args()?, &sandbox);
    let (args, sandbox) = settled.map_err(|why| not_started(&why))?;
    (agent.interactive_args, agent.sandbox) = (Some(args), Some(sandbox));
    Ok(agent)
}

fn not_started(why: &str) -> Error {
    Error::other(format!("the lead cannot start: {why}"))
}

/// Fails if the lead can read no project of those that it is `known` to have, with the reason of each.
fn reads_something(record: &Record, known: &[Known]) -> Result<(), Error> {
    if { record.copies.values() }.any(|copy| copy.commit().is_some()) {
        return Ok(());
    }
    let why = known.iter().map(|it| {
        let why = record.copies[&it.name].missing.as_deref();
        format!("{}: {}", it.label, why.unwrap_or("Nook has no copy of it"))
    });
    Err(not_started(&format!(
        "it can read no project of its group: {}",
        why.collect::<Vec<_>>().join("; ")
    )))
}

/// The projects of `owner` that Nook cannot read now, each with the reason.
fn unread(owner: &Owner, latest: &LatestOf) -> Vec<String> {
    let unread = owner.projects.iter().filter_map(|it| {
        let unknown = latest[&it.name].as_ref().err()?;
        Some(format!("{}: {}", it.label, describe(&unknown.error)))
    });
    unread.collect()
}

/// `error`, which can come from the projects that Nook cannot read now, with what is wrong there.
fn with_unread(error: &Error, owner: &Owner, latest: &LatestOf) -> Error {
    let unread = unread(owner, latest);
    let error = describe(error);
    Error::other(if unread.is_empty() {
        error
    } else {
        let unread = unread.join("; ");
        format!("{error}; Nook cannot read all of them now: {unread}")
    })
}

/// A copy that `lead` can read, which runs in `runs_in`, and its branch. Git is asked in this one for
/// all, because Nook has made all in the same way.
fn one_copy(lead: &LeadKey, runs_in: &Path, record: &Record) -> Result<(PathBuf, String), Error> {
    let read = { record.copies.iter() }.find(|(_, copy)| copy.commit().is_some());
    let (project, copy) = read.ok_or_else(|| not_started("it has no copy to read"))?;
    let dir = match lead {
        LeadKey::Project(_) => runs_in.to_owned(),
        LeadKey::Group(_) => runs_in.join(project.as_str()),
    };
    Ok((dir, copy.branch.clone()))
}

/// With what the hooks of a lead find Nook in `dir`, and Nook knows the lead by its `secret`.
fn for_hooks(secret: &str, dir: &Path) -> BTreeMap<String, String> {
    BTreeMap::from([
        (operation::SECRET.to_owned(), secret.to_owned()),
        (operation::DIR.to_owned(), dir.display().to_string()),
    ])
}

/// The program of `agent` with the `args` that Nook gives it, as `lead`, and with the `prompt` if there is
/// one. It works in `runs_in`, and the lead of a project has a copy of `branch` there.
fn command_of(
    lead: &LeadKey,
    agent: &config::Agent,
    (args, prompt): (Vec<Arg>, Option<&str>),
    environment: &Environment,
    runs_in: &Path,
    branch: &str,
) -> Command {
    let about = TaskVariables {
        id: None,
        worktree: runs_in,
        project: lead.name(),
        branch,
        check: None,
    };
    let mut command = Command::new(&agent.command);
    let has_place =
        { args.iter() }.any(|arg| matches!(arg, Arg::User(arg) if arg.contains(PROMPT)));
    command.args(args.into_iter().filter_map(|arg| match arg {
        Arg::Nook(arg) => Some(arg),
        Arg::User(arg) if !arg.contains(PROMPT) => Some(arg),
        // Without one, the person says it on the terminal.
        Arg::User(arg) => prompt.map(|prompt| arg.replace(PROMPT, prompt)),
    }));
    if let Some(prompt) = prompt.filter(|_| !has_place) {
        // Its place was taken out with what a lead does not get. No option can follow it.
        command.args(["--", prompt]);
    }
    command.current_dir(runs_in);
    environment.apply(&mut command, &about);
    if lead.is_group() {
        // It has more than one of each.
        command.env_remove("NOOK_PROJECT").env_remove("NOOK_BRANCH");
    }
    command.env("TERM", TERM);
    command
}

/// What keeps Git in `copy` and beside it from the repositories above, also while the lead has none
/// there, in addition to what `environment` has for that.
fn ceiling(environment: &Environment, copy: &Path) -> Result<BTreeMap<String, String>, Error> {
    let above: Vec<_> = copy.ancestors().skip(1).take(2).collect();
    let above = above
        .iter()
        .map(|dir| dir.to_str().ok_or_else(|| Error::non_utf8_path(dir)));
    let mut ceiling = above.collect::<Result<Vec<_>, _>>()?.join(":");
    let own = environment.variables().get(OsStr::new(CEILING));
    if let Some(own) = own.and_then(|own| own.to_str()) {
        ceiling = format!("{ceiling}:{own}");
    }
    Ok([(CEILING.to_owned(), ceiling)].into())
}

/// How long `log` is by now. If nobody can tell, all of it counts as there already.
fn length_of(log: &File) -> u64 {
    log.metadata().map_or(u64::MAX, |log| log.len())
}

/// Ends `program` once nobody has been there for `limit` and it is not in the middle of an answer.
async fn end_once_idle(program: &Program, limit: Duration) -> Infallible {
    loop {
        sleep(limit.min(IDLE_POLL)).await;
        program.end_if_idle(limit);
    }
}

/// What ended a program first.
enum Exit {
    Itself(Result<ExitStatus, Error>),
    /// Nook, because somebody wants that or because the session could not be recorded.
    Nook(Option<Error>),
}

impl Exit {
    /// How the program ended. `wanted` is why Nook wants to end it, if it does. `in_turn` is whether it
    /// was in the middle of a turn.
    fn ending(self, wanted: Option<String>, with_daemon: bool, in_turn: InTurn) -> Ending {
        match (wanted, self) {
            (Some(why), _) => Ending::Stopped { why, in_turn },
            (None, Self::Nook(Some(error))) => Ending::Stopped {
                why: ended_because(&describe(&error)),
                in_turn,
            },
            _ if with_daemon => Ending::WithDaemon { in_turn },
            (None, Self::Itself(Ok(status))) => Ending::Itself {
                failure: (!status.success()).then(|| describe_exit(status)),
            },
            (None, Self::Itself(Err(error))) => Ending::Itself {
                failure: Some(format!("ended, and nobody knows how: {}", describe(&error))),
            },
            // Only a program that is to end has a session that is to end.
            (None, Self::Nook(None)) => Ending::Itself { failure: None },
        }
    }
}

#[cfg(test)]
mod tests;
