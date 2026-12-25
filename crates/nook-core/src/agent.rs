//! Running the coding agent of a task.
//!
//! The agent runs as the leader of its own process group in the task's worktree:
//! with [`run`] without any input, and with [`converse`] on a terminal where
//! clients type ([`crate::terminal`]). Its exit code decides only whether the task
//! goes on to Verifying. Whether the work is good is for the checks to say.
//!
//! However the agent ends, its whole process group is stopped before the task
//! leaves Running. A process that the agent left in the background could
//! otherwise change the worktree while it is committed and checked.
//!
//! An agent that failed may have stopped at a limit of its plan that ends by itself. Only its
//! adapter can tell, from the file in which the agent keeps its conversation. The task is an
//! Error either way, so an agent that writes something wrong there changes only the words.

pub(crate) mod event;

use std::path::Path;
use std::pin::{Pin, pin};
use std::{fs, io};

use nook_agent::{Arg, ReachedLimit, Start, StartContext, Temporary};
use nook_shell::Rules;
use tokio::process::Command;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::activity::Watch;
use crate::config::{self, PROMPT};
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::{AgentExtended, AgentNote, AgentPrompted, AgentUnheard, StateChanged};
use crate::note;
use crate::operation::{Asking, Guard, Hooks, RefWatch};
use crate::project::ProjectName;
use crate::step::{self, End, Ended, StepCommand, Surroundings};
use crate::stop;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir;
use crate::task_log;
use crate::terminal::Host;
use crate::transition::Trigger;

/// What an error calls this step.
pub(crate) const STEP: &str = "the agent";

/// The most bytes of the end of a conversation that an adapter gets. One line of it can have
/// the whole output of a command.
const CONVERSATION_LIMIT: usize = 1024 * 1024;

/// One run of an agent.
#[derive(Debug, Clone, Copy)]
pub struct AgentRun<'a> {
    /// The task, which must have a prepared worktree. It is Preparing, or already
    /// Running if the user started a conversation about it.
    pub task: &'a Task,
    /// The project of the task.
    pub project: &'a ProjectName,
    /// The agent to run.
    pub agent: &'a config::Agent,
    /// What the user wrote. The agent gets it inside its own
    /// [`prompt`](config::Agent::prompt). For a task that is already Running, it is
    /// what Nook says about the task, and the agent gets it as it is. Without it, the
    /// arguments that contain `{prompt}` are left out.
    pub prompt: Option<&'a str>,
    /// The environment of the project, with its `[env]` applied. Nook adds the options that
    /// keep Git from pushing before.
    pub environment: &'a Environment,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
    /// Where the agent can say what it does while it runs, if its kind does so.
    pub hooks: &'a Hooks,
    /// Gets what the agent says there about operations that can change branches.
    pub refs: &'a RefWatch,
    /// Gets when the agent tells there of an operation.
    pub watch: &'a Watch,
}

impl<'a> AgentRun<'a> {
    /// What the agent runs in, with `environment`.
    fn surroundings<'b>(&self, environment: &'b Environment) -> Surroundings<'b>
    where
        'a: 'b,
    {
        Surroundings {
            task: self.task,
            project: self.project,
            environment,
            logs: self.logs,
            check: None,
            is_trial: false,
        }
    }
}

