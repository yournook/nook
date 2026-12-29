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
mod others;

pub use at_limit::LOOK;

use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::time::Duration;

use nook_agent::{Arg, ReachedLimit, Start, StartContext, Temporary};
use nook_shell::Rules;
use tokio::process::Command;
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use crate::Error;
use crate::account::{Accounts, Home, InUse, Wanted};
use crate::activity::Watch;
use crate::by_hand::left::{self, Looking};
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
use crate::prompt;
use crate::reach::compare::CloneRead;
use crate::reach::{self, LIMIT, Looked, ReposGiven, Starting};
use crate::refs;
use crate::resume::in_the_way::stopped_by_account;
use crate::resume::undelivered::is_in_doubt;
use crate::resume::{self, Conversation, printed};
use crate::retry_stop::with_daemon::{lasting, settle};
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
    /// The repository of the project, in which the branch of the task is looked up once the agent is
    /// over.
    pub repo: &'a Path,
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

    /// The whole text for the agent, if it gets one, with what it is told about `repos`, as far as
    /// one of the `args` has room for that. `complete` adds what Nook tells the agent whatever the
    /// task is.
    fn text(
        &self,
        repos: &ReposGiven,
        args: &[String],
        complete: fn(&str) -> String,
    ) -> Option<String> {
        let prompt = self.prompt?;
        let is_whole = self.task.state == TaskState::Running || self.conversation.is_some();
        let fits = |text: &str| prompt::fits_in(args, &complete(text));
        Some(complete(&if is_whole {
            repos.add_to(prompt, fits)
        } else {
            repos.add_to(&self.agent.prompt_for(prompt), fits)
        }))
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
    /// How those were right before.
    others: Vec<CloneRead>,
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
/// left a note or was not heard. If the agent was asked to solve a conflict before the gates, it is
/// awaited after a failure or a timeout instead. It then says whether everything is committed, so that
/// the gates can run all the same. They also run if that conversation is gone.
///
/// `changed` is awaited if the agent failed without a sign of work, and its kind often cannot
/// give one. It says whether something is known to be not as it was before the start. If not, what
/// the agent was told counts as not delivered, so that the next one gets it.
///
/// If the agent never told Nook that it had started, although its kind does, that is
/// recorded however the agent ended. So is what is different in the clones of other projects that
/// it could read. A person has to look at either.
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
    let mut cancel = pin!(lasting(cancel));
    let mut unchanged = pin!(unchanged);
    let Ready { run, given } = ready;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    let mut sent_back = SentBack::default();
    let mut others = Vec::new();
    let solves = store.history(id)?.solves();
    let to_start = match given {
        Ok(given) => to_start(store, &run, given, None, &mut others).await,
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
    // Whoever sees in the log that the agent is gone can commit from now on.
    let left = left::look(store, run.repo, id);
    let lost = lost(&run, asking.as_ref(), &ended, false).await;
    let unheard = unheard(&run, asking.as_ref(), &ended);
    let limit = left_at.or(reached_limit(&run, asking.as_ref(), &ended).await);
    let (of_task, may_run) = ((NookDir::new(run.hooks.dir()), id), others::may_run(&ended));
    // Nobody listens to the agent anymore.
    drop(asking);
    if let Some(reason) = lost {
        // Another run in the same conversation would do no better.
        let mut cause = Cause::of(&ended, None);
        cause.failure = None;
        let (gone, reason) = without_conversation(solves, unchanged, reason).await;
        let ends = end(gone, reason.clone(), cause)?;
        // Otherwise the task does not end, because another agent starts in it.
        keep_and_record(store, id, run.if_gone.is_none().then_some(&ends), left).await;
        others::compare(supervisor, store, of_task, others, may_run, cancel.as_mut()).await?;
        let gone = (gone, reason, cause);
        return leave(supervisor, store, &run, gone, changed_refs, cancel).await;
    }
    let note = { ended.as_ref().ok() }.and_then(|_| read_note(&run, prompt.as_deref()));
    let has_note = note.is_some() || sent_back.has_note;
    let is_unheard = unheard.is_some();
    let is_over = ended.as_ref().is_ok_and(|ended| ended.stopped.is_ok());
    // If it did not start, nothing of it is left either.
    let is_gone = is_over || ended.is_err();
    let mut cause = Cause::of(&ended, limit);
    let (mut trigger, mut reason) = outcome(ended, limit, &format!("{timeout:?}"));
    let mut ends = end(trigger, reason.clone(), cause)?;
    if settle(supervisor, store, id, &ends, cancel.as_mut()).await {
        // As if the daemon had stopped it itself.
        cause.failure = None;
        ends = end(trigger, reason.clone(), cause)?;
    }
    if let Err(error) = record_said(store, id, unheard, note) {
        // Nobody records anymore whether the agent was heard.
        keep_and_record(store, id, Some(&ends.out_of_sight(run.logs)), left).await;
        return Err(error);
    }
    keep_and_record(store, id, Some(&ends), left).await;
    let others = others::compare(supervisor, store, of_task, others, may_run, cancel.as_mut());
    let others = others.await?;
    let needs_a_look = has_note || is_unheard || !others.is_empty();
    let mut is_compared = false;
    let did_fail = matches!(trigger, Trigger::AgentFailed | Trigger::AgentTimedOut);
    // The gates were about to run before it began, and they still can if nothing of it is half done.
    let may_go_on = solves && did_fail && is_gone && !supervisor.is_stopping();
    if may_go_on && let Some(instead) = unchanged.as_mut().await {
        trigger = instead;
        reason.push_str(", and left nothing that is not committed");
        (cause.failure, cause.waits) = (None, false);
        // What is kept says that the task ends, which the gates decide now.
        store.keep_end(id, &end(trigger, reason.clone(), cause)?);
        store.forget_failed(id);
    }
    if cause.failure.is_some() || cause.waits {
        let end = (&mut trigger, &mut reason, &mut cause);
        is_compared = compare_refs(store, run.task, changed_refs, cancel, end).await?;
    }
    let mut unused = did_nothing(&run, trigger).filter(|_| is_over && !has_note);
    // A change in another repository says nothing here: it can be of a person.
    if unused.is_some() && changed.await {
        unused = None;
    }
    if trigger == Trigger::AgentSucceeded
        && !solves
        && let Some(instead) = unchanged.await
        // A task that is Passed again would hide it.
        && !(needs_a_look && instead == Trigger::NothingChanged)
    {
        (trigger, reason) = (instead, "the agent changed nothing".to_owned());
    }
    let ended = finish(store, id, trigger, reason, cause, unused)?;
    Ok(over(ended, is_compared))
}

/// Keeps how the agent of the task `id` `ended`, if that ends the task, and then records where it
/// `left` the branch, before anybody can see the end. The disk of the repository and what follows can
/// take a while, and the next daemon has to know the end if this one stops then.
async fn keep_and_record(
    store: &mut EventStore,
    id: TaskId,
    ended: Option<&StateChanged>,
    left: Looking,
) {
    if let Some(ended) = ended {
        store.keep_end(id, ended);
    }
    left.record(store).await;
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

/// What happens to a task whose agent was to go on in a conversation that is gone, as `reason` says
/// with a question for a person. If the agent `solves` a conflict before the gates, nobody has to
/// answer that: what it made before is there, and the gates run if `unchanged` says so, as after every
/// other failure of it. Otherwise it left something that a person has to look at.
async fn without_conversation(
    solves: bool,
    unchanged: impl Future<Output = Option<Trigger>>,
    reason: String,
) -> (Trigger, String) {
    if solves {
        let why = resume::without_question(&reason).to_owned();
        return (unchanged.await.unwrap_or(Trigger::AgentFailed), why);
    }
    (Trigger::ConversationGone, reason)
}

fn over(task: Task, is_compared: bool) -> Ran {
    let task = Box::new(task);
    Ran::Over { task, is_compared }
}

/// Leaves the conversation of `run`, which is gone, as `reason` says: for a new one, if there is a
/// text for that. Otherwise `gone` happens to the task, because of `cause`. `changed_refs` and
/// `cancel` are as for [`run`].
///
/// The task stays Running until the next one starts, which can be days later, and the recovery
/// treats it like any other Running task: its agent failed. Nothing is delivered until then, and
/// what changed so far is compared here.
async fn leave(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &AgentRun<'_>,
    (gone, reason, cause): (Trigger, String, Cause),
    changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Ran, Error> {
    let id = run.task.id;
    if run.if_gone.is_none() {
        // If the gates run then, what the user wrote is still for the next agent.
        let unused = (gone == Trigger::SolvingFailed).then_some(Unused::NotStarted);
        return Ok(over(finish(store, id, gone, reason, cause, unused)?, false));
    }
    store.record_conversation_left(id, reason.clone())?;
    let compared = note_refs(store, run.task, changed_refs, cancel.as_mut()).await;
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
    settle(
        supervisor,
        store,
        id,
        &end(trigger, why.clone(), cause)?,
        cancel,
    )
    .await;
    let ended = finish(store, id, trigger, why, cause, None)?;
    Ok(over(ended, is_compared))
}

/// Compares and records what `changed_refs` finds before `task` ends in a way after which Nook may go
/// on by itself. If that is not possible, the end is changed so that Nook does not. Returns whether it
/// was compared.
///
/// # Errors
///
/// Fails if the store does.
async fn compare_refs(
    store: &mut EventStore,
    task: &Task,
    changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    cancel: Pin<&mut impl Future<Output = ()>>,
    (trigger, reason, cause): (&mut Trigger, &mut String, &mut Cause),
) -> Result<bool, Error> {
    let error = match note_refs(store, task, changed_refs, cancel).await {
        Ok(_) => return Ok(true),
        // That can be over soon, and the settings are compared again then.
        Err(error @ Error::EventStore { .. }) => return Err(error),
        Err(error) => error,
    };
    (cause.failure, cause.waits) = (None, false);
    if matches!(error, Error::Interrupted { .. }) {
        *trigger = Trigger::Interrupted;
        reason.push_str("; the user stopped the task");
    } else {
        *reason = format!("{reason}; {}", refs::why_not_compared(&error));
    }
    Ok(false)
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
/// Passed again because of `unchanged` then goes on to Verifying, however the agent ended.
///
/// `untouched` gets whether the clones of other projects are as they were, because the task must not
/// go back to where nobody would see that they are not. If it says so, the task goes on to Verifying
/// too, also after an agent that failed or was stopped. A changed clone is no sign that the agent did
/// anything: a person can have worked there.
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
pub(crate) async fn converse<L: Future<Output = Left>>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    ready: Ready<'_>,
    mut host: Host,
    cancel: impl Future<Output = ()>,
    untouched: impl FnOnce(bool) -> L,
    unchanged: impl Future<Output = Option<Trigger>>,
) -> Result<Talked, Error> {
    let mut cancel = pin!(cancel);
    let mut cancel = pin!(lasting(cancel.as_mut()));
    let Ready { run, given } = ready;
    let (id, timeout) = (run.task.id, run.agent.timeout);
    host.watch.begin_session(run.prompt.is_some());
    let mut others = Vec::new();
    let to_start = match given {
        Ok(given) => to_start(store, &run, given, Some(&mut host), &mut others).await,
        Err(error) => Err(error),
    };
    let (ended, asking) = match to_start {
        Ok(ToStart {
            command, asking, ..
        }) => {
            // It can wait for its user for days.
            let _rests = supervisor.room().rest();
            let ended = step::run(supervisor, store, id, command, timeout, cancel.as_mut()).await;
            (ended, asking)
        }
        Err(error) => (Err(error), None),
    };
    // No end of a conversation is kept: whatever it was, nothing follows by itself after a crash.
    left::note(store, run.repo, id).await;
    let unheard = unheard(&run, asking.as_ref(), &ended);
    let lost = lost(&run, asking.as_ref(), &ended, true).await;
    // Nobody listens to the agent anymore.
    drop(asking);
    let has_message = host.watch.end_session();
    let (of_task, may_run) = ((NookDir::new(run.hooks.dir()), id), others::may_run(&ended));
    let others = others::compare(supervisor, store, of_task, others, may_run, cancel).await?;
    if let Some(reason) = lost {
        let (gone, cause) = (Trigger::ConversationGone, Cause::default());
        return finish(store, id, gone, reason, cause, None).map(Talked::over);
    }
    let is_unheard = unheard.is_some();
    // Without a usual reason for that, it probably never began.
    let is_deaf = { unheard.as_ref() }.is_some_and(|unheard| unheard.advice.is_none());
    if let Some(unheard) = unheard {
        store.record_agent_unheard(id, unheard)?;
    }
    let is_over = ended.as_ref().map_or(true, |ended| ended.stopped.is_ok());
    let not_started = ended.is_err();
    let waited = format!("{timeout:?} without input or output");
    let (mut trigger, mut reason) = outcome(ended, None, &waited);
    let mut unused = None;
    let mut is_checked_anyway = false;
    if is_over && !has_message {
        let left = untouched(others.is_empty()).await;
        if !matches!(left, Left::Changes) {
            unused = did_nothing(&run, trigger);
        }
        if let Left::ToCheck { nothing_happened } = left {
            is_checked_anyway = true;
            // A task that is an Error or goes back says it by that. This one does not, and the next
            // agent has to get the text all the same.
            if not_started {
                unused = Some(Unused::NotStarted);
            } else if is_deaf || (nothing_happened && run.conversation.is_none()) {
                unused = Some(Unused::DidNothing);
            }
        }
        if let Left::Back(stop) = left {
            tracing::info!(task = %id, reason, "nothing happened in the conversation");
            let task = match { *stop }.map(StateChanged::back_to) {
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
            return task.map(Talked::over);
        }
    }
    if is_over
        && !is_checked_anyway
        && let Some(instead) = unchanged.await
    {
        // A task that is Passed again would hide it.
        is_checked_anyway =
            instead == Trigger::NothingChanged && (is_unheard || !others.is_empty());
        reason = format!("nothing changed in the conversation: {reason}");
        trigger = instead;
    }
    if is_checked_anyway {
        trigger = Trigger::AgentSucceeded;
        if !others.is_empty() {
            reason = format!(
                "another repository may have changed during the conversation, so the gates run: \
                 {reason}"
            );
        }
    }
    let task = finish(store, id, trigger, reason, Cause::default(), unused)?;
    Ok(Talked {
        task,
        is_checked_anyway,
    })
}

/// What came of a conversation.
#[derive(Debug)]
pub(crate) struct Talked {
    /// The task then.
    pub(crate) task: Task,
    /// Whether the checks run however the conversation ended, because nothing changed in it, and a
    /// person has to look at something all the same. A stop of the user was for the conversation
    /// then, and not for these checks.
    pub(crate) is_checked_anyway: bool,
}

impl Talked {
    /// A conversation after which no check has to run.
    fn over(task: Task) -> Self {
        Self {
            task,
            is_checked_anyway: false,
        }
    }
}

/// What a conversation in which the user wrote nothing left behind.
#[derive(Debug)]
pub(crate) enum Left {
    /// Something is not as it was before.
    Changes,
    /// Nothing that Nook knows of, but the task does not go back to where it was.
    NothingKnown,
    /// The same, and the checks have to run at once, because another repository may not be as it was
    /// and nobody would see that where the task was.
    ToCheck {
        /// Whether it is certain that nothing happened, so that the task would go back otherwise.
        nothing_happened: bool,
    },
    /// Nothing, and this change had ended the task before, to which it goes back. An error if
    /// that failed.
    Back(Box<Result<StateChanged, Error>>),
}

/// What [`find`] found for an agent. Nothing of it is recorded yet.
struct Found<'a> {
    args: &'a [String],
    prompt: Option<String>,
    repos: ReposGiven,
    /// How those are, if the agent can start.
    others: Vec<CloneRead>,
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
    let mut cancel = pin!(cancel);
    // It is asked again after it has completed, if the project was stopped too.
    let mut cancel = pin!(lasting(cancel.as_mut()));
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
                Box::pin(find(supervisor, store, run, talks, cancel.as_mut(), &look)).await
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
/// are now, the whole text, if it gets one, its account, and what it must not do. Those repositories
/// are read last, because a person may change them during any wait. `look` can wait too, for as long
/// as somebody has the lock of the project. So it is called once before that for nothing but its
/// wait, and the caller calls it again.
///
/// # Errors
///
/// Fails as [`reach::look`], `look`, and the `store` do, if the agent does not take its prompt, and
/// if `cancel` completes or the daemon stops while Nook looks at the repositories.
async fn find<'a, T, L: Future<Output = Result<T, Error>>>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &AgentRun<'a>,
    talks: bool,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
    look: &impl Fn() -> L,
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
        if let Some(account) = &account {
            let dir = &task.worktree;
            let checked = account.check(&agent.command, args, run.environment, dir);
            unless_stopped(supervisor, cancel.as_mut(), checked).await?;
        }
        if agent.kind.is_none_or(|kind| kind.hook().is_none()) {
            return Ok((account, None));
        }
        let home = account.as_ref().and_then(|account| account.home.clone());
        let made = guard(rules, run, talks, home, clones, LIMIT);
        let guard = unless_stopped(supervisor, cancel.as_mut(), made).await?;
        Ok((account, Some(guard)))
    };
    let opened = opened.await;
    let mut others = Vec::new();
    if opened.is_ok() && !repos.given.is_empty() {
        drop(look().await?);
        let read = others::read(store, run, &repos);
        others = unless_stopped(supervisor, cancel, read).await?;
    }
    Ok(Found {
        args,
        prompt: run.text(&repos, args, complete),
        taken,
        opened,
        repos,
        others,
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
        others,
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
        others,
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
        0,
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
    ///
    /// If the daemon stops, nobody knows yet whether one is left. The task waits for the limit all the
    /// same, because Nook [looks for them](crate::recovery::ensure_over) before it starts an agent.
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
    let change = end(trigger, reason, cause)?.with_unused(unused);
    let change = store.end_of_start(id, change, cause.has_run)?;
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
///
/// `others` gets how the repositories of `given` were, unless this fails, because no agent can have
/// changed them then.
async fn to_start<'h, 'a>(
    store: &mut EventStore,
    run: &AgentRun<'a>,
    given: Given<'_>,
    host: Option<&'h mut Host>,
    others: &mut Vec<CloneRead>,
) -> Result<ToStart<'h, 'a>, Error> {
    let Given {
        args,
        prompt,
        repos,
        others: read,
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
                of_user: account.as_ref().and_then(InUse::of_user),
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
                is_lead: false,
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
    *others = read;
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
mod tests;
