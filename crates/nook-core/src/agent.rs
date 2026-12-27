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
//! Error either way. An agent that writes something wrong there changes the words, ends its own run
//! ([`at_limit`]), and lets Nook resume the task once ([`crate::limit_wait`]).

mod at_limit;
pub(crate) mod event;

pub use at_limit::LOOK;

use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::task::{Poll, ready};
use std::time::Duration;

use nook_agent::{Arg, ReachedLimit, Start, StartContext, Temporary};
use nook_shell::Rules;
use tokio::process::Command;
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use crate::Error;
use crate::account::{Accounts, Home, InUse, Wanted};
use crate::activity::Watch;
use crate::config::{self, Failure, PROMPT};
use crate::during::{self, During, SentBack};
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::event::{
    AccountTaken, AgentExtended, AgentNote, AgentPrompted, AgentUnheard, RefsChanged,
    SessionReported, StateChanged, Unused,
};
use crate::note;
use crate::operation::{self, Asking, FileId, Guard, Hooks, RefWatch};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::reach::{self, LIMIT, Looked, ReposGiven, Starting};
use crate::refs;
use crate::resume::in_the_way::stopped_by_account;
use crate::resume::undelivered::is_in_doubt;
use crate::resume::{self, Conversation, printed};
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

/// One run of an agent.
#[derive(Debug, Clone)]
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
    /// what Nook says about the task, and the agent gets it as it is, and so for a
    /// `conversation`. Without it, the arguments that contain `{prompt}` are left out.
    pub prompt: Option<&'a str>,
    /// The earlier conversation in which the agent goes on. If it is gone, the task is Failed,
    /// and its reason asks whether to retry it, unless there is a text `if_gone`.
    pub conversation: Option<&'a Conversation>,
    /// What the agent gets instead of the `prompt` in a new conversation, in which [`run`] starts
    /// it if the earlier one is gone.
    pub if_gone: Option<&'a str>,
    /// Why the agent does not go on in the earlier conversation, once it was found to be gone.
    /// It is recorded with the text that the agent gets instead.
    pub anew_because: Option<String>,
    /// The environment of the project, with its `[env]` applied and the values of the task, because
    /// they decide where the agent can write. [`run`] gets it with the options that keep Git from
    /// pushing.
    pub environment: &'a Environment,
    /// Says with which account the agent works.
    pub accounts: &'a Accounts,
    /// The log directory of the task, from
    /// [`NookDir::task_logs`](crate::paths::NookDir::task_logs).
    pub logs: &'a Path,
    /// Where the agent can say what it does while it runs, if its kind does so.
    pub hooks: &'a Hooks,
    /// Gets what the agent says there about operations that can change branches.
    pub refs: &'a RefWatch,
    /// Gets when the agent tells there of an operation.
    pub watch: &'a Watch,
    /// The gates that run when the agent is about to end, if there are any. Only [`run`] runs
    /// them, and only if the kind of the agent can be sent back.
    pub during: Option<&'a During<'a>>,
    /// [`LOOK`], but for a test. Only [`run`] looks. In a conversation, the user sees the limit.
    pub look: Duration,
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

    /// Lets the agent start in a new conversation, because the earlier one cannot go on, as
    /// `reason` says. Returns whether it may.
    pub(crate) fn start_anew(&mut self, reason: &str) -> bool {
        let Some(prompt) = self.if_gone.take() else {
            return false;
        };
        tracing::info!(task = %self.task.id, reason, "the agent starts a new conversation");
        (self.conversation, self.prompt) = (None, Some(prompt));
        self.anew_because = Some(reason.to_owned());
        true
    }

    /// The whole text for the agent, if it gets one, with what it is told about `repos`.
    /// `complete` adds what Nook tells the agent whatever the task is.
    fn text(&self, repos: &ReposGiven, complete: fn(&str) -> String) -> Option<String> {
        let prompt = self.prompt?;
        let is_whole = self.task.state == TaskState::Running || self.conversation.is_some();
        Some(if is_whole {
            complete(&repos.add_to(prompt))
        } else {
            complete(&repos.add_to(&self.agent.prompt_for(prompt)))
        })
    }
}

/// What the agent of a run gets, from [`get_ready`].
#[derive(Debug)]
pub struct Given<'a> {
    /// Those of the agent with which it starts.
    args: &'a [String],
    /// The whole text, if it gets one.
    prompt: Option<String>,
    /// The repositories of other projects.
    repos: ReposGiven,
    /// The account that it uses, if its kind has some.
    account: Option<InUse>,
    /// Decides about its operations, if its kind asks.
    guard: Option<Guard>,
}

/// A run whose agent only has to be started.
#[derive(Debug)]
pub struct Ready<'a> {
    pub run: AgentRun<'a>,
    /// What [`get_ready`] found for it, or why its agent cannot start.
    pub given: Result<Given<'a>, Error>,
}

/// What came of an agent that ran.
#[derive(Debug)]
pub enum Ran {
    /// It is over.
    Over {
        /// The task then.
        task: Box<Task>,
        /// Whether what the agent changed was compared and recorded before the end was. If it is
        /// compared again, what a person changes from then on counts as changed by the agent. The
        /// end itself does not say it, because a stop of the user can change that.
        is_compared: bool,
    },
    /// The conversation in which it was to go on is gone, as this says, and it is to start in a new
    /// one. The task is still Running.
    Anew(String),
}

/// An agent that is ready to start.
struct ToStart<'h, 'a> {
    command: StepCommand<'h>,
    /// Listens to the agent, if its kind says what it does.
    asking: Option<Asking<'a>>,
    /// The whole text that it gets, if it gets one.
    prompt: Option<String>,
}

/// Runs an agent that is [ready](get_ready) to its end and returns the task, which is
/// then Verifying or Error.
///
/// The Running task moves to Verifying if the agent exits with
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
/// `changed` is awaited if the agent failed without a sign of work, and its kind often cannot
/// give one. It says whether something is known to be not as it was before the start. If not, what
/// the agent was told counts as not delivered, so that the next one gets it.
///
/// If the agent never told Nook that it had started, although its kind does, that is
/// recorded however the agent ended.
///
/// If the agent was to go on in a conversation that is gone, the task is Failed instead, and
/// the reason asks whether to retry it. Nook looks for the record before the start, and
/// again if the agent fails before it was heard. With [`AgentRun::if_gone`], nobody is asked: this
/// returns [`Ran::Anew`], and the caller gets the agent ready again. What this one changed is
/// recorded before, from `changed_refs`, because the next one is compared with what is there then.
/// If that is a Git setting, no other agent starts, and the task moves to Error.
///
/// If the agent itself failed or timed out, that is recorded as the
/// [`Failure`] of the task, which another run may solve. If it stopped at a limit of its plan, the
/// task waits for the end of that. Anything else that went wrong is neither.
/// Another run would hide a changed Git setting, so `changed_refs` is awaited and recorded before
/// that, while the task is still Running. If it fails or `cancel` completes first, no [`Failure`]
/// is recorded, the task does not wait, and the reason says so. So wherever there is one of them,
/// the settings were compared. If the user stops the task later than that, the store leaves both
/// out of what it records.
/// Until then, how the agent ended is kept for the [`recovery`](crate::recovery) after a crash. If
/// the event store fails meanwhile, the caller has to
/// [record](crate::recovery::record_kept_end) what is kept once the store works.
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
/// Fails as [`EventStore::change_state`] does, among other things if the task is not Running. A
/// failure of the agent is not an error here: the returned task tells it.
pub async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    ready: Ready<'_>,
    cancel: impl Future<Output = ()>,
    changed: impl Future<Output = bool>,
    unchanged: impl Future<Output = Option<Trigger>>,
    changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
) -> Result<Ran, Error> {
    let mut cancel = pin!(cancel);
    let Ready { run, given } = ready;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    let mut sent_back = SentBack::default();
    let to_start = match given {
        Ok(given) => to_start(store, &run, given, None).await,
        Err(error) => Err(error),
    };
    // The limit at which the agent stopped without an end of its process.
    let mut left_at = None;
    let (ended, asking, prompt) = match to_start {
        Ok(ToStart {
            command,
            asking,
            prompt,
        }) => {
            let is_over = async {
                tokio::select! {
                    // Whoever stops the task does not want Nook to resume it.
                    biased;
                    () = cancel.as_mut() => {}
                    limit = at_limit::has_nothing_to_do(&run, asking.as_ref()) => {
                        left_at = Some(limit);
                    }
                }
            };
            // In a box, because each of those around it would hold a copy.
            let working = Box::pin(step::run(supervisor, store, id, command, timeout, is_over));
            let working =
                during::beside(supervisor, &run, asking.as_ref(), &mut sent_back, working);
            let ended = printed::follow(asking.as_ref(), run.logs, working).await;
            (ended, asking, prompt)
        }
        Err(error) => (Err(error), None, None),
    };
    let lost = lost(&run, asking.as_ref(), &ended, false).await;
    let unheard = unheard(&run, asking.as_ref(), &ended);
    let limit = left_at.or(reached_limit(&run, asking.as_ref(), &ended).await);
    // Nobody listens to the agent anymore.
    drop(asking);
    if let Some(reason) = lost {
        let cause = Cause {
            has_run: ended.is_ok(),
            ..Cause::default()
        };
        return leave(store, &run, (reason, cause), changed_refs, cancel).await;
    }
    let note = match &ended {
        Ok(_) => read_note(&run, prompt.as_deref()),
        Err(_) => None,
    };
    let has_note = note.is_some() || sent_back.has_note;
    let needs_a_look = has_note || unheard.is_some();
    let is_over = ended.as_ref().is_ok_and(|ended| ended.stopped.is_ok());
    let mut cause = Cause::of(&ended, limit);
    let (mut trigger, mut reason) = outcome(ended, limit, &format!("{timeout:?}"));
    let ends = end(trigger, reason.clone(), cause)?;
    if let Err(error) = record_said(store, id, unheard, note) {
        // Nobody records anymore whether the agent was heard.
        store.keep_end(id, &ends.out_of_sight(run.logs));
        return Err(error);
    }
    // What follows can take a while, and the next daemon has to know it if this one stops then.
    store.keep_end(id, &ends);
    let mut is_compared = false;
    if cause.failure.is_some() || cause.waits {
        match note_refs(store, run.task, changed_refs, cancel).await {
            Ok(_) => is_compared = true,
            // That can be over soon, and the settings are compared again then.
            Err(error @ Error::EventStore { .. }) => return Err(error),
            Err(error) => {
                (cause.failure, cause.waits) = (None, false);
                if matches!(error, Error::Interrupted { .. }) {
                    trigger = Trigger::Interrupted;
                    reason.push_str("; the user stopped the task");
                } else {
                    reason = format!("{reason}; {}", refs::why_not_compared(&error));
                }
            }
        }
    }
    let mut unused = did_nothing(&run, trigger).filter(|_| is_over && !has_note);
    if unused.is_some() && changed.await {
        unused = None;
    }
    if trigger == Trigger::AgentSucceeded
        && let Some(instead) = unchanged.await
        // A task that is Passed again would hide it.
        && !(needs_a_look && instead == Trigger::NothingChanged)
    {
        (trigger, reason) = (instead, "the agent changed nothing".to_owned());
    }
    let ended = finish(store, id, trigger, reason, cause, unused)?;
    Ok(over(ended, is_compared))
}