/// Runs the agent of a prepared task to its end and returns the task, which is
/// then Verifying or Error.
///
/// The task moves to Running, and then to Verifying if the agent exits with
/// code 0. It moves to Error, with the reason, if a log cannot be opened, the
/// agent cannot be started, exits in any other way, runs longer than
/// its `timeout`, or is still running when `cancel` completes. If the adapter of its kind
/// proves that it stopped at a limit of its plan, the reason is that, and the limit is
/// recorded with it.
///
/// `unchanged` is awaited once the agent has exited with code 0 and no process of it is
/// left. If the agent changed nothing and that needs no check, it gives what happens to
/// the task instead. A task that would be Passed again goes on to Verifying if the agent
/// left a note or was not heard.
///
/// If the agent never told Nook that it had started, although its kind does, that is
/// recorded however the agent ended.
///
/// After its prompt, the agent is told how to leave a note ([`crate::note`]). If it left
/// one, that is recorded however the agent ended.
///
/// The program is started directly, without a shell, with the arguments of the
/// configuration and what the adapter of its kind adds. That and the whole text that
/// replaces `{prompt}` are recorded before the start. Its output goes to `agent.stdout`
/// and `agent.stderr` in the log directory.
///
/// # Errors
///
/// Fails as [`EventStore::record_agent_prompt`] and [`EventStore::change_state`] do,
/// among other things if the task is not Preparing. A failure of the agent is not an
/// error here: the returned task tells it.
pub async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: AgentRun<'_>,
    cancel: impl Future<Output = ()>,
    unchanged: impl Future<Output = Option<Trigger>>,
) -> Result<Task, Error> {
    let mut cancel = pin!(cancel);
    let prompt = begin(supervisor, store, &run, note::with_form, cancel.as_mut()).await?;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    let command = command(store, &run, &run.agent.args, prompt.as_deref(), None).await;
    let (ended, unheard, limit) = match command {
        Ok((command, asking)) => {
            let ended = step::run(supervisor, store, id, command, timeout, cancel).await;
            let unheard = unheard(&run, asking.as_ref(), &ended);
            let limit = reached_limit(&run, asking.as_ref(), &ended).await;
            (ended, unheard, limit)
        }
        Err(error) => (Err(error), None, None),
    };
    let note = match &ended {
        Ok(_) => read_note(&run, prompt.as_deref()),
        Err(_) => None,
    };
    let needs_a_look = note.is_some() || unheard.is_some();
    if let Some(note) = note {
        store.record_note(id, note)?;
    }
    if let Some(unheard) = unheard {
        store.record_agent_unheard(id, unheard)?;
    }
    let (mut trigger, mut reason) = outcome(ended, limit, &format!("{timeout:?}"));
    if trigger == Trigger::AgentSucceeded
        && let Some(instead) = unchanged.await
        // A task that is Passed again would hide it.
        && !(needs_a_look && instead == Trigger::NothingChanged)
    {
        (trigger, reason) = (instead, "the agent changed nothing".to_owned());
    }
    finish(store, id, trigger, reason, limit)
}

/// Like [`run`], but starts the agent with its `interactive_args` on a terminal.
/// The clients of `host` see it and type on it, and the agent goes on while there
/// is none. A client can also finish it, which is a success whatever the agent exits
/// with.
///
/// `untouched` and `unchanged` are awaited once the agent has ended and no process of it
/// is left. If the user sent the agent no message, `untouched` gives the change that had
/// ended the task, if everything is as it was before the conversation, and the task goes
/// back to that, or to Error if `untouched` gives an error. Otherwise `unchanged` gives a
/// trigger, if there is nothing to check. Either is what happens to the task, however the
/// agent ended. That an agent was not heard is recorded as in [`run`], unless the task goes
/// back, and a task that would be Passed again then goes on to Verifying.
///
/// The `timeout` of the agent counts only the time without input and output. All
/// that the terminal shows goes to `agent.stdout`. The session ends for the
/// clients after the task has left Running.
///
/// The agent can ask the user, so it is told nothing about notes, and none is read. It also
/// tells the user itself about a limit of its plan, and goes on.
///
/// # Errors
///
/// Returns the errors of [`run`].
pub(crate) async fn converse(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: AgentRun<'_>,
    mut host: Host,
    cancel: impl Future<Output = ()>,
    untouched: impl Future<Output = Option<Result<StateChanged, Error>>>,
    unchanged: impl Future<Output = Option<Trigger>>,
) -> Result<Task, Error> {
    let mut cancel = pin!(cancel);
    let prompt = begin(supervisor, store, &run, str::to_owned, cancel.as_mut()).await?;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    host.watch.begin_session(prompt.is_some());
    let command = match run.agent.interactive_args() {
        Ok(args) => command(store, &run, args, prompt.as_deref(), Some(&mut host)).await,
        Err(error) => Err(error),
    };
    let (ended, unheard) = match command {
        Ok((command, asking)) => {
            let ended = step::run(supervisor, store, id, command, timeout, cancel).await;
            let unheard = unheard(&run, asking.as_ref(), &ended);
            (ended, unheard)
        }
        Err(error) => (Err(error), None),
    };
    let has_message = host.watch.end_session();
    let is_over = ended.as_ref().map_or(true, |ended| ended.stopped.is_ok());
    let waited = format!("{timeout:?} without input or output");
    let (mut trigger, mut reason) = outcome(ended, None, &waited);
    if is_over
        && !has_message
        && let Some(stop) = untouched.await
    {
        tracing::info!(task = %id, reason, "nothing happened in the conversation");
        return match stop {
            Ok(stop) => store.change_state(id, StateChanged::back_to(stop)),
            Err(error) => finish(store, id, Trigger::AgentFailed, describe(&error), None),
        };
    }
    let is_unheard = unheard.is_some();
    if let Some(unheard) = unheard {
        store.record_agent_unheard(id, unheard)?;
    }
    if is_over && let Some(instead) = unchanged.await {
        reason = format!("nothing changed in the conversation: {reason}");
        trigger = match instead {
            // A task that is Passed again would hide it.
            Trigger::NothingChanged if is_unheard => Trigger::AgentSucceeded,
            _ => instead,
        };
    }
    finish(store, id, trigger, reason, None)
}

/// Moves the task to Running, unless it already is, and returns the whole text for
/// the agent, which is recorded, if it gets one. `complete` adds what Nook tells the agent
/// whatever the task is. Waits before that while the project is stopped.
async fn begin(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &AgentRun<'_>,
    complete: impl FnOnce(&str) -> String,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Option<String>, Error> {
    let id = run.task.id;
    let prompt = if run.task.state == TaskState::Running {
        stop::wait_until_started(supervisor, store, STEP, cancel).await?;
        run.prompt.map(str::to_owned)
    } else {
        let change = StateChanged::new(
            TaskState::Preparing,
            Trigger::PreparationSucceeded,
            "the worktree is ready".to_owned(),
        )?;
        while let Err(error) = store.change_state(id, change.clone()) {
            let Error::ProjectStopped { .. } = error else {
                return Err(error);
            };
            stop::wait_until_started(supervisor, store, STEP, cancel.as_mut()).await?;
        }
        run.prompt.map(|prompt| run.agent.prompt_for(prompt))
    };
    let prompt = prompt.as_deref().map(complete);
    if let Some(prompt) = &prompt {
        let prompted = AgentPrompted {
            agent: run.agent.name.clone(),
            prompt: prompt.clone(),
        };
        store.record_agent_prompt(id, prompted)?;
    }
    Ok(prompt)
}

/// What to record if the agent of `run`, which can talk through `asking`, has ended without a
/// word. One that did not start had nothing to say.
fn unheard(
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
    ended: &Result<Ended, Error>,
) -> Option<AgentUnheard> {
    let asking = asking.filter(|asking| ended.is_ok() && !asking.is_heard())?;
    Some(AgentUnheard {
        agent: run.agent.kind?.title().to_owned(),
        advice: asking.if_unheard.clone(),
    })
}

/// The limit at which the agent of `run`, which can talk through `asking`, stopped. It is
/// `None` if that is not sure, and if the agent did not fail by itself.
async fn reached_limit(
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
    ended: &Result<Ended, Error>,
) -> Option<ReachedLimit> {
    let Ok(End::Exited(status)) = &ended.as_ref().ok()?.end else {
        return None;
    };
    if status.success() {
        return None;
    }
    let (kind, transcript) = (run.agent.kind?, asking?.transcript()?);
    let path = transcript.clone();
    let read = move || -> io::Result<Option<ReachedLimit>> {
        // The agent chose the path, and a pipe could keep the task waiting forever.
        if !fs::metadata(&path)?.is_file() {
            return Ok(None);
        }
        let (end, _) = note::read_end(&path, CONVERSATION_LIMIT)?;
        Ok(kind.reached_limit(&end))
    };
    let read = spawn_blocking(read).await;
    read.expect("an adapter does not panic")
        .unwrap_or_else(|error| {
            tracing::warn!(path = %transcript.display(), %error, "could not look for a limit");
            None
        })
}

/// The note that the agent of `run` left, which got `prompt`.
fn read_note(run: &AgentRun<'_>, prompt: Option<&str>) -> Option<AgentNote> {
    let path = task_log::agent_stdout(run.logs);
    note::read(&path, prompt.unwrap_or_default()).unwrap_or_else(|error| {
        tracing::error!(path = %path.display(), %error, "could not look for a note");
        None
    })
}

/// What the end of the agent does to the task and why. `limit` is the one at which it
/// stopped, and `waited` says how long an agent that timed out ran.
fn outcome(
    ended: Result<Ended, Error>,
    limit: Option<ReachedLimit>,
    waited: &str,
) -> (Trigger, String) {
    match ended {
        Ok(ended) => judge(ended, limit, waited),
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    }
}

/// Moves the Running task `id` on, whose agent stopped at `limit` if there is one.
fn finish(
    store: &mut EventStore,
    id: TaskId,
    trigger: Trigger,
    reason: String,
    limit: Option<ReachedLimit>,
) -> Result<Task, Error> {
    tracing::info!(task = %id, %trigger, reason, "the agent ended");
    let change = StateChanged::new(TaskState::Running, trigger, reason)?;
    store.change_state(id, change.with_usage_limit(limit))
}

/// The command of the agent with `args`, in which `prompt` replaces `{prompt}`, and with what
/// the adapter of its kind adds, which is recorded. An agent without a kind gets nothing else.
///
/// An agent whose kind says what it does can do so as long as the caller keeps the
/// [`Asking`].
async fn command<'h, 'a>(
    store: &mut EventStore,
    run: &AgentRun<'a>,
    args: &[String],
    prompt: Option<&str>,
    host: Option<&'h mut Host>,
) -> Result<(StepCommand<'h>, Option<Asking<'a>>), Error> {
    let mut start = match run.agent.kind {
        Some(kind) => {
            kind.start(&StartContext {
                args,
                sandbox: run.agent.sandbox.as_ref(),
                environment: run.environment.variables(),
                temporary: run.environment.temporary().map(|dir| Temporary {
                    dir,
                    mark: task_dir::MARK,
                }),
                worktree: &run.task.worktree,
                files: &task_log::agent_files(run.logs),
                nook: run.hooks.program()?,
            })
        }
        .map_err(|reason| Error::other(format!("the agent cannot start: {reason}")))?,
        None => Start::unchanged(args),
    };
    let asks = run.agent.kind.is_some_and(|kind| kind.hook().is_some());
    let mut asking = if asks {
        let rules = store.history(run.task.id)?.forbidden();
        let guard = guard(rules, run, host.is_some()).await?;
        let (refs, watch) = (run.refs.clone(), run.watch.clone());
        let asking = { run.hooks }.begin(run.project, run.task, run.logs, guard, refs, watch)?;
        Some(asking)
    } else {
        None
    };
    if let Some(asking) = &mut asking {
        start.env.extend(asking.variables());
        asking.if_unheard = start.if_unheard.take();
    }
    let added = AgentExtended::of(&start, run.agent.sandbox.clone());
    if !added.is_empty() {
        store.record_agent_extended(run.task.id, added)?;
    }
    if !start.files.is_empty() {
        task_log::write_agent_files(run.logs, &start.files)?;
    }
    let mut command = Command::new(&run.agent.command);
    command.args(
        start
            .args
            .into_iter()
            .filter_map(|arg| match (arg, prompt) {
                (Arg::Nook(arg), _) => Some(arg),
                (Arg::User(arg), Some(prompt)) => Some(arg.replace(PROMPT, prompt)),
                (Arg::User(arg), None) => (!arg.contains(PROMPT)).then_some(arg),
            }),
    );
    let environment = run.environment.with_overrides(&start.env);
    let mut command = run
        .surroundings(&environment)
        .apply(command, "agent", host)?;
    command.is_agent = true;
    Ok((command, asking))
}

/// What the agent of `run` must not do, by `rules`. `talks` says whether the user talks to it.
async fn guard(rules: Rules, run: &AgentRun<'_>, talks: bool) -> Result<Guard, Error> {
    let nook = run.hooks.dir().to_owned();
    let (worktree, environment) = (run.task.worktree.clone(), run.environment.clone());
    spawn_blocking(move || Guard::new(rules, &nook, &worktree, &environment, talks))
        .await
        .expect("asking Git does not panic")
}

/// How the agent ended and why.
fn judge(ended: Ended, limit: Option<ReachedLimit>, waited: &str) -> (Trigger, String) {
    let (trigger, reason) = match ended.end {
        // It can exit with code 0 because the daemon told it to end.
        Ok(End::Exited(status)) if status.success() && ended.daemon_stopping => (
            Trigger::AgentFailed,
            "the daemon stopped while the agent ran".to_owned(),
        ),
        // When it ends is for the board to say, because every agent of the account waits.
        Ok(End::Exited(_)) if limit.is_some() => (Trigger::AgentFailed, "usage limit".to_owned()),
        Ok(End::Exited(status)) => (
            if status.success() {
                Trigger::AgentSucceeded
            } else {
                Trigger::AgentFailed
            },
            format!("the agent {}", describe_exit(status)),
        ),
        Ok(End::Interrupted) => (
            Trigger::Interrupted,
            "the agent was interrupted by the user".to_owned(),
        ),
        // Its exit code says only how it takes a signal.
        Ok(End::Finished) => (
            Trigger::AgentSucceeded,
            "the user finished the conversation".to_owned(),
        ),
        Ok(End::TimedOut) => (
            Trigger::AgentTimedOut,
            format!("the agent timed out after {waited}"),
        ),
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    };
    match ended.stopped {
        Ok(()) => (trigger, reason),
        Err(error) => {
            // A surviving process could still change what the checks verify.
            let trigger = match trigger {
                Trigger::AgentSucceeded => Trigger::AgentFailed,
                other => other,
            };
            (trigger, format!("{reason}; {}", describe(&error)))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::{pending, ready};
    use std::time::Duration;

    use nook_agent::Kind;
    use nook_test_support::{FakeAgent, OTHER_AGENT, TempHome, TestRepo};

    use super::{AgentRun, converse};
    use crate::config::{Agent, ConfigFile};
    use crate::environment::Environment;
    use crate::event::TaskCreated;
    use crate::operation::{Hooks, RefWatch};
    use crate::store::Stores;
    use crate::store::fixture::{Fixture, created};
    use crate::supervisor::Supervisor;
    use crate::task::TaskState;
    use crate::terminal::channel;
    use crate::transition::Trigger;

    #[tokio::test]
    async fn a_conversation_that_changed_nothing_is_verified_if_the_agent_was_not_heard() {
        for (kind, state) in [
            (None, TaskState::Passed),
            (Some(Kind::new(&OTHER_AGENT)), TaskState::Verifying),
        ] {
            let (fixture, home) = (Fixture::new(), TempHome::new());
            let mut store = fixture.open();
            let repo = TestRepo::init(home.path().join("repo"));
            let created = TaskCreated {
                worktree: repo.path().to_owned(),
                interactive: true,
                ..created("nook/1")
            };
            let task = store.create_task(|_| created).unwrap();
            // It runs no hook.
            let script = FakeAgent::new().write_to(home.path());
            let agent = Agent {
                name: "fake".to_owned(),
                kind,
                prompt: "{task}".to_owned(),
                command: script.path().display().to_string(),
                args: Vec::new(),
                interactive_args: Some(Vec::new()),
                sandbox: None,
                timeout: Duration::from_secs(60),
                file: ConfigFile::Project,
            };
            let (host, _terminal) = channel();
            let run = AgentRun {
                task: &task,
                project: &fixture.project,
                agent: &agent,
                prompt: None,
                environment: &Environment::from_iter([("PATH", "/usr/bin:/bin")]),
                logs: &fixture.nook.task_logs(&fixture.project, task.id),
                hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
                refs: &RefWatch::default(),
                watch: &host.watch.clone(),
            };
            let unchanged = ready(Some(Trigger::NothingChanged));

            let supervisor = Supervisor::new();
            let (never, touched) = (pending(), ready(None));
            let task = converse(
                &supervisor,
                &mut store,
                run,
                host,
                never,
                touched,
                unchanged,
            );

            assert_eq!(task.await.unwrap().state, state);
        }
    }
}