/// Records that the agent of the task `id` was `unheard`, if so, and the `note` that it left.
fn record_said(
    store: &mut EventStore,
    id: TaskId,
    unheard: Option<AgentUnheard>,
    note: Option<AgentNote>,
) -> Result<(), Error> {
    if let Some(unheard) = unheard {
        store.record_agent_unheard(id, unheard)?;
    }
    if let Some(note) = note {
        store.record_note(id, note)?;
    }
    Ok(())
}

fn over(task: Task, is_compared: bool) -> Ran {
    let task = Box::new(task);
    Ran::Over { task, is_compared }
}

/// Leaves the conversation of `run`, which is gone, as `reason` says: for a new one, if there is a
/// text for that. If it ends the task, that is because of `cause`. `changed_refs` and `cancel` are as
/// for [`run`].
///
/// The task stays Running until the next one starts, which can be days later, and the recovery
/// treats it like any other Running task: its agent failed. Nothing is delivered until then, and
/// what changed so far is compared here.
async fn leave(
    store: &mut EventStore,
    run: &AgentRun<'_>,
    (reason, cause): (String, Cause),
    changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Ran, Error> {
    let id = run.task.id;
    if run.if_gone.is_none() {
        let gone = Trigger::ConversationGone;
        return Ok(over(finish(store, id, gone, reason, cause, None)?, false));
    }
    store.record_conversation_left(id, reason.clone())?;
    let compared = note_refs(store, run.task, changed_refs, cancel).await;
    let is_compared = compared.is_ok();
    let (trigger, why) = match compared {
        Ok(None) => {
            // What a person changes from now on, before the next one starts, is not from an agent.
            store.forget_refs_read(id)?;
            return Ok(Ran::Anew(reason));
        }
        Ok(Some(why)) => (Trigger::AgentFailed, why),
        Err(error @ Error::Interrupted { .. }) => (Trigger::Interrupted, describe(&error)),
        Err(error) => (Trigger::AgentFailed, refs::why_not_compared(&error)),
    };
    let ended = finish(store, id, trigger, why, cause, None)?;
    Ok(over(ended, is_compared))
}

/// Records what `changed_refs` finds for the last run of `task`. Returns why the task cannot go on
/// after that, if so.
///
/// # Errors
///
/// Fails if that is not known or not recorded, and with [`Error::Interrupted`] if `cancel`
/// completes first.
async fn note_refs(
    store: &mut EventStore,
    task: &Task,
    changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Option<String>, Error> {
    let changed = tokio::select! {
        biased;
        () = cancel => return Err(Error::Interrupted { step: STEP.to_owned() }),
        changed = changed_refs => changed?,
    };
    let stopped = refs::why_stopped(task, &changed);
    refs::note(store, task.id, changed)?;
    Ok(stopped)
}

/// Like [`run`], but starts the agent with its `interactive_args` on a terminal.
/// The clients of `host` see it and type on it, and the agent goes on while there
/// is none. A client can also finish it, which is a success whatever the agent exits
/// with.
///
/// `untouched` and `unchanged` are awaited once the agent has ended and no process of it
/// is left. If the user sent the agent no message, `untouched` says whether everything is as it
/// was before the conversation. If the task had ended before, it goes back to that, and if the
/// agent did not start, the reason says why. Otherwise `unchanged` gives a
/// trigger, if there is nothing to check. Either is what happens to the task, however the
/// agent ended. That an agent was not heard is recorded as in [`run`], and a task that would be
/// Passed again because of `unchanged` then goes on to Verifying.
///
/// The `timeout` of the agent counts only the time without input and output. All
/// that the terminal shows goes to `agent.stdout`. The session ends for the
/// clients after the task has left Running.
///
/// The agent can ask the user, so it is told nothing about notes, and none is read. It also
/// tells the user itself about a limit of its plan, and goes on. The user saw how it ended, so
/// no [`Failure`] is recorded.
///
/// # Errors
///
/// Returns the errors of [`run`].
pub(crate) async fn converse(
    supervisor: &Supervisor,
    store: &mut EventStore,
    ready: Ready<'_>,
    mut host: Host,
    cancel: impl Future<Output = ()>,
    untouched: impl Future<Output = Left>,
    unchanged: impl Future<Output = Option<Trigger>>,
) -> Result<Task, Error> {
    let Ready { run, given } = ready;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    host.watch.begin_session(run.prompt.is_some());
    let to_start = match given {
        Ok(given) => to_start(store, &run, given, Some(&mut host)).await,
        Err(error) => Err(error),
    };
    let (ended, asking) = match to_start {
        Ok(ToStart {
            command, asking, ..
        }) => {
            // It can wait for its user for days.
            let _rests = supervisor.room().rest();
            let ended = step::run(supervisor, store, id, command, timeout, cancel).await;
            (ended, asking)
        }
        Err(error) => (Err(error), None),
    };
    let unheard = unheard(&run, asking.as_ref(), &ended);
    let lost = lost(&run, asking.as_ref(), &ended, true).await;
    // Nobody listens to the agent anymore.
    drop(asking);
    let has_message = host.watch.end_session();
    if let Some(reason) = lost {
        let (gone, cause) = (Trigger::ConversationGone, Cause::default());
        return finish(store, id, gone, reason, cause, None);
    }
    let is_unheard = unheard.is_some();
    if let Some(unheard) = unheard {
        store.record_agent_unheard(id, unheard)?;
    }
    let is_over = ended.as_ref().map_or(true, |ended| ended.stopped.is_ok());
    let not_started = ended.is_err();
    let waited = format!("{timeout:?} without input or output");
    let (mut trigger, mut reason) = outcome(ended, None, &waited);
    let mut unused = None;
    if is_over && !has_message {
        let left = untouched.await;
        if !matches!(left, Left::Changes) {
            unused = did_nothing(&run, trigger);
        }
        if let Left::Back(stop) = left {
            tracing::info!(task = %id, reason, "nothing happened in the conversation");
            return match { *stop }.map(StateChanged::back_to) {
                Ok(back) if not_started => store.change_state(id, back.without_agent(&reason)),
                Ok(back) => store.change_state(id, back.with_unused(unused)),
                Err(error) => {
                    let mut says = describe(&error);
                    if not_started {
                        says = format!("{says}; its agent did not start: {reason}");
                    }
                    let (failed, cause) = (Trigger::AgentFailed, Cause::default());
                    finish(store, id, failed, says, cause, unused)
                }
            };
        }
    }
    if is_over && let Some(instead) = unchanged.await {
        reason = format!("nothing changed in the conversation: {reason}");
        trigger = match instead {
            // A task that is Passed again would hide it.
            Trigger::NothingChanged if is_unheard => Trigger::AgentSucceeded,
            _ => instead,
        };
    }
    finish(store, id, trigger, reason, Cause::default(), unused)
}

/// What a conversation in which the user wrote nothing left behind.
#[derive(Debug)]
pub(crate) enum Left {
    /// Something is not as it was before.
    Changes,
    /// Nothing that Nook knows of, but the task does not go back to where it was.
    NothingKnown,
    /// Nothing, and this change had ended the task before, to which it goes back. An error if
    /// that failed.
    Back(Box<Result<StateChanged, Error>>),
}

/// What [`find`] found for an agent. Nothing of it is recorded yet.
struct Found<'a> {
    args: &'a [String],
    prompt: Option<String>,
    repos: ReposGiven,
    /// The account that it uses or needs, if that is known.
    taken: Option<AccountTaken>,
    /// Its account and its guard, or why it cannot have them.
    opened: Result<(Option<InUse>, Option<Guard>), Error>,
}

/// Finds and records what the agent of `run` gets, and moves its task to Running, unless it already
/// is. `talks` says whether the user talks to the agent. Everything that can take long is done
/// here, such as the wait for the start of a stopped project, for the disk of another project, and
/// for an account. So [`run`] and [`converse`] start the agent at once.
///
/// `look` comes after that: it takes the snapshots of the worktree and the repository with which
/// the caller compares what the agent leaves. A person may change them while this waits, and the
/// agent would be blamed for that. The task gets to Running last, so whoever sees that it is can
/// rely on the snapshots. If the project was stopped by then, all of it is done again after the
/// next start, which can be days later. The agent is then also told what is there by then. What
/// `look` returned before is dropped first.
///
/// Returns what the agent gets, or why it cannot start, and what `look` returned. It is `None` if
/// the agent cannot go on in its conversation. The task is then Failed.
///
/// # Errors
///
/// Fails as `look` and the `store` do, and if `cancel` completes or the daemon stops before the
/// task is Running. If `look` fails too, the stop is the error.
pub async fn get_ready<'a, T, L: Future<Output = Result<T, Error>>>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &mut AgentRun<'a>,
    talks: bool,
    cancel: impl Future<Output = ()>,
    look: impl Fn() -> L,
) -> Result<Option<(Result<Given<'a>, Error>, T)>, Error> {
    let (mut cancel, mut is_cancelled) = (pin!(cancel), false);
    // It is asked again after it has completed, if the project was stopped too.
    let mut cancel = pin!(poll_fn(|context| {
        if !is_cancelled {
            ready!(cancel.as_mut().poll(context));
            is_cancelled = true;
        }
        Poll::Ready(())
    }));
    let id = run.task.id;
    let is_running = store.task(id)?.state == TaskState::Running;
    loop {
        let started = stop::wait_until_started(supervisor, store, STEP, cancel.as_mut()).await;
        let found = match started {
            Err(error) if is_running => Err(error),
            started => {
                started?;
                if !is_running && is_gone(store, run, talks).await? {
                    return Ok(None);
                }
                // In a box, because each of those around it would hold a copy.
                Box::pin(find(supervisor, store, run, talks, cancel.as_mut())).await
            }
        };
        let seen = match look().await {
            Ok(seen) => seen,
            // A stop that came before counts, and not what goes wrong after it.
            Err(error) => {
                return unless_stopped(supervisor, cancel, async { Err(error) }).await;
            }
        };
        let may_start = if is_running {
            let can_start = found.as_ref().is_ok_and(|found| found.opened.is_ok());
            !can_start || store.stop()?.is_none()
        } else {
            begin(store, id)?
        };
        if may_start {
            let given = found.and_then(|found| record(store, run, found));
            return Ok(Some((given, seen)));
        }
        // What changes from now on is not from the agent, also if the daemon stops meanwhile.
        store.forget_refs_read(id)?;
    }
}

/// Whether the agent of `run`, whose task is Preparing, can neither go on in its conversation nor
/// start in a new one. The task is then Failed.
async fn is_gone(
    store: &mut EventStore,
    run: &mut AgentRun<'_>,
    talks: bool,
) -> Result<bool, Error> {
    if let Some(conversation) = run.conversation
        && let Some(reason) = resume::is_gone(
            conversation,
            run.agent,
            run.accounts,
            run.environment,
            talks,
        )
        .await
        && !run.start_anew(&reason)
    {
        let gone = StateChanged::new(TaskState::Preparing, Trigger::ConversationGone, reason)?;
        store.change_state(run.task.id, gone)?;
        return Ok(true);
    }
    Ok(false)
}

/// Moves the task `id` from Preparing to Running. Returns `false` if its project is stopped.
fn begin(store: &mut EventStore, id: TaskId) -> Result<bool, Error> {
    let ready = "the worktree is ready".to_owned();
    let ready = StateChanged::new(TaskState::Preparing, Trigger::PreparationSucceeded, ready)?;
    match store.change_state(id, ready) {
        Ok(_) => Ok(true),
        Err(Error::ProjectStopped { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Finds what the agent of `run` gets: the repositories that it can read besides its own, as they
/// are now, the whole text, if it gets one, its account, and what it must not do.
///
/// # Errors
///
/// Fails as [`reach::look`] and the `store` do, if the agent does not take its prompt, and if
/// `cancel` completes or the daemon stops during the look.
async fn find<'a>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &AgentRun<'a>,
    talks: bool,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Found<'a>, Error> {
    let (task, agent) = (run.task, run.agent);
    let (args, complete): (&[String], fn(&str) -> String) = if talks {
        // The settings can have changed while the task waited, and the prompt must not get lost.
        agent.check_interactive(run.prompt.is_some())?;
        (agent.interactive_args()?, str::to_owned)
    } else {
        (&agent.args, note::with_form)
    };
    let mut looked = Looked::default();
    if let Some(reach) = &task.reach {
        let nook = NookDir::new(run.hooks.dir());
        let starting = Starting {
            project: run.project,
            worktree: &task.worktree,
            agent,
            args,
            environment: run.environment,
        };
        let look = reach::look(&nook, reach, starting, LIMIT);
        looked = unless_stopped(supervisor, cancel.as_mut(), look).await?;
    }
    let Looked { repos, clones } = looked;
    let rules = store.history(task.id)?.forbidden();
    let (taken, account) = take_account(supervisor, run, cancel.as_mut()).await;
    let opened = async {
        let account = account?;
        if agent.kind.is_none_or(|kind| kind.hook().is_none()) {
            return Ok((account, None));
        }
        let home = account.as_ref().and_then(|account| account.home.clone());
        let made = guard(rules, run, talks, home, clones, LIMIT);
        let guard = unless_stopped(supervisor, cancel, made).await?;
        Ok((account, Some(guard)))
    };
    Ok(Found {
        args,
        prompt: run.text(&repos, complete),
        taken,
        opened: opened.await,
        repos,
    })
}

/// Records what was `found` for the agent of `run`, just before it starts.
///
/// # Errors
///
/// Fails as the `store` does, and if the agent cannot have its account or its guard. What it was
/// to get is recorded all the same.
fn record<'a>(
    store: &mut EventStore,
    run: &AgentRun<'_>,
    found: Found<'a>,
) -> Result<Given<'a>, Error> {
    let Found {
        args,
        prompt,
        repos,
        taken,
        opened,
    } = found;
    let id = run.task.id;
    if run.task.reach.is_some() {
        store.record_repos(id, repos.clone())?;
    }
    if let Some(prompt) = prompt.clone() {
        let prompted = AgentPrompted {
            agent: run.agent.name.clone(),
            prompt,
            anew_because: run.anew_because.clone(),
        };
        store.record_agent_prompt(id, prompted)?;
    }
    record_account(store, id, taken)?;
    let (account, guard) = opened?;
    Ok(Given {
        args,
        prompt,
        repos,
        account,
        guard,
    })
}

/// Records the account that was `taken` for the last run of the task `id`, if that is new.
fn record_account(
    store: &mut EventStore,
    id: TaskId,
    taken: Option<AccountTaken>,
) -> Result<(), Error> {
    if let Some(AccountTaken { account }) = taken
        && store.history(id)?.account() != account.as_ref()
    {
        store.record_account(id, account)?;
    }
    Ok(())
}

/// What `work` returns, unless `cancel` completes or the daemon stops first.
async fn unless_stopped<T>(
    supervisor: &Supervisor,
    cancel: Pin<&mut impl Future<Output = ()>>,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::select! {
        biased;
        () = cancel => Err(Error::Interrupted { step: STEP.to_owned() }),
        () = supervisor.stopping() => Err(Error::daemon_stopping()),
        done = work => done,
    }
}

/// Why the agent of `run` cannot go on in its conversation, if it ended because of that: it failed
/// by itself, before it said anything through `asking`. Or it did not start, because its account
/// was removed while the start waited for the end of that, or because a variable decides about the
/// login. `talks` says whether the user talks to it.
async fn lost(
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
    ended: &Result<Ended, Error>,
    talks: bool,
) -> Option<String> {
    let conversation = run.conversation?;
    let status = match ended {
        Ok(Ended {
            end: Ok(End::Exited(status)),
            // A process that is left matters more.
            stopped: Ok(()),
            ..
        }) => status,
        // Somebody who stopped the task wants no new conversation.
        Ok(_) | Err(Error::Interrupted { .. }) => return None,
        Err(_) => {
            let (accounts, environment) = (run.accounts, run.environment);
            let stopped = stopped_by_account(conversation, run.agent, accounts, environment, talks);
            return stopped.await;
        }
    };
    if status.success() || asking?.is_heard() {
        return None;
    }
    let (accounts, environment) = (run.accounts, run.environment);
    resume::was_lost(
        conversation,
        run.agent,
        accounts,
        environment,
        talks,
        run.logs,
    )
    .await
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

/// Whether the agent of `run`, which ended with `trigger`, shows no sign of work, if everything
/// is as it was: it failed, and told of no operation. Only for a kind that often cannot tell. If
/// another one was not heard, that alone says that it did not begin, see [`unheard`].
fn did_nothing(run: &AgentRun<'_>, trigger: Trigger) -> Option<Unused> {
    let hook = run.agent.kind?.hook()?;
    let shows_nothing = trigger != Trigger::AgentSucceeded && is_in_doubt(run.logs);
    (hook.is_often_silent && shows_nothing).then_some(Unused::DidNothing)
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
    let read = at_limit::in_record(run, asking).await;
    read.unwrap_or_else(|error| {
        tracing::warn!(task = %run.task.id, %error, "could not look for a limit");
        None
    })
}

/// The note that the agent of `run` left, which got `prompt`.
fn read_note(run: &AgentRun<'_>, prompt: Option<&str>) -> Option<AgentNote> {
    let path = task_log::agent_stdout(run.logs);
    note::read(&path, prompt.unwrap_or_default(), run.agent.kind).unwrap_or_else(|error| {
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
        // The user stopped the task before the agent started.
        Err(error @ Error::Interrupted { .. }) => (Trigger::Interrupted, describe(&error)),
        Err(error) => (Trigger::AgentFailed, describe(&error)),
    }
}

/// What went wrong, if the agent itself did it, so that another run of it may do better. An error
/// of Nook, a daemon that stops, and a `limit` of the plan say nothing about the agent, and while
/// a process of it is left, no other run may start.
fn failure(ended: &Result<Ended, Error>, limit: Option<ReachedLimit>) -> Option<Failure> {
    let ended = ended.as_ref().ok()?;
    if ended.daemon_stopping || limit.is_some() || ended.stopped.is_err() {
        return None;
    }
    match &ended.end {
        Ok(End::Exited(status)) if !status.success() => Some(Failure::Agent),
        Ok(End::TimedOut) => Some(Failure::Timeout),
        _ => None,
    }
}

/// Why the agent stopped, as far as Nook can go on by itself after it.
#[derive(Debug, Clone, Copy, Default)]
struct Cause {
    /// What it did wrong itself, see [`failure`].
    failure: Option<Failure>,
    /// The limit of its plan at which it stopped.
    limit: Option<ReachedLimit>,
    /// Whether Nook may resume the task once the `limit` is over.
    waits: bool,
    /// Whether its command ran, also if that could not be recorded.
    has_run: bool,
}

impl Cause {
    /// Why the agent stopped that `ended` like this, at `limit` if there is one. While a process of
    /// it is left, no other run may start.
    fn of(ended: &Result<Ended, Error>, limit: Option<ReachedLimit>) -> Self {
        let is_over = ended.as_ref().is_ok_and(|ended| ended.stopped.is_ok());
        Self {
            failure: failure(ended, limit),
            limit,
            waits: limit.is_some() && is_over,
            has_run: ended.is_ok(),
        }
    }
}

/// Moves the Running task `id` on, whose agent stopped because of `cause`. `unused` says why
/// nothing came of what the agent was told, if that is so.
fn finish(
    store: &mut EventStore,
    id: TaskId,
    trigger: Trigger,
    reason: String,
    cause: Cause,
    unused: Option<Unused>,
) -> Result<Task, Error> {
    tracing::info!(task = %id, %trigger, reason, "the agent ended");
    let mut change = end(trigger, reason, cause)?.with_unused(unused);
    if !cause.has_run {
        change = store.end_of_start(id, change)?;
    }
    store.change_state(id, change)
}

/// The change of a Running task whose agent ended as for [`finish`].
fn end(trigger: Trigger, reason: String, cause: Cause) -> Result<StateChanged, Error> {
    let change = StateChanged::new(TaskState::Running, trigger, reason)?;
    let change = change.with_usage_limit(cause.limit);
    Ok(change
        .with_failure(cause.failure)
        .waiting_for_limit(cause.waits))
}

/// Takes the account with which the agent of `run` works: that of its conversation, or the one
/// that the user has chosen for a new one. An agent without a kind gets one too if its command is
/// known, or it would use the login that the user has just switched away from.
///
/// This waits while the account is being removed. The first value is what is to be recorded about
/// the account, also if the agent cannot have it.
///
/// # Errors
///
/// The second value is an error as from [`Accounts::begin`], and if `cancel` completes or the daemon
/// stops during the wait.
async fn take_account(
    supervisor: &Supervisor,
    run: &AgentRun<'_>,
    cancel: impl Future<Output = ()>,
) -> (Option<AccountTaken>, Result<Option<InUse>, Error>) {
    let kind = run.agent.probable_kind();
    let Some(kind) = kind.filter(|kind| kind.login().is_some()) else {
        return (None, Ok(None));
    };
    let wanted = run.conversation.map_or(Wanted::Chosen, Wanted::Of);
    let account = tokio::select! {
        // A start that need not wait looks at nothing else.
        biased;
        account = run.accounts.begin(kind, wanted, run.environment) => account,
        () = cancel => Err(Error::Interrupted { step: STEP.to_owned() }),
        () = supervisor.stopping() => Err(Error::daemon_stopping()),
    };
    let used = match &account {
        Ok(account) => Some(account.used.clone()),
        // The run then says which account it needed, if that is known.
        Err(_) => run.accounts.needed(kind, wanted).map(Some),
    };
    let taken = used.map(|account| AccountTaken { account });
    (taken, account.map(Some))
}

/// The agent with the arguments of `given`, in which its text replaces `{prompt}`, and with what the
/// adapter of its kind adds, such as to read the repositories of `given`. That is recorded. An
/// agent without a kind gets nothing else.
///
/// An agent whose kind says what it does can do so as long as the caller keeps the [`Asking`].
async fn to_start<'h, 'a>(
    store: &mut EventStore,
    run: &AgentRun<'a>,
    given: Given<'_>,
    host: Option<&'h mut Host>,
) -> Result<ToStart<'h, 'a>, Error> {
    let Given {
        args,
        prompt,
        repos,
        account,
        guard,
    } = given;
    let new = operation::new_uuid()
        .map_err(|error| Error::failed("could not make an ID for the conversation", error))?;
    let environment = match &account {
        Some(account) => run.environment.with_overrides(&account.variables),
        None => run.environment.clone(),
    };
    let conversation = match run.conversation {
        Some(conversation) => nook_agent::Conversation::Resumed(&conversation.session),
        None => nook_agent::Conversation::New(&new),
    };
    // Their paths are UTF-8, or they would be missing.
    let reads: Vec<_> = repos.dirs().filter_map(Path::to_str).collect();
    let mut start = match run.agent.kind {
        Some(kind) => {
            kind.start(&StartContext {
                args,
                sandbox: run.agent.sandbox.as_ref(),
                environment: environment.variables(),
                temporary: environment.temporary().map(|dir| Temporary {
                    dir,
                    mark: task_dir::MARK,
                }),
                worktree: &run.task.worktree,
                reads: &reads,
                files: &task_log::agent_files(run.logs),
                nook: run.hooks.program()?,
                conversation,
                // In a conversation, the agent ends its turn after each answer.
                before_end: (run.during.is_some() && host.is_none())
                    .then_some(during::ANSWER_LIMIT),
            })
        }
        .map_err(|reason| Error::other(format!("the agent cannot start: {reason}")))?,
        None => Start::unchanged(args),
    };
    let mut asking = if let Some(guard) = guard {
        let (refs, watch) = (run.refs.clone(), run.watch.clone());
        let asking = { run.hooks }.begin(run.project, run.task, run.logs, guard, refs, watch)?;
        Some(asking)
    } else {
        None
    };
    if let Some(asking) = &mut asking {
        start.env.extend(asking.variables());
        asking.if_unheard = start.if_unheard.take();
        asking.printed = start.printed.take();
        if let Some(conversation) = run.conversation {
            asking.mark = resume::mark(conversation).await;
        }
    }
    if let Some(session) = start.session.take() {
        let known = SessionReported {
            session,
            transcript: { run.conversation }.and_then(|it| it.transcript.clone()),
        };
        store.record_session(run.task.id, known.clone())?;
        if let Some(asking) = &asking {
            asking.starts_in(known);
        }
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
            .filter_map(|arg| match (arg, prompt.as_deref()) {
                (Arg::Nook(arg), _) => Some(arg),
                (Arg::User(arg), Some(prompt)) => Some(arg.replace(PROMPT, prompt)),
                (Arg::User(arg), None) => (!arg.contains(PROMPT)).then_some(arg),
            }),
    );
    let environment = environment.with_overrides(&start.env);
    let mut command = run
        .surroundings(&environment)
        .apply(command, "agent", host)?;
    command.is_agent = true;
    command.account = account;
    Ok(ToStart {
        command,
        asking,
        prompt,
    })
}

/// What the agent of `run` must not do, by `rules`. `talks` says whether the user talks to it, and
/// `home` is that of its account. It only reads the `clones`.
///
/// # Errors
///
/// Fails as [`Guard::new`] does, and if it takes longer than `limit`: the settings of the user can be
/// behind a link to a disk that does not answer.
async fn guard(
    rules: Rules,
    run: &AgentRun<'_>,
    talks: bool,
    home: Option<Home>,
    clones: Vec<(PathBuf, FileId)>,
    limit: Duration,
) -> Result<Guard, Error> {
    let nook = run.hooks.dir().to_owned();
    let (worktree, environment) = (run.task.worktree.clone(), run.environment.clone());
    let made = spawn_blocking(move || {
        let mut guard = Guard::new(rules, &nook, &worktree, &environment, talks)?;
        if let Some(home) = home {
            guard.open(&home);
        }
        guard.close(clones);
        Ok(guard)
    });
    match timeout(limit, made).await {
        Ok(made) => made.expect("asking Git does not panic"),
        Err(_) => Err(Error::other(format!(
            "it took longer than {limit:?} to look at the settings of Git and at the directories \
             that the agent must not change; is one of them on a disk that does not answer?"
        ))),
    }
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
        // Nobody else stops an agent whose limit is known, see `at_limit`. The next run reads this,
        // and has to know that its commands are gone.
        Ok(End::Interrupted) if limit.is_some() => (
            Trigger::AgentFailed,
            "usage limit; nook stopped the agent and what it still ran".to_owned(),
        ),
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
    use std::cell::Cell;
    use std::fs;
    use std::future::{pending, ready};
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::PathBuf;
    use std::pin::pin;
    use std::process::ExitStatus;
    use std::time::Duration;

    use nook_agent::Kind;
    use nook_shell::Rules;
    use nook_test_support::{FakeAgent, OTHER_AGENT, SilentFile, Step, TempHome, TestRepo};
    use tokio::sync::Notify;
    use tokio::time::timeout;

    use super::{
        AgentRun, Cause, LOOK, Left, Ran, Ready, converse, failure, get_ready, guard, leave,
        record_account, take_account,
    };
    use crate::Error;
    use crate::account::{AccountId, Accounts};
    use crate::activity::Watch;
    use crate::config::{Agent, ConfigFile, Failure};
    use crate::environment::Environment;
    use crate::event::{
        AccountUsed, AgentPrompted, Event, ProcessGroupStarted, RefChange, RefsChanged,
        StateChanged, TaskCreated,
    };
    use crate::note::FORM;
    use crate::operation::{Hooks, RefWatch, log};
    use crate::reach::Reach;
    use crate::reach::event::samples::sample_reach;
    use crate::recovery::kept::StopOf;
    use crate::resume::Conversation;
    use crate::step::{End, Ended};
    use crate::stop::StoppedBy;
    use crate::store::fixture::{Fixture, created};
    use crate::store::{EventStore, Stores};
    use crate::supervisor::Supervisor;
    use crate::task::event::samples::sample_limit;
    use crate::task::{Task, TaskId, TaskState};
    use crate::terminal::{Host, channel};
    use crate::transition::Trigger;

    /// How long something may take on a slow computer.
    const DEADLINE: Duration = Duration::from_secs(60);

    /// Runs the agent of `run` as a task does, on the terminal of `host` if there is one, until
    /// `cancel` completes. It left what `left` says, and `unchanged` is as for [`converse`].
    async fn work(
        (supervisor, store): (&Supervisor, &mut EventStore),
        mut run: AgentRun<'_>,
        mut host: Option<Host>,
        cancel: impl Future<Output = ()>,
        left: Left,
        unchanged: Option<Trigger>,
    ) -> Result<Task, Error> {
        let mut cancel = pin!(cancel);
        let talks = host.is_some();
        let works = async {
            loop {
                let look = || ready(Ok(()));
                let ready_to = get_ready(supervisor, store, &mut run, talks, cancel.as_mut(), look);
                let Some((given, ())) = ready_to.await? else {
                    return store.task(run.task.id);
                };
                let (to_start, unchanged) = (
                    Ready {
                        run: run.clone(),
                        given,
                    },
                    ready(unchanged),
                );
                if let Some(host) = host.take() {
                    let (cancel, left) = (cancel.as_mut(), ready(left));
                    let ended =
                        converse(supervisor, store, to_start, host, cancel, left, unchanged);
                    return ended.await;
                }
                let ran = super::run(
                    supervisor,
                    store,
                    to_start,
                    cancel.as_mut(),
                    ready(matches!(left, Left::Changes)),
                    unchanged,
                    ready(Ok(RefsChanged::default())),
                );
                match ran.await? {
                    Ran::Over { task, .. } => return Ok(*task),
                    Ran::Anew(reason) => assert!(run.start_anew(&reason)),
                }
            }
        };
        timeout(DEADLINE, works).await.expect("the agent ends")
    }

    /// The task after a conversation with an agent of this `kind` that runs no hook, and what no
    /// agent got then. The task was created with `prompt`, and `left` and `unchanged` are as for
    /// [`converse`].
    async fn talks(
        kind: Option<Kind>,
        interactive_args: &[&str],
        prompt: Option<&str>,
        left: Left,
        unchanged: Option<Trigger>,
    ) -> (Task, Vec<String>) {
        talks_with(None, kind, interactive_args, prompt, left, unchanged).await
    }

    /// The same about a task with this `reach`.
    async fn talks_with(
        reach: Option<Reach>,
        kind: Option<Kind>,
        interactive_args: &[&str],
        prompt: Option<&str>,
        left: Left,
        unchanged: Option<Trigger>,
    ) -> (Task, Vec<String>) {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let mut store = fixture.open();
        let repo = TestRepo::init(home.path().join("repo"));
        let created = TaskCreated {
            worktree: repo.path().to_owned(),
            interactive: true,
            prompt: prompt.map(str::to_owned),
            reach,
            ..created("nook/1")
        };
        let task = store.create_task(|_| created).unwrap();
        let script = FakeAgent::new().write_to(home.path());
        let args = interactive_args.iter().map(|arg| (*arg).to_owned());
        let agent = Agent {
            name: "fake".to_owned(),
            kind,
            prompt: "{task}".to_owned(),
            command: script.path().display().to_string(),
            args: Vec::new(),
            interactive_args: Some(args.collect()),
            sandbox: None,
            timeout: Duration::from_secs(60),
            file: ConfigFile::Project,
        };
        let (host, _terminal) = channel();
        let run = AgentRun {
            task: &task,
            project: &fixture.project,
            agent: &agent,
            prompt,
            conversation: None,
            if_gone: None,
            anew_because: None,
            environment: &Environment::from_iter([("PATH", "/usr/bin:/bin")]),
            logs: &fixture.nook.task_logs(&fixture.project, task.id),
            hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
            refs: &RefWatch::default(),
            watch: &host.watch.clone(),
            accounts: &fixture.accounts(),
            during: None,
            look: LOOK,
        };
        let with = (&Supervisor::new(), &mut store);
        let ended = work(with, run, Some(host), pending(), left, unchanged);
        let ended = ended.await.unwrap();
        let history = store.history(ended.id).unwrap();
        (ended, history.undelivered.prompts().to_vec())
    }

    #[tokio::test]
    async fn a_conversation_that_changed_nothing_is_verified_if_the_agent_was_not_heard() {
        for (kind, state) in [
            (None, TaskState::Passed),
            (Some(Kind::new(&OTHER_AGENT)), TaskState::Verifying),
        ] {
            let unchanged = Some(Trigger::NothingChanged);
            let (task, _) = talks(kind, &[], None, Left::Changes, unchanged).await;
            assert_eq!(task.state, state);
        }
    }

    #[tokio::test]
    async fn an_agent_that_would_not_get_its_prompt_does_not_start_and_the_prompt_stays() {
        let (task, left) = talks(None, &["{prompt}"], Some("a"), Left::Changes, None).await;
        assert_eq!((task.state, left), (TaskState::Verifying, Vec::new()));

        let (task, left) = talks(None, &["chat"], Some("a"), Left::Changes, None).await;
        assert_eq!((task.state, left), (TaskState::Error, vec!["a".to_owned()]));
        assert!(
            task.reason.contains("does not get a prompt"),
            "{}",
            task.reason
        );
    }

    #[tokio::test]
    async fn a_task_that_cannot_go_back_also_says_why_its_agent_did_not_start() {
        for (args, starts) in [(["{prompt}"], true), (["chat"], false)] {
            let stuck = Left::Back(Box::new(Err(Error::other("stuck"))));
            let (task, _) = talks(None, &args, Some("a"), stuck, None).await;
            assert_eq!(task.state, TaskState::Error);
            assert_eq!(task.reason == "stuck", starts, "{}", task.reason);
            let says = task.reason.starts_with("stuck; its agent did not start: ");
            assert_eq!(says, !starts, "{}", task.reason);
        }
    }

    #[tokio::test]
    async fn a_conversation_goes_back_if_nook_could_not_look_at_the_other_projects() {
        let passed = StateChanged::new(
            TaskState::Verifying,
            Trigger::ChecksPassed,
            "every check passed".to_owned(),
        );
        let back = Left::Back(Box::new(passed));
        // An agent without a kind cannot be given one, which is seen while the task is Running.
        let reach = Some(sample_reach());
        let ends = talks_with(reach, None, &["{prompt}"], Some("a"), back, None);
        let (task, _) = ends.await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let says = "every check passed; in the last run, its agent did not start: ";
        assert!(task.reason.starts_with(says), "{}", task.reason);
    }

    /// What no agent got after one of this `kind`, which was told "a" and did these `steps`. It
    /// left everything as it was if `untouched`. The user talks to it if `talks`.
    async fn left_after(
        kind: Option<Kind>,
        steps: &[Step],
        untouched: bool,
        talks: bool,
    ) -> Vec<String> {
        left_after_start(kind, steps, untouched, talks, true).await
    }

    /// Like [`left_after`], but the command of the agent is missing unless it `is_there`.
    async fn left_after_start(
        kind: Option<Kind>,
        steps: &[Step],
        untouched: bool,
        talks: bool,
        is_there: bool,
    ) -> Vec<String> {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let mut store = fixture.open();
        let repo = TestRepo::init(home.path().join("repo"));
        let created = TaskCreated {
            worktree: repo.path().to_owned(),
            interactive: talks,
            prompt: Some("a".to_owned()),
            ..created("nook/1")
        };
        let task = store.create_task(|_| created).unwrap();
        let logs = fixture.nook.task_logs(&fixture.project, task.id);
        let tells = |step: &Step| match step {
            Step::Write { path, contents } if path == "operations" => Step::Write {
                path: log::path(&logs).display().to_string(),
                contents: contents.clone(),
            },
            step => step.clone(),
        };
        let script = { steps.iter().map(tells) }.fold(FakeAgent::new(), FakeAgent::step);
        let script = script.write_to(home.path());
        if !is_there {
            fs::remove_file(script.path()).unwrap();
        }
        let agent = Agent {
            name: "fake".to_owned(),
            kind,
            prompt: "{task}".to_owned(),
            command: script.path().display().to_string(),
            args: vec!["{prompt}".to_owned()],
            interactive_args: Some(vec!["{prompt}".to_owned()]),
            sandbox: None,
            timeout: Duration::from_secs(60),
            file: ConfigFile::Project,
        };
        let (host, _terminal) = channel();
        let run = AgentRun {
            task: &task,
            project: &fixture.project,
            agent: &agent,
            prompt: Some("a"),
            if_gone: None,
            anew_because: None,
            conversation: None,
            environment: &Environment::from_iter([("PATH", "/usr/bin:/bin")]),
            logs: &logs,
            hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
            refs: &RefWatch::default(),
            watch: &host.watch.clone(),
            accounts: &fixture.accounts(),
            during: None,
            look: LOOK,
        };
        let left = if untouched {
            Left::NothingKnown
        } else {
            Left::Changes
        };
        let with = (&Supervisor::new(), &mut store);
        let ended = work(with, run, talks.then_some(host), pending(), left, None).await;
        let history = store.history(ended.unwrap().id).unwrap();
        history.undelivered.prompts().to_vec()
    }

    #[tokio::test]
    async fn an_agent_that_failed_without_a_sign_of_work_did_not_get_the_prompt() {
        let silent = Some(Kind::new(&OTHER_AGENT));
        let fails = || vec![Step::Exit(1)];
        let tells = Step::Write {
            path: "operations".to_owned(),
            contents: "{}\n".to_owned(),
        };
        for (kind, steps, untouched, is_left) in [
            (silent, fails(), true, true),
            (silent, fails(), false, false),
            (silent, vec![Step::Exit(0)], true, false),
            (silent, vec![tells, Step::Exit(1)], true, false),
            // Nobody knows more about it.
            (None, fails(), true, false),
        ] {
            for talks in [false, true] {
                let left = left_after(kind, &steps, untouched, talks).await;
                let expected: &[&str] = if is_left { &["a"] } else { &[] };
                assert_eq!(left, expected, "{kind:?} {steps:?} {untouched} {talks}");
            }
        }
    }

    #[tokio::test]
    async fn an_agent_whose_command_is_missing_did_not_get_the_prompt() {
        for kind in [None, Some(Kind::new(&OTHER_AGENT))] {
            for (talks, untouched) in [(false, false), (true, false), (true, true)] {
                let left = left_after_start(kind, &[], untouched, talks, false).await;
                assert_eq!(left, ["a"], "{kind:?} {talks} {untouched}");
            }
        }
    }

    #[tokio::test]
    async fn an_agent_that_left_a_note_got_the_prompt_also_if_it_failed() {
        let note = "<nook-note>\nlook\n</nook-note>\n";
        let steps = [Step::Stdout(note.to_owned()), Step::Exit(1)];
        let kind = Some(Kind::new(&OTHER_AGENT));
        let nothing: [String; 0] = [];
        assert_eq!(left_after(kind, &steps, true, false).await, nothing);
    }

    #[tokio::test]
    async fn an_agent_whose_command_is_known_gets_the_chosen_account_also_without_a_kind() {
        let fixture = Fixture::new();
        let id = AccountId::try_from("0000000a".to_owned()).unwrap();
        fs::create_dir_all(fixture.nook.account_home(id)).unwrap();
        let accounts = "[chosen]\nclaude-code = \"0000000a\"\n\
                        [[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
        fs::write(fixture.nook.accounts_file(), accounts).unwrap();
        let claude: Option<Kind> = Some("claude-code".parse().unwrap());
        let mut store = fixture.open();
        let (host, _terminal) = channel();
        for (nr, (kind, command, takes, records)) in [
            (None, "claude", true, true),
            (claude, "wrapper", true, true),
            // Nobody knows what it is.
            (None, "wrapper", false, false),
            // Its kind has only the login that it finds by itself.
            (Some("codex".parse().unwrap()), "codex", true, false),
        ]
        .into_iter()
        .enumerate()
        {
            let created = created(&format!("nook/{nr}"));
            let task = store.create_task(|_| created).unwrap();
            let agent = Agent {
                name: "fake".to_owned(),
                kind,
                prompt: "{task}".to_owned(),
                command: command.to_owned(),
                args: Vec::new(),
                interactive_args: None,
                sandbox: None,
                timeout: Duration::from_secs(60),
                file: ConfigFile::Project,
            };
            let run = AgentRun {
                task: &task,
                project: &fixture.project,
                agent: &agent,
                prompt: None,
                conversation: None,
                if_gone: None,
                anew_because: None,
                environment: &Environment::default(),
                logs: &fixture.nook.task_logs(&fixture.project, task.id),
                hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
                refs: &RefWatch::default(),
                watch: &host.watch.clone(),
                accounts: &fixture.accounts(),
                during: None,
                look: LOOK,
            };
            let before = store.events(task.id).unwrap().len();

            // The second time, there is nothing new to record.
            for _ in 0..2 {
                let supervisor = Supervisor::new();
                let (taken, account) = take_account(&supervisor, &run, pending()).await;
                record_account(&mut store, task.id, taken).unwrap();
                assert_eq!(account.unwrap().is_some(), takes, "{kind:?} {command}");
            }

            let recorded = store.events(task.id).unwrap().len() - before;
            assert_eq!(recorded, usize::from(records), "{kind:?} {command}");
            let history = store.history(task.id).unwrap();
            let name = history.account().map(|account| account.name.as_str());
            assert_eq!(name, records.then_some("work"), "{kind:?} {command}");
        }
    }

    #[tokio::test]
    async fn a_run_whose_agent_cannot_start_names_the_account_that_it_needed() {
        let fixture = Fixture::new();
        let claude: Kind = "claude-code".parse().unwrap();
        let account = AccountUsed {
            id: "0000000b".to_owned().try_into().unwrap(),
            name: "gone".parse().unwrap(),
        };
        let conversation = Conversation {
            agent: "fake".to_owned(),
            kind: Some(claude),
            session: SESSION.to_owned(),
            transcript: None,
            account: Some(account),
        };
        // The account has no home, and that of the conversation is not there at all.
        let file = "[chosen]\nclaude-code = \"0000000a\"\n\
                    [[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
        let mut store = fixture.open();
        let (host, _terminal) = channel();
        let agent = Agent {
            name: "fake".to_owned(),
            kind: Some(claude),
            prompt: "{task}".to_owned(),
            command: "claude".to_owned(),
            args: Vec::new(),
            interactive_args: None,
            sandbox: None,
            timeout: Duration::from_secs(60),
            file: ConfigFile::Project,
        };
        for (nr, (conversation, file, expected)) in [
            (None, file, Some("work")),
            (Some(&conversation), file, Some("gone")),
            // Nobody knows which one was chosen.
            (None, "account = 7", None),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(fixture.nook.accounts_file(), file).unwrap();
            let created = created(&format!("nook/{nr}"));
            let task = store.create_task(|_| created).unwrap();
            let run = AgentRun {
                task: &task,
                project: &fixture.project,
                agent: &agent,
                prompt: None,
                conversation,
                if_gone: None,
                anew_because: None,
                environment: &Environment::default(),
                logs: &fixture.nook.task_logs(&fixture.project, task.id),
                hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
                refs: &RefWatch::default(),
                watch: &host.watch.clone(),
                accounts: &fixture.accounts(),
                during: None,
                look: LOOK,
            };

            let supervisor = Supervisor::new();
            let (taken, account) = take_account(&supervisor, &run, pending()).await;
            record_account(&mut store, task.id, taken).unwrap();
            account.unwrap_err();

            let history = store.history(task.id).unwrap();
            let name = history.account().map(|account| account.name.as_str());
            assert_eq!(name, expected);
        }
    }

    /// What happens while an agent waits because its account is being removed.
    #[derive(Debug, Clone, Copy)]
    enum Meanwhile {
        Stays,
        Goes,
        UserStops,
        DaemonStops,
        /// The account stays, but the project is stopped by then. A person starts it again once the
        /// task waits for that.
        ProjectStops,
        /// The account is there, but a variable decides about the login.
        IsOverridden,
    }

    /// Waits until `is_so`, or until the run of the task `is_over`, which the test then notices.
    async fn until(is_over: &Cell<bool>, is_so: impl Fn() -> bool) {
        let waited = async {
            while !is_so() && !is_over.get() {
                tokio::task::yield_now().await;
            }
        };
        timeout(DEADLINE, waited).await.expect("it is so in time");
    }

    /// An agent that gets its prompt, whether the user talks to it or not.
    fn that_is_told(kind: Option<Kind>, command: String) -> Agent {
        Agent {
            name: "fake".to_owned(),
            kind,
            prompt: "{task}".to_owned(),
            command,
            args: vec!["{prompt}".to_owned()],
            interactive_args: Some(vec!["{prompt}".to_owned()]),
            sandbox: None,
            timeout: Duration::from_secs(60),
            file: ConfigFile::Project,
        }
    }

    /// The task whose agent was told "go on" in a conversation of an account that is being
    /// removed, after what happens `meanwhile`, and the texts that were for an agent. The agent
    /// exits with code 0, and gets the text `if_gone` in a new conversation. The user talks to it
    /// if there is a `left`, which is as for [`converse`].
    async fn waits(
        meanwhile: Meanwhile,
        if_gone: Option<&str>,
        left: Option<Left>,
    ) -> (Task, Vec<String>) {
        let talks = left.is_some();
        let is_overridden = matches!(meanwhile, Meanwhile::IsOverridden);
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let stores = Stores::new(fixture.nook.clone());
        let mut store = stores.open(&fixture.project).unwrap();
        let repo = TestRepo::init(home.path().join("repo"));
        let record = repo.path().join("record");
        fs::write(&record, SAID).unwrap();
        let kind: Option<Kind> = Some("claude-code".parse().unwrap());
        let id = AccountId::try_from("0000000a".to_owned()).unwrap();
        fs::create_dir_all(fixture.nook.account_home(id)).unwrap();
        let there = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
        let file = fixture.nook.accounts_file();
        let removing = format!("{there}unfinished = \"removing\"\n");
        fs::write(&file, if is_overridden { there } else { &removing }).unwrap();
        let accounts = fixture.accounts();
        let mut removal = Some(accounts.unfinished());
        let key = if is_overridden { "key" } else { "" };
        let variables = [("PATH", "/usr/bin:/bin"), ("ANTHROPIC_API_KEY", key)];
        let created = TaskCreated {
            worktree: repo.path().to_owned(),
            interactive: talks,
            ..created("nook/1")
        };
        let task = store.create_task(|_| created).unwrap();
        let script = FakeAgent::new().step(Step::Exit(0)).write_to(home.path());
        let agent = that_is_told(kind, script.path().display().to_string());
        let conversation = Conversation {
            agent: agent.name.clone(),
            kind,
            session: SESSION.to_owned(),
            transcript: Some(record),
            account: Some(AccountUsed {
                id,
                name: "work".parse().unwrap(),
            }),
        };
        let (host, _terminal) = channel();
        let run = AgentRun {
            task: &task,
            project: &fixture.project,
            agent: &agent,
            prompt: Some("go on"),
            conversation: Some(&conversation),
            if_gone,
            anew_because: None,
            environment: &Environment::from_iter(variables),
            logs: &fixture.nook.task_logs(&fixture.project, task.id),
            hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
            refs: &RefWatch::default(),
            watch: &host.watch.clone(),
            accounts: &accounts,
            during: None,
            look: LOOK,
        };
        let (supervisor, stops, is_over) = (Supervisor::new(), Notify::new(), Cell::new(false));
        // The task rests while it waits for a start of the project.
        let _works = supervisor.room().work();
        let runs = async {
            let (with, host) = ((&supervisor, &mut store), talks.then_some(host));
            let left = left.unwrap_or(Left::Changes);
            let ended = work(with, run, host, stops.notified(), left, None).await;
            is_over.set(true);
            ended
        };
        let happens = async {
            let mut other = stores.open(&fixture.project).unwrap();
            until(&is_over, || accounts.followers() > 0).await;
            match meanwhile {
                Meanwhile::Stays => fs::write(&file, there).unwrap(),
                Meanwhile::Goes => fs::write(&file, "").unwrap(),
                Meanwhile::UserStops => {
                    // Also if the account is gone by then, the stop is the reason.
                    fs::write(&file, "").unwrap();
                    stops.notify_one();
                }
                Meanwhile::DaemonStops => supervisor.shutdown().await.unwrap(),
                Meanwhile::ProjectStops => {
                    other.stop_project(StoppedBy::User, None).unwrap();
                    fs::write(&file, there).unwrap();
                    removal.take();
                    until(&is_over, || !supervisor.room().is_at_work()).await;
                    other.start_project().unwrap();
                }
                Meanwhile::IsOverridden => {}
            }
            // After a stop, the removal goes on, so nothing else ends the wait.
            let goes_on = matches!(meanwhile, Meanwhile::UserStops | Meanwhile::DaemonStops);
            goes_on.then_some(removal)
        };
        let (ended, _removal) = tokio::join!(runs, happens);
        // An agent that failed can be retried by Nook, but not one that the user stopped.
        let is_stopped = matches!(meanwhile, Meanwhile::UserStops);
        assert_eq!(was_interrupted(&store, task.id), is_stopped);
        (ended.unwrap(), texts_of(&store, task.id))
    }

    /// Whether the user stopped the last run of the task `id`.
    fn was_interrupted(store: &EventStore, id: TaskId) -> bool {
        let events = store.events(id).unwrap().into_iter().rev();
        let mut changes = events.filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change.interrupted),
            _ => None,
        });
        changes.next().unwrap()
    }

    /// The texts that were for an agent of the task `id`.
    fn texts_of(store: &EventStore, id: TaskId) -> Vec<String> {
        let events = store.events(id).unwrap().into_iter();
        let texts = events.filter_map(|recorded| match recorded.event {
            Event::AgentPrompted(prompted) => Some(prompted.prompt),
            _ => None,
        });
        texts.collect()
    }

    #[tokio::test]
    async fn an_agent_whose_account_is_being_removed_waits_for_the_end_of_that() {
        let gone = "its last conversation began in the account \"work\", which was removed; retry \
                    the task in a new conversation?";
        for (meanwhile, state, reason) in [
            (
                Meanwhile::Stays,
                TaskState::Verifying,
                "the agent exited with code 0",
            ),
            (Meanwhile::Goes, TaskState::Failed, gone),
            (
                Meanwhile::UserStops,
                TaskState::Error,
                "the agent was interrupted by the user",
            ),
            (
                Meanwhile::DaemonStops,
                TaskState::Error,
                "the daemon is stopping and accepts no new processes",
            ),
        ] {
            for talks in [false, true] {
                let left = talks.then_some(Left::Changes);
                let (task, texts) = waits(meanwhile, None, left).await;
                assert_eq!(task.reason, reason, "{meanwhile:?} {talks}");
                assert_eq!(task.state, state, "{meanwhile:?} {talks}");
                assert_eq!(texts.len(), 1, "{texts:?}");
            }
        }
        // Only the start after that counts.
        for talks in [false, true] {
            let (task, texts) = waits(
                Meanwhile::ProjectStops,
                None,
                talks.then_some(Left::Changes),
            )
            .await;
            assert_eq!(task.state, TaskState::Verifying, "{}", task.reason);
            assert_eq!(texts.len(), 1, "{texts:?}");
        }
        // Without the user, it begins again, but not after somebody stopped it.
        for (meanwhile, state, count) in [
            (Meanwhile::Goes, TaskState::Verifying, 2),
            (Meanwhile::UserStops, TaskState::Error, 1),
        ] {
            let (task, texts) = waits(meanwhile, Some("anew"), None).await;
            assert_eq!(task.state, state, "{}", task.reason);
            assert_eq!(texts.len(), count, "{texts:?}");
        }
    }

    /// Also if the user talks to the agent, and whether or not the task could go back to what it
    /// was: only a Failed one keeps its verdict and says what to do.
    #[tokio::test]
    async fn a_variable_in_the_way_of_a_conversation_is_named_with_both_ways_to_go_on() {
        let says = "it needs the account \"work\", but ANTHROPIC_API_KEY in its environment decides \
                    about the login; the conversation is still there: remove the variable and \
                    resume the task again, or retry it in a new conversation";
        let stop = "as before".to_owned();
        let stop = StateChanged::new(TaskState::Verifying, Trigger::SignalsFound, stop).unwrap();
        let back = Left::Back(Box::new(Ok(stop)));
        for left in [None, Some(Left::NothingKnown), Some(back)] {
            let what = format!("{left:?}");
            let (task, texts) = waits(Meanwhile::IsOverridden, None, left).await;
            assert_eq!(task.state, TaskState::Failed, "{what}");
            assert_eq!((task.reason.as_str(), texts.len()), (says, 0), "{what}");
        }
        // Without the user, it begins again if they said so.
        let (task, texts) = waits(Meanwhile::IsOverridden, Some("anew"), None).await;
        assert_eq!((task.state, texts.len()), (TaskState::Verifying, 1));
    }

    const SESSION: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

    /// A record in which something was said.
    const SAID: &str = "{\"type\":\"user\"}\n";

    /// The state and the reason of a task whose agent was to go on in a conversation and did
    /// these `steps` instead, without a word to Nook. They run in the directory of the record,
    /// which has the text `before` if there is one. The user talks to the agent if `talks`.
    async fn goes_on(steps: &[Step], before: Option<&str>, talks: bool) -> (TaskState, String) {
        let (task, _) = goes_on_or(None, steps, before, talks, None).await;
        (task.state, task.reason)
    }

    /// Like [`goes_on`], with a text for the agent `if_gone`, and with the `reach` of the task.
    /// Returns the task and the texts that its agent got.
    async fn goes_on_or(
        if_gone: Option<&str>,
        steps: &[Step],
        before: Option<&str>,
        talks: bool,
        reach: Option<Reach>,
    ) -> (Task, Vec<String>) {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let mut store = fixture.open();
        let repo = TestRepo::init(home.path().join("repo"));
        let record = repo.path().join("record");
        if let Some(before) = before {
            fs::write(&record, before).unwrap();
        }
        let created = TaskCreated {
            worktree: repo.path().to_owned(),
            interactive: talks,
            reach,
            ..created("nook/1")
        };
        let task = store.create_task(|_| created).unwrap();
        let script = steps
            .iter()
            .cloned()
            .fold(FakeAgent::new(), FakeAgent::step);
        let script = script.write_to(home.path());
        let kind = Some("claude-code".parse().unwrap());
        let agent = Agent {
            name: "fake".to_owned(),
            kind,
            prompt: "{task}".to_owned(),
            command: script.path().display().to_string(),
            args: Vec::new(),
            interactive_args: Some(vec!["{prompt}".to_owned()]),
            sandbox: None,
            timeout: Duration::from_secs(60),
            file: ConfigFile::Project,
        };
        let conversation = Conversation {
            agent: agent.name.clone(),
            kind,
            session: SESSION.to_owned(),
            transcript: Some(record),
            account: None,
        };
        let (host, _terminal) = channel();
        let run = AgentRun {
            task: &task,
            project: &fixture.project,
            agent: &agent,
            prompt: if_gone.map(|_| "go on"),
            conversation: Some(&conversation),
            if_gone,
            anew_because: None,
            environment: &Environment::from_iter([("PATH", "/usr/bin:/bin")]),
            logs: &fixture.nook.task_logs(&fixture.project, task.id),
            hooks: &Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
            refs: &RefWatch::default(),
            watch: &host.watch.clone(),
            accounts: &fixture.accounts(),
            during: None,
            look: LOOK,
        };
        let (with, host) = ((&Supervisor::new(), &mut store), talks.then_some(host));
        let task = work(with, run, host, pending(), Left::Changes, None).await;
        let task = task.unwrap();
        let texts = texts_of(&store, task.id);
        (task, texts)
    }

    #[tokio::test]
    async fn an_agent_with_another_text_starts_a_new_conversation_if_the_last_one_is_gone() {
        let unknown = format!("No conversation found with session ID: {SESSION}\n");
        let fails = [Step::Stderr(unknown), Step::Exit(1)];
        let exits = "the agent exited with code 1";
        for (steps, before, texts, failure, reason) in [
            // It is found out before the start, and by the agent.
            (&[Step::Exit(1)][..], None, &["anew"][..], true, exits),
            (&fails, Some(SAID), &["go on", "anew"], true, exits),
            (&[Step::Exit(1)], Some(SAID), &["go on"], true, exits),
            (
                &[Step::Exit(0)],
                Some(SAID),
                &["go on"],
                false,
                "the agent exited with code 0",
            ),
        ] {
            let goes = goes_on_or(Some("anew"), steps, before, false, None);
            let (task, prompts) = goes.await;

            assert_eq!(task.reason, reason, "{steps:?}");
            let state = if failure {
                TaskState::Error
            } else {
                TaskState::Verifying
            };
            assert_eq!(task.state, state, "{steps:?}");
            let got = texts.iter().map(|text| format!("{text}\n\n{FORM}"));
            assert_eq!(prompts, got.collect::<Vec<_>>(), "{steps:?}");
        }
    }

    #[tokio::test]
    async fn an_agent_is_told_about_other_repositories_in_every_conversation() {
        let unknown = format!("No conversation found with session ID: {SESSION}\n");
        let fails = [Step::Stderr(unknown), Step::Exit(1)];
        // Nook does not know these projects, so nothing has to be there for the agent.
        let reach = sample_reach();
        let told = "\n\nThese projects could not be opened for you. If you need one of them, say \
                    so at the end.\n\n- api: it was removed from Nook\n- web: it was removed from \
                    Nook";
        for (talks, texts) in [
            (
                false,
                vec![
                    format!("go on{told}\n\n{FORM}"),
                    format!("anew{told}\n\n{FORM}"),
                ],
            ),
            // The user answers it there, so it leaves no note.
            (true, vec![format!("go on{told}")]),
        ] {
            let goes = goes_on_or(Some("anew"), &fails, Some(SAID), talks, Some(reach.clone()));
            let (task, prompts) = goes.await;
            assert_eq!(prompts, texts, "{}", task.reason);
        }
    }

    /// The settings can be on a disk that does not answer anymore.
    #[tokio::test]
    async fn a_start_can_be_stopped_while_nook_looks_at_what_the_agent_must_not_change() {
        let interrupted = "the agent was interrupted by the user";
        let stopping = "the daemon is stopping and accepts no new processes";
        for (by_user, reason) in [(true, interrupted), (false, stopping)] {
            let (fixture, home) = (Fixture::new(), TempHome::new());
            let stores = Stores::new(fixture.nook.clone());
            let mut store = stores.open(&fixture.project).unwrap();
            let repo = TestRepo::init(home.path().join("repo"));
            let created = TaskCreated {
                worktree: repo.path().to_owned(),
                ..created("nook/1")
            };
            let task = store.create_task(|_| created).unwrap();
            let script = FakeAgent::new().write("started", "").write_to(home.path());
            let kind = Some("claude-code".parse().unwrap());
            let agent = that_is_told(kind, script.path().display().to_string());
            let _silent = SilentFile::new(home.path().join(".gitconfig"));
            let accounts = fixture.accounts();
            let (path, at_home) = ("/usr/bin:/bin".into(), home.path().to_owned());
            let run = AgentRun {
                task: &task,
                project: &fixture.project,
                agent: &agent,
                prompt: Some("a"),
                conversation: None,
                if_gone: None,
                anew_because: None,
                environment: &Environment::from_iter([("PATH", path), ("HOME", at_home)]),
                logs: &fixture.nook.task_logs(&fixture.project, task.id),
                hooks: &Hooks::new(&fixture.nook, stores.clone()),
                refs: &RefWatch::default(),
                watch: &Watch::default(),
                accounts: &accounts,
                during: None,
                look: LOOK,
            };
            let limit = Duration::from_millis(50);
            let late = guard(Rules::default(), &run, false, None, Vec::new(), limit);
            let late = timeout(DEADLINE, late).await.expect("it has a limit");
            let late = late.unwrap_err().to_string();
            assert!(late.starts_with("it took longer than 50ms"), "{late}");

            let (supervisor, stops, is_over) = (Supervisor::new(), Notify::new(), Cell::new(false));
            let runs = async {
                let with = (&supervisor, &mut store);
                let ended = work(with, run, None, stops.notified(), Left::Changes, None).await;
                is_over.set(true);
                ended
            };
            let happens = async {
                // It has its account before that.
                until(&is_over, || accounts.users() > 0).await;
                if by_user {
                    stops.notify_one();
                } else {
                    supervisor.shutdown().await.unwrap();
                }
            };
            let (ended, ()) = tokio::join!(runs, happens);

            let ended = ended.unwrap();
            assert_eq!((ended.state, &*ended.reason), (TaskState::Error, reason));
            assert!(!repo.path().join("started").exists());
        }
    }

    /// A task whose agent was told "Do it." in a conversation, and what its agent has.
    struct Told {
        fixture: Fixture,
        store: EventStore,
        task: Task,
        agent: Agent,
        hooks: Hooks,
        accounts: Accounts,
        environment: Environment,
        logs: PathBuf,
        refs: RefWatch,
        watch: Watch,
    }

    impl Told {
        /// The task is Preparing.
        fn new() -> Self {
            let fixture = Fixture::new();
            let mut store = fixture.open();
            let created = TaskCreated {
                prompt: Some("Do it.".to_owned()),
                ..created("nook/1")
            };
            let task = store.create_task(|_| created).unwrap();
            Self {
                agent: that_is_told(None, "true".to_owned()),
                hooks: Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone())),
                accounts: fixture.accounts(),
                environment: Environment::default(),
                logs: fixture.nook.task_logs(&fixture.project, task.id),
                refs: RefWatch::default(),
                watch: Watch::default(),
                fixture,
                store,
                task,
            }
        }

        /// Its store, and the run of its agent, which has another text for a new conversation.
        fn parts(&mut self) -> (&mut EventStore, AgentRun<'_>) {
            let run = AgentRun {
                task: &self.task,
                project: &self.fixture.project,
                agent: &self.agent,
                prompt: Some("Do it."),
                conversation: None,
                if_gone: Some("anew"),
                anew_because: None,
                environment: &self.environment,
                logs: &self.logs,
                hooks: &self.hooks,
                refs: &self.refs,
                watch: &self.watch,
                accounts: &self.accounts,
                during: None,
                look: LOOK,
            };
            (&mut self.store, run)
        }

        /// Its agent starts, and finds that its conversation is gone. `changed_refs` then finds
        /// what it changed, unless the user stops the task before. Returns the reason of the task
        /// if that ended it.
        async fn leaves(
            &mut self,
            changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
            cancel: impl Future<Output = ()>,
        ) -> Option<String> {
            let id = self.task.id;
            let runs = Trigger::PreparationSucceeded;
            let runs = StateChanged::new(self.task.state, runs, "ok".to_owned()).unwrap();
            self.task = self.store.change_state(id, runs).unwrap();
            let (agent, prompt) = (self.agent.name.clone(), "Do it.".to_owned());
            let prompted = AgentPrompted {
                agent,
                prompt,
                anew_because: None,
            };
            self.store.record_agent_prompt(id, prompted).unwrap();
            let started = ProcessGroupStarted {
                pgid: 7,
                boot_id: "b007".to_owned(),
                beside: None,
                leader_started: None,
                beside_started: None,
                mark: None,
                beside_mark: None,
            };
            self.store.record_process_group(id, started).unwrap();

            let (store, run) = self.parts();
            let reason = "it is gone".to_owned();
            let cancel = pin!(cancel);
            let cause = Cause {
                has_run: true,
                ..Cause::default()
            };
            let left = leave(store, &run, (reason, cause), changed_refs, cancel);
            let left = timeout(DEADLINE, left).await.expect("it ends");

            let state = self.store.task(id).unwrap().state;
            match left.unwrap() {
                Ran::Anew(reason) => {
                    assert_eq!((&*reason, state), ("it is gone", TaskState::Running));
                    None
                }
                Ran::Over { task, is_compared } => {
                    assert_eq!((task.state, state), (TaskState::Error, TaskState::Error));
                    // If it was, there is something that ended the task.
                    let run = self.store.history(id).unwrap().runs.pop().unwrap();
                    assert_eq!(is_compared, !run.ref_changes.is_empty());
                    Some(task.reason)
                }
            }
        }

        /// What the user wrote that no agent got.
        fn undelivered(&self) -> Vec<String> {
            let history = self.store.history(self.task.id).unwrap();
            history.undelivered.prompts().to_vec()
        }
    }

    /// The next agent is compared with what this one left, so nothing would find it later.
    #[tokio::test]
    async fn no_agent_starts_in_a_new_conversation_after_one_that_changed_a_git_setting() {
        let changed = |name: &str| RefsChanged {
            changes: vec![RefChange {
                name: name.to_owned(),
                old: None,
                new: Some("x".to_owned()),
            }],
            ..RefsChanged::default()
        };
        for (name, goes_on) in [("refs/heads/other", true), ("config core.hookspath", false)] {
            let mut told = Told::new();
            let ended = told.leaves(ready(Ok(changed(name))), pending()).await;

            assert_eq!(ended.is_none(), goes_on, "{name}");
            assert!(ended.is_none_or(|reason| reason.contains(name)), "{name}");
            let run = told.store.history(told.task.id).unwrap().runs.pop();
            assert_eq!(run.unwrap().ref_changes, [changed(name)]);
            assert_eq!(told.undelivered(), ["Do it."], "{name}");
        }
    }

    /// GitHub can take long to say whether a branch was pulled.
    #[tokio::test]
    async fn an_agent_whose_conversation_is_gone_can_be_stopped_while_nook_looks_what_it_changed() {
        let mut stopped = Told::new();
        let ended = stopped.leaves(pending(), ready(())).await;
        let by_user = "the agent was interrupted by the user";
        assert_eq!(ended.as_deref(), Some(by_user));
        assert!(was_interrupted(&stopped.store, stopped.task.id));
        assert_eq!(stopped.undelivered(), ["Do it."]);

        let mut unknown = Told::new();
        let fails = ready(Err(Error::other("Git does not work")));
        let ended = unknown.leaves(fails, pending()).await;
        let why = "could not find out whether Git settings changed: Git does not work";
        assert_eq!(ended.as_deref(), Some(why));
        assert!(!was_interrupted(&unknown.store, unknown.task.id));
        assert_eq!(unknown.undelivered(), ["Do it."]);
    }

    /// The disk can be full for a moment.
    #[tokio::test]
    async fn the_settings_are_compared_again_later_if_only_the_store_failed_meanwhile() {
        let store_fails = || Error::EventStore {
            what: "could not write".to_owned(),
            source: rusqlite::Error::InvalidQuery.into(),
        };
        for (fails, is_store) in [(store_fails(), true), (Error::other("no Git"), false)] {
            let (mut told, home) = (Told::new(), TempHome::new());
            let repo = TestRepo::init(home.path().join("repo"));
            repo.path().clone_into(&mut told.task.worktree);
            told.agent = that_is_told(None, "/usr/bin/false".to_owned());
            let id = told.task.id;
            let supervisor = Supervisor::new();
            let (store, mut run) = told.parts();
            let look = || ready(Ok(()));
            let given = get_ready(&supervisor, store, &mut run, false, pending(), look);
            let (given, ()) = given.await.unwrap().unwrap();
            let ran = super::run(
                &supervisor,
                store,
                Ready { run, given },
                pending(),
                ready(false),
                ready(None),
                ready(Err(fails)),
            );
            let ran = timeout(DEADLINE, ran).await.expect("it ends");

            let kept = store.kept(id).unwrap().ended;
            let state = store.task(id).unwrap().state;
            if is_store {
                assert!(matches!(ran, Err(Error::EventStore { .. })), "{ran:?}");
                assert_eq!(state, TaskState::Running);
                // Whoever records it later knows that the agent failed.
                assert_eq!(kept.unwrap().failure, Some(Failure::Agent));
            } else {
                let Ok(Ran::Over { is_compared, .. }) = ran else {
                    panic!("{ran:?}");
                };
                assert!(!is_compared, "nobody knows what changed");
                assert_eq!((state, kept), (TaskState::Error, None));
            }
        }
    }

    /// Nook looks at the worktree for a silent agent after it compared the refs, and waits for other
    /// work in the project before.
    #[tokio::test]
    async fn an_agent_that_the_user_stops_while_nook_looks_what_it_left_is_not_retried() {
        for by in [None, Some(StopOf::Daemon), Some(StopOf::User)] {
            let (mut told, home) = (Told::new(), TempHome::new());
            let repo = TestRepo::init(home.path().join("repo"));
            repo.path().clone_into(&mut told.task.worktree);
            let fails = "/usr/bin/false".to_owned();
            told.agent = that_is_told(Some(Kind::new(&OTHER_AGENT)), fails);
            let id = told.task.id;
            // The stop comes from another part of the daemon.
            let mut other = told.fixture.open();
            let looks = async {
                if let Some(by) = by {
                    assert!(other.keep_stop(by, |of| of == id));
                }
                false
            };
            let supervisor = Supervisor::new();
            let (store, mut run) = told.parts();
            let look = || ready(Ok(()));
            let given = get_ready(&supervisor, store, &mut run, false, pending(), look);
            let (given, ()) = given.await.unwrap().unwrap();
            let same = ready(Ok(RefsChanged::default()));
            let to_start = Ready { run, given };
            let ran = super::run(
                &supervisor,
                store,
                to_start,
                pending(),
                looks,
                ready(None),
                same,
            );
            let ran = timeout(DEADLINE, ran).await.expect("it ends").unwrap();

            let Ran::Over {
                task: ended,
                is_compared,
            } = ran
            else {
                panic!("it had no conversation");
            };
            // The stop came later, and changes only what the end says.
            assert!(is_compared, "{by:?}");
            let events = store.events(id).unwrap();
            let Event::StateChanged(end) = &events.last().unwrap().event else {
                panic!("{events:?}");
            };
            let is_by_user = by == Some(StopOf::User);
            let failure = (!is_by_user).then_some(Failure::Agent);
            assert_eq!(end.failure, failure, "{by:?}: {}", end.reason);
            assert_eq!(end.interrupted, is_by_user, "{by:?}");
            // What it says about the agent stays.
            assert!(end.unused.is_some(), "{by:?}");
            assert!(ended.reason.starts_with("the agent "), "{}", ended.reason);
            let says = ended.reason.ends_with("; the user stopped the task");
            assert_eq!(says, is_by_user, "{}", ended.reason);
        }
    }

    /// Whoever stops a task can remove its worktree too.
    #[tokio::test]
    async fn a_stop_is_why_no_agent_starts_also_if_nook_cannot_look_at_the_worktree_then() {
        let gone = "the worktree is gone";
        for (user, daemon, reason) in [
            (true, false, "the agent was interrupted by the user"),
            (
                false,
                true,
                "the daemon is stopping and accepts no new processes",
            ),
            (false, false, gone),
        ] {
            for is_running in [false, true] {
                let (mut told, supervisor) = (Told::new(), Supervisor::new());
                if is_running {
                    assert_eq!(
                        told.leaves(ready(Ok(RefsChanged::default())), pending())
                            .await,
                        None
                    );
                }
                if daemon {
                    supervisor.shutdown().await.unwrap();
                }
                if user || daemon {
                    told.store.stop_project(StoppedBy::User, None).unwrap();
                }
                let cancel = async {
                    if !user {
                        pending::<()>().await;
                    }
                };
                let (store, mut run) = told.parts();
                let look = || ready(Err::<(), _>(Error::other(gone)));
                let ready_to = get_ready(&supervisor, store, &mut run, false, cancel, look);
                let ready_to = timeout(DEADLINE, ready_to).await.expect("it ends");

                let error = ready_to.unwrap_err();
                assert_eq!(error.to_string(), reason, "{is_running}");
                assert_eq!(matches!(error, Error::Interrupted { .. }), user);
            }
        }
    }

    #[test]
    fn only_what_the_agent_did_itself_is_a_failure_of_it() {
        let ended = |end| Ended {
            end: Ok(end),
            duration: Duration::ZERO,
            daemon_stopping: false,
            stopped: Ok(()),
        };
        // The wait status of a process that exited with code 1.
        let exits = || End::Exited(ExitStatus::from_raw(1 << 8));
        let is = |ended| failure(&Ok(ended), None);
        assert_eq!(is(ended(exits())), Some(Failure::Agent));
        assert_eq!(is(ended(End::TimedOut)), Some(Failure::Timeout));
        assert_eq!(is(ended(End::Exited(ExitStatus::default()))), None);
        assert_eq!(is(ended(End::Interrupted)), None);
        assert_eq!(
            is(Ended {
                daemon_stopping: true,
                ..ended(exits())
            }),
            None
        );
        assert_eq!(
            is(Ended {
                stopped: Err(Error::other("a process is left")),
                ..ended(End::TimedOut)
            }),
            None
        );
        assert_eq!(failure(&Ok(ended(exits())), Some(sample_limit())), None);
        assert_eq!(failure(&Err(Error::other("no program")), None), None);

        let waits = |ended, limit| Cause::of(&Ok(ended), limit).waits;
        assert!(waits(ended(exits()), Some(sample_limit())));
        assert!(!waits(ended(exits()), None));
        let is_left = Ended {
            stopped: Err(Error::other("a process is left")),
            ..ended(exits())
        };
        assert!(!waits(is_left, Some(sample_limit())));
    }

    #[tokio::test]
    async fn an_agent_that_ends_at_once_because_its_conversation_is_gone_is_no_error() {
        let unknown = format!("No conversation found with session ID: {SESSION}\n");
        let removes = || Step::delete("record");
        let lost = "Claude Code does not know its last conversation anymore; retry the task in a \
                    new conversation?";
        let gone = "the record of its last conversation is gone: ";
        for (steps, has_record, state, reason) in [
            (
                vec![Step::Stderr(unknown.clone()), Step::Exit(1)],
                true,
                TaskState::Failed,
                lost,
            ),
            (
                vec![Step::Stdout(unknown.clone()), Step::Exit(1)],
                true,
                TaskState::Failed,
                lost,
            ),
            (
                vec![removes(), Step::Exit(1)],
                true,
                TaskState::Failed,
                gone,
            ),
            (vec![Step::Exit(0)], false, TaskState::Failed, gone),
            (
                vec![Step::Exit(1)],
                true,
                TaskState::Error,
                "the agent exited with code 1",
            ),
            // It did its work.
            (
                vec![Step::Stdout(unknown.clone()), removes(), Step::Exit(0)],
                true,
                TaskState::Verifying,
                "the agent exited with code 0",
            ),
        ] {
            for talks in [false, true] {
                let (is, why) = goes_on(&steps, has_record.then_some(SAID), talks).await;
                assert_eq!(is, state, "{steps:?}: {why}");
                assert!(why.starts_with(reason), "{steps:?}: {why}");
                let asks = why.ends_with("; retry the task in a new conversation?");
                assert_eq!(asks, state == TaskState::Failed, "{why}");
            }
        }
    }

    #[tokio::test]
    async fn an_agent_that_goes_on_stopped_only_at_a_limit_that_it_added_to_the_record() {
        let limit = include_str!("../tests/fixtures/claude-limit.jsonl");
        let writes = |contents: String| Step::Write {
            path: "record".to_owned(),
            contents,
        };
        let (at_limit, failed) = ("usage limit", "the agent exited with code 1");
        let earlier = format!("{SAID}{limit}");
        // One line can have a whole output in it.
        let long = format!("{SAID}{}{}\n", limit.trim_end(), " ".repeat(100_000));
        for (before, now, reason) in [
            (SAID, None, failed),
            (&earlier, None, failed),
            (SAID, Some(earlier.clone()), at_limit),
            (SAID, Some(long), at_limit),
            (&earlier, Some(format!("{earlier}{limit}")), at_limit),
            (&earlier, Some(format!("{earlier}{SAID}")), failed),
            // Another file, a shorter one, and a longer one with another start.
            (&earlier, Some(limit.to_owned()), failed),
            (&earlier, Some(format!("{limit}{SAID}{limit}")), failed),
        ] {
            let steps: Vec<Step> = { now.clone().map(writes).into_iter() }
                .chain([Step::Exit(1)])
                .collect();
            let (state, why) = goes_on(&steps, Some(before), false).await;
            assert_eq!(state, TaskState::Error, "{before} -> {now:?}");
            assert_eq!(why, reason, "{before} -> {now:?}");
        }
    }
}
