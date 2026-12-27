//! Running fast gates when an agent is about to end, and sending it back if they do not pass.
//!
//! An agent that broke the formatting would otherwise find out only after it ended. Only the gates
//! with `during = true` run, and only for an agent whose kind has a [`Hook`](crate::operation::Hook)
//! that can [send it back](nook_agent::Hook::send_back). They run beside the agent, which waits for
//! the answer, on the files as they are in the worktree then.
//!
//! The result decides nothing about the task and is not kept as one of a check: after the agent has
//! ended, [`crate::check`] runs every gate as if there had been none before.
//!
//! Nothing here keeps an agent from ending. It ends if a gate cannot run or takes too long, if the
//! project is stopped, and if it was sent back [`MOST`] times already in the run.
//!
//! The gates do not wait while memory is short, see [`crate::room`]. They are part of an agent that
//! works already, and their time is taken from its time.
//!
//! The agent can have changed the Git settings, and a gate runs outside of its sandbox. So they are
//! compared before each gate as before a check, also before [the diff](diff) is made. If one
//! changed, no gate runs. The task then ends as after every such change, see [`crate::refs`].
//!
//! The next last message of the agent replaces the one with which it was about to end. So a note in
//! that one is recorded before the agent is sent back, see [`crate::note`].
//!
//! The run of the agent owns the gates. When the agent is over, however that came, the gate that
//! runs is stopped before the task goes on. So its group is recorded together with that of the
//! agent ([`ProcessGroupStarted::beside`]), and the next daemon can stop both after a crash. The
//! same holds for Git while it makes the diff, see [`git_step`].

mod diff;
pub(crate) mod event;
mod git_step;

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use nook_agent::Kind;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep_until};

use crate::Error;
use crate::agent::AgentRun;
use crate::check;
use crate::config::Gate;
use crate::environment::{CheckVariables, Environment};
use crate::error::{describe, describe_exit};
use crate::event::{AgentSentBack, GateWithoutResult, ProcessGroupStarted};
use crate::exclusive::{Line, Place};
use crate::limit;
use crate::note;
use crate::operation::{AboutToEnd, Answer, Asking, Refusal};
use crate::private;
use crate::retry::output::{FailedGate, FailedGates};
use crate::step::{self, End, Ended, StepCommand, Surroundings};
use crate::store::{EventStore, Stores};
use crate::supervisor::Supervisor;
use crate::task_log;

use diff::{Diff, Preparation};
pub(crate) use diff::{Source, remove_left};
use git_step::Worked;

/// How often an agent is sent back at most in one run. It has nothing to do with `[retry]`.
pub const MOST: usize = 3;

/// How long all gates may take together each time that the agent is about to end, with the wait for
/// the turn of an exclusive one. So one that hangs does not use up the time of the agent.
const LIMIT: Duration = Duration::from_mins(5);

/// How long the agent waits for the answer: the limit, and time to stop a gate that reached it.
pub(crate) const ANSWER_LIMIT: Duration = LIMIT.saturating_add(Duration::from_secs(30));

/// The gates that run when the agent of a run is about to end, and what they need.
#[derive(Debug)]
pub struct During<'a> {
    /// At least one, in the order in which the checks run.
    gates: Vec<&'a Gate>,
    /// That of the project, which the checks get too.
    environment: &'a Environment,
    stores: &'a Stores,
    line: &'a Line,
    source: Source<'a>,
    /// [`LIMIT`], but for a test.
    limit: Duration,
}

impl<'a> During<'a> {
    /// Those of `gates` that run then, or `None` if there is none.
    pub(crate) fn new(
        gates: &'a [Gate],
        environment: &'a Environment,
        stores: &'a Stores,
        line: &'a Line,
        source: Source<'a>,
    ) -> Option<Self> {
        let gates = chosen(gates);
        (!gates.is_empty()).then_some(Self {
            gates,
            environment,
            stores,
            line,
            source,
            limit: LIMIT,
        })
    }
}

/// How often the agent of a run was sent back so far.
#[derive(Debug, Default)]
pub(crate) struct SentBack {
    times: usize,
    /// Whether it left a note before one of them.
    pub(crate) has_note: bool,
}

/// The directories for the logs of these gates, in that of the run: one for each time that the
/// agent can be sent back.
pub(crate) fn log_dirs() -> impl Iterator<Item = String> {
    (1..=MOST).map(log_dir)
}

fn log_dir(time: usize) -> String {
    format!("during-{time}")
}

/// Those of `gates` that run before an agent ends, in the order in which the checks run.
fn chosen(gates: &[Gate]) -> Vec<&Gate> {
    let mut gates = check::in_order(gates);
    gates.retain(|gate| gate.during);
    gates
}

/// The name of the gate among `gates` that ran as `step` before an agent ended, or `None` if it is
/// another step.
pub(crate) fn gate_name(gates: &[Gate], step: &str) -> Option<String> {
    let (_, check) = step.strip_prefix("during-")?.split_once('/')?;
    let mut steps = (1..).map(task_log::check_step).zip(chosen(gates));
    let (_, gate) = steps.find(|(step, _)| step == check)?;
    Some(gate.name.clone())
}

/// Lets the agent of `run` `work`, which is its step. Each time that it says through `asking` that
/// it is about to end, the gates run, and it is sent back if one did not pass. `sent_back` counts
/// that.
///
/// Once the work is over, no process of a gate is left. If one could not be stopped,
/// [`Ended::stopped`] says so as for the agent itself, because it can still change the files.
pub(crate) async fn beside(
    supervisor: &Supervisor,
    run: &AgentRun<'_>,
    asking: Option<&Asking<'_>>,
    sent_back: &mut SentBack,
    work: impl Future<Output = Result<Ended, Error>>,
) -> Result<Ended, Error> {
    let Some((during, asking)) = run.during.zip(asking) else {
        return work.await;
    };
    let (over, is_over) = watch::channel(());
    let work = async {
        let done = work.await;
        drop(over);
        done
    };
    let mut beside = Beside {
        supervisor,
        run,
        during,
        sent_back,
        is_over,
        goes_on: None,
    };
    // In a box, because it is large and most agents need none of it.
    let answers = Box::pin(beside.answer_all(asking.ends()));
    let (done, ()) = tokio::join!(work, answers);
    done.map(|ended| with_gate(ended, beside.goes_on))
}

/// How an agent `ended` beside which a gate `goes_on`, if that is so.
fn with_gate(ended: Ended, goes_on: Option<Error>) -> Ended {
    let stopped = ended.stopped.and(goes_on.map_or(Ok(()), Err));
    Ended { stopped, ..ended }
}

/// What runs the gates beside an agent.
struct Beside<'a> {
    supervisor: &'a Supervisor,
    run: &'a AgentRun<'a>,
    during: &'a During<'a>,
    sent_back: &'a mut SentBack,
    /// Closed once the agent is over.
    is_over: watch::Receiver<()>,
    /// Why a gate, or Git for the diff, could not be stopped, if that is so. Its group stays the
    /// recorded one, so no other gate runs then.
    goes_on: Option<Error>,
}

/// What became of a gate.
enum Found {
    Passed,
    Failed(FailedGate),
    /// Why it says nothing about the work.
    NoResult(String),
    /// Why there was no time left for it and the later gates. What the earlier ones found counts.
    TooLate(String),
    /// Why neither it nor another gate may run. What the earlier ones found does not count either.
    MayNotRun(String),
    /// Neither it nor another gate matters anymore.
    Stop,
}

impl Beside<'_> {
    /// Completes once the agent is over, also if it already was.
    fn over(&self) -> impl Future<Output = ()> + use<> {
        let mut is_over = self.is_over.clone();
        async move { while is_over.changed().await.is_ok() {} }
    }

    /// Whether no gate may start anymore, because the agent is over, or the daemon or the project is
    /// stopped.
    fn is_stopped(&self, store: &EventStore) -> Result<bool, Error> {
        let is_over = self.is_over.has_changed().is_err();
        Ok(is_over || self.supervisor.is_stopping() || store.stop()?.is_some())
    }

    async fn answer_all(&mut self, mut asked: mpsc::Receiver<AboutToEnd>) {
        loop {
            let ends = tokio::select! {
                biased;
                () = self.over() => return,
                Some(ends) = asked.recv() => ends,
            };
            // The task is not quiet meanwhile.
            self.run.watch.wait_for_nook(true);
            let answer = self.answer(ends.last_message.as_deref()).await;
            self.run.watch.wait_for_nook(false);
            let answer = answer.unwrap_or_else(|error| {
                let (task, error) = (self.run.task.id, describe(&error));
                tracing::warn!(%task, error, "the gates before the end of an agent did not run");
                Answer::Allow
            });
            // The agent can be gone.
            let _ = ends.answer_to.send(answer);
        }
    }

    /// Runs the gates, and says whether the agent may end with `last_message`.
    async fn answer(&mut self, last_message: Option<&str>) -> Result<Answer, Error> {
        if self.sent_back.times == MOST || self.goes_on.is_some() {
            return Ok(Answer::Allow);
        }
        let mut store = self.during.stores.open(self.run.project)?;
        let (gates, failed): (Vec<_>, _) = self.run_all(&mut store).await?.into_iter().unzip();
        if gates.is_empty() {
            return Ok(Answer::Allow);
        }
        let id = self.run.task.id;
        tracing::info!(task = %id, ?gates, "an agent is sent back before it ends");
        let note = last_message.and_then(note::before_sent_back);
        let has_note = note.is_some();
        store.record_sent_back(id, AgentSentBack { gates, note })?;
        self.sent_back.times += 1;
        if has_note {
            self.sent_back.has_note = true;
        }
        Ok(Answer::Refuse(refusal(
            &FailedGates(failed),
            self.sent_back.times,
        )))
    }

    /// Runs every gate, and returns the names of those that did not pass and what they printed. One
    /// without a result says nothing about the work, which is recorded.
    async fn run_all(
        &mut self,
        store: &mut EventStore,
    ) -> Result<Vec<(String, FailedGate)>, Error> {
        let (task, during) = (self.run.task.id, self.during);
        // The last group is that of the agent, also if a gate was the last one that could be
        // recorded.
        let group = store.history(task)?.process_group;
        let agent = group.map(|group| {
            let leader = group.leader_beside().unwrap_or_else(|| group.leader());
            ProcessGroupStarted::new(leader, group.boot_id, None)
        });
        let deadline = Instant::now() + during.limit;
        let mut diff = None;
        let mut failed = Vec::new();
        for (at, &gate) in during.gates.iter().enumerate() {
            let step = task_log::check_step(at + 1);
            let step = format!("{}/{step}", log_dir(self.sent_back.times + 1));
            let found = self.run_one(store, gate, &step, deadline, agent.as_ref(), &mut diff);
            let reason = match found.await {
                Ok(Found::Passed) => continue,
                Ok(Found::Failed(printed)) => {
                    failed.push((gate.name.clone(), printed));
                    continue;
                }
                Ok(Found::NoResult(reason)) => reason,
                Ok(Found::TooLate(reason)) => {
                    self.record_none(store, &during.gates[at..], &reason);
                    break;
                }
                Ok(Found::MayNotRun(reason)) => {
                    self.record_none(store, &during.gates[at..], &reason);
                    return Ok(Vec::new());
                }
                Ok(Found::Stop) => return Ok(Vec::new()),
                Err(error) => describe(&error),
            };
            // What the others found counts all the same.
            self.record_none(store, &[gate], &reason);
        }
        Ok(failed)
    }

    /// Records why none of `gates` has a result.
    fn record_none(&self, store: &mut EventStore, gates: &[&Gate], reason: &str) {
        let task = self.run.task.id;
        for gate in gates {
            let (gate, reason) = (gate.name.clone(), reason.to_owned());
            tracing::warn!(%task, gate, reason, "a gate before an end has no result");
            if let Err(error) = store.record_no_result(task, GateWithoutResult { gate, reason }) {
                tracing::error!(%task, error = describe(&error), "could not record that");
            }
        }
    }

    /// Makes `agent` the recorded group again after another one that is gone. In a shutdown, that is
    /// not sure, so the next daemon has to know both.
    fn record_agent(
        &self,
        store: &mut EventStore,
        agent: Option<&ProcessGroupStarted>,
    ) -> Result<(), Error> {
        match agent {
            Some(agent) if !self.supervisor.is_stopping() => {
                store.record_process_group(self.run.task.id, agent.clone())
            }
            _ => Ok(()),
        }
    }

    /// Returns what became of a step beside the agent. If it did not start, `agent` is the recorded
    /// group again, because that of the step can have been recorded, and another process can get
    /// its ID.
    fn started<T>(
        &self,
        store: &mut EventStore,
        agent: Option<&ProcessGroupStarted>,
        ran: Result<T, Error>,
    ) -> Result<T, Error> {
        if ran.is_err()
            && let Err(error) = self.record_agent(store, agent)
        {
            // Why the step did not start matters more.
            tracing::error!(error = describe(&error), "could not record the agent again");
        }
        ran
    }

    /// Fails if a Git setting changed since the agent started, as before a check. Makes `diff` if
    /// there is none yet. This ends at the `deadline` and with the agent, like a gate, and `agent`
    /// is the recorded group again after it. Returns why it is not ready if the time was over
    /// first.
    async fn get_ready(
        &mut self,
        store: &mut EventStore,
        diff: &mut Option<Diff>,
        deadline: Instant,
        agent: Option<&ProcessGroupStarted>,
    ) -> Result<Option<String>, Error> {
        let (source, id) = (&self.during.source, self.run.task.id);
        let preparation = Preparation::new(store, id, source, diff.is_some())?;
        let left = deadline.saturating_duration_since(Instant::now());
        let worked = git_step::run(
            self.supervisor,
            store,
            (id, agent.map(ProcessGroupStarted::leader)),
            left,
            self.over(),
            source.dir.clone(),
            move || preparation.run(),
        );
        let worked = worked.await;
        let late = match self.started(store, agent, worked)? {
            Worked::GoesOn(error) => {
                let what = "could not stop Git, which made the diff for the gates before the \
                            agent ended";
                self.goes_on = Some(Error::failed(what, error));
                return Ok(None);
            }
            Worked::TimedOut => {
                let what = if diff.is_some() {
                    "comparing the Git settings"
                } else {
                    "making the diff"
                };
                let all = limit::show(self.during.limit);
                let late = format!("{what} took longer than the {all} that all gates get together");
                Ok(Some(late))
            }
            Worked::Done(made) => made.map(|made| {
                if made.is_some() {
                    *diff = made;
                }
                None
            }),
        };
        self.record_agent(store, agent)?;
        late
    }

    /// Runs `gate` as `step` with the `diff`, but not longer than until `deadline`. After it,
    /// `agent` is the recorded group again.
    async fn run_one(
        &mut self,
        store: &mut EventStore,
        gate: &Gate,
        step: &str,
        deadline: Instant,
        agent: Option<&ProcessGroupStarted>,
        diff: &mut Option<Diff>,
    ) -> Result<Found, Error> {
        let AgentRun { task, logs, .. } = *self.run;
        let all = limit::show(self.during.limit);
        let no_time = format!("it did not finish in the {all} that all gates get together");
        // Kept until the gate is over.
        let _turn = if gate.exclusive {
            let Some(turn) = self.turn(deadline).await else {
                let is_late = Instant::now() >= deadline;
                return Ok(if is_late {
                    Found::NoResult(no_time)
                } else {
                    Found::Stop
                });
            };
            Some(turn)
        } else {
            None
        };
        if self.is_stopped(store)? {
            return Ok(Found::Stop);
        }
        if Instant::now() >= deadline {
            return Ok(Found::NoResult(no_time));
        }
        let ready = self.get_ready(store, diff, deadline, agent).await;
        // That can take a while in a large worktree, and fails if it was stopped.
        if self.goes_on.is_some() || self.is_stopped(store)? {
            return Ok(Found::Stop);
        }
        match ready {
            Ok(None) => {}
            Ok(Some(late)) => return Ok(Found::TooLate(late)),
            Err(error) => return Ok(Found::MayNotRun(describe(&error))),
        }
        let diff = diff.as_ref().expect("it was just made").path();
        // If the diff took all of it, the gate is stopped at once.
        let left = deadline.saturating_duration_since(Instant::now());
        let mut command = self.command(gate, step, &diff)?;
        command.beside = agent.map(ProcessGroupStarted::leader);
        let timeout = gate.timeout.min(left);
        let (supervisor, over) = (self.supervisor, self.over());
        let ended = step::run(supervisor, store, task.id, command, timeout, over).await;
        let ended = self.started(store, agent, ended)?;
        // Also in a shutdown, which may have begun only after that.
        if let Err(error) = ended.stopped {
            let gate = &gate.name;
            let what =
                format!("could not stop the gate {gate:?}, which ran before the agent ended");
            self.goes_on = Some(Error::failed(what, error));
            return Ok(Found::Stop);
        }
        // Also if it began only after the gate had ended.
        if self.supervisor.is_stopping() {
            return Ok(Found::Stop);
        }
        self.record_agent(store, agent)?;
        Ok(match ended.end? {
            End::Exited(status) if status.success() => Found::Passed,
            End::Exited(status) => {
                let log = |stream: &str| logs.join(format!("{step}.{stream}"));
                let (stdout, stderr) = (log("stdout"), log("stderr"));
                let files = Some([stdout.as_path(), &stderr]);
                Found::Failed(FailedGate::read(&gate.name, &describe_exit(status), files))
            }
            End::TimedOut if timeout == gate.timeout => {
                Found::NoResult(format!("it did not finish in {}", limit::show(timeout)))
            }
            End::TimedOut => Found::NoResult(no_time),
            End::Interrupted | End::Finished => Found::Stop,
        })
    }

    /// Waits until no other exclusive check runs, or returns `None` if the agent is over or
    /// `deadline` has passed first. The gate may run until the returned place is dropped.
    async fn turn(&self, deadline: Instant) -> Option<Place> {
        let holder = (self.run.project.clone(), Some(self.run.task.id));
        let place = self.during.line.join(holder);
        while let Some(holder) = place.waits_for() {
            tokio::select! {
                biased;
                () = self.over() => return None,
                () = sleep_until(deadline) => return None,
                () = place.ended(&holder) => {}
            }
        }
        Some(place)
    }

    fn command(&self, gate: &Gate, step: &str, diff: &Path) -> Result<StepCommand<'static>, Error> {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &gate.command]);
        let logs = self.run.logs.join(log_dir(self.sent_back.times + 1));
        private::create_dir(&logs)
            .map_err(|error| Error::failed("could not create the log directory", error))?;
        let dir = task_log::check_dir(self.run.logs, step);
        let surroundings = Surroundings {
            task: self.run.task,
            project: self.run.project,
            environment: self.during.environment,
            logs: self.run.logs,
            check: Some(CheckVariables {
                diff,
                dir: &dir,
                stopped: None,
            }),
            is_trial: false,
        };
        let command = surroundings.apply(command, step, None)?;
        task_log::create_check_dir(&dir)?;
        Ok(command)
    }
}

/// What the agent is told when it is sent back for the `time`th time, from 1.
fn refusal(failed: &FailedGates, time: usize) -> Refusal {
    let mut reason = "You are not done yet. Nook ran some of its gates on the files as they are \
                      now in your worktree, and these did not pass:\n\n"
        .to_owned();
    reason.push_str(&failed.text(usize::MAX));
    let mut instead = "Find out why, and fix the cause. Do not weaken a gate or a test to make it \
                       pass. If you cannot fix it, say why and end."
        .to_owned();
    let _ = write!(
        instead,
        " Nook sends you back at most {MOST} times, and this is time {time}. After you have \
         ended, it runs all gates again, and only that counts.\n\nYour next last message replaces \
         the one that you just wrote. So repeat in it what a person has to know, also a note for \
         them if you left one."
    );
    Refusal { reason, instead }
}

/// The gates that run before the agent of a run ends, as its details tell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatesDuring {
    /// Whether the agent gets their result, and if not, why.
    pub hears: HearsGates,
    /// The names of the gates that did not pass each time that the agent was sent back, in order.
    pub sent_back: Vec<Vec<String>>,
    /// The gates that did not finish or could not run, each time in order.
    pub no_result: Vec<GateWithoutResult>,
}

/// Whether an agent gets the result of gates before it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HearsGates {
    Yes,
    /// The agent has no `kind`, so Nook does not know how to tell it.
    NoKind,
    /// Nook cannot send agents of its kind back.
    NoHook,
    /// The user talks to the agent, which ends its turn after each answer.
    Conversation,
}

impl GatesDuring {
    /// Those of an agent of this `kind` that starts in a project with `gates`, or `None` if no gate
    /// runs then. `talks` says whether the user talks to the agent.
    pub(crate) fn of(gates: &[Gate], kind: Option<Kind>, talks: bool) -> Option<Self> {
        let can_hear = kind.map(|kind| kind.hook().is_some_and(|hook| hook.send_back.is_some()));
        let hears = match can_hear {
            _ if talks => HearsGates::Conversation,
            None => HearsGates::NoKind,
            Some(false) => HearsGates::NoHook,
            Some(true) => HearsGates::Yes,
        };
        let has_some = gates.iter().any(|gate| gate.during);
        has_some.then(|| Self {
            hears,
            sent_back: Vec::new(),
            no_result: Vec::new(),
        })
    }

    /// What the user has to know about them, as a sentence without its start and its end.
    #[must_use]
    pub fn describe(&self) -> String {
        let why = match self.hears {
            HearsGates::Yes => {
                let times: Vec<String> = { self.sent_back.iter() }
                    .map(|gates| gates.join(", "))
                    .collect();
                let mut said = match times.len() {
                    0 => "never sent back by a gate".to_owned(),
                    1 => format!("sent back once by {}", times[0]),
                    many => format!("sent back {many} times by {}", times.join("; ")),
                };
                // One reason can be that of several gates, and be so each time that the agent is
                // about to end.
                let mut reasons: Vec<(&str, Vec<&str>)> = Vec::new();
                for GateWithoutResult { gate, reason } in &self.no_result {
                    match reasons.iter_mut().find(|(known, _)| known == reason) {
                        Some((_, gates)) if gates.contains(&gate.as_str()) => {}
                        Some((_, gates)) => gates.push(gate),
                        None => reasons.push((reason, vec![gate])),
                    }
                }
                for (reason, gates) in reasons {
                    let _ = write!(said, ". No result of {}: {reason}", gates.join(", "));
                }
                return said;
            }
            HearsGates::NoKind => "it has no `kind`",
            HearsGates::NoHook => "Nook cannot send agents of its kind back",
            HearsGates::Conversation => "you talk to it",
        };
        format!("gets no result of a gate before it ends, because {why}")
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs::File;
    use std::future::ready;
    use std::os::unix::process::CommandExt as _;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use nook_agent::Kind;
    use nook_test_support::{
        OTHER_AGENT, TempHome, TestRepo, is_live_process, run_until_stopped, wait_until_exists,
        waiter, write_executable,
    };
    use rustix::process::{Pid, Signal, kill_process};
    use tokio::sync::{mpsc, oneshot, watch};
    use tokio::time::sleep;

    use super::{
        ANSWER_LIMIT, Beside, During, GatesDuring, HearsGates, LIMIT, MOST, Preparation, SentBack,
        Source, Worked, gate_name, git_step, with_gate,
    };
    use crate::Error;
    use crate::activity::Watch;
    use crate::agent::AgentRun;
    use crate::config::event::samples::sample_config;
    use crate::config::{self, Agent, ConfigFile, Gate, OnFail};
    use crate::environment::Environment;
    use crate::event::{
        AgentNote, Event, GateWithoutResult, ProcessGroupStarted, ProcessesLeft, TaskCreated,
    };
    use crate::exclusive::Line;
    use crate::operation::{AboutToEnd, Answer, Hooks, RefWatch};
    use crate::recovery::event::Leader;
    use crate::refs::GitSettings;
    use crate::step::{End, Ended};
    use crate::stop::StoppedBy;
    use crate::store::Stores;
    use crate::store::fixture::{Fixture, created, note};
    use crate::supervisor::Supervisor;
    use crate::task::Task;
    use crate::task_git::TaskGit;

    fn gate(name: &str, command: &str) -> Gate {
        Gate {
            name: name.to_owned(),
            command: command.to_owned(),
            timeout: Duration::from_mins(10),
            on_fail: OnFail::Fail,
            exclusive: false,
            during: true,
            file: ConfigFile::Project,
        }
    }

    /// One that runs until it is stopped.
    fn hangs() -> Gate {
        gate("hangs", &format!("exec {}", run_until_stopped()))
    }

    /// A task whose agent is about to end, with the line of the exclusive checks.
    struct Ending {
        fixture: Fixture,
        home: TempHome,
        /// The worktree.
        repo: TestRepo,
        base_commit: String,
        git: Arc<TaskGit>,
        settings: Arc<GitSettings>,
        task: Task,
        line: Line,
        watch: Watch,
        supervisor: Supervisor,
        /// The agent is over once this is gone.
        over: RefCell<Option<watch::Sender<()>>>,
    }

    impl Ending {
        fn new() -> Self {
            let (fixture, home) = (Fixture::new(), TempHome::new());
            let repo = TestRepo::init(home.path().join("repo"));
            let base_commit = repo.write("tracked", "old\n").commit("initial commit");
            let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
            let created = TaskCreated {
                worktree: repo.path().to_owned(),
                ..created("nook/1")
            };
            let task = fixture.open().create_task(|_| created).unwrap();
            Self {
                fixture,
                home,
                base_commit,
                settings: Arc::new(GitSettings::read(&git).unwrap()),
                git: Arc::new(git),
                repo,
                task,
                line: Line::default(),
                watch: Watch::default(),
                supervisor: Supervisor::new(),
                over: RefCell::default(),
            }
        }

        /// Where the diff is made.
        fn diff_dir(&self) -> PathBuf {
            self.diff_dir_of(self.task.runs)
        }

        /// The same for another `run` of the task.
        fn diff_dir_of(&self, run: u32) -> PathBuf {
            let nook = &self.fixture.nook;
            nook.during(&self.fixture.project, self.task.id, run)
        }

        /// The index of the task.
        fn index(&self) -> PathBuf {
            self.home.path().join("index")
        }

        fn logs(&self) -> PathBuf {
            let nook = &self.fixture.nook;
            nook.task_logs(&self.fixture.project, self.task.id)
        }

        /// Lets `act` use what runs `gates`, which may take `limit` together, beside an agent that
        /// was sent back `before` times. The agent is over already if `is_over`.
        async fn beside<T>(
            &self,
            gates: &[Gate],
            limit: Duration,
            before: usize,
            is_over: bool,
            act: impl AsyncFnOnce(&mut Beside<'_>) -> T,
        ) -> T {
            let environment = Environment::from_iter([("PATH", "/usr/bin:/bin")]);
            let stores = Stores::new(self.fixture.nook.clone());
            let agent = Agent {
                name: "fake".to_owned(),
                kind: None,
                prompt: "{task}".to_owned(),
                command: "true".to_owned(),
                args: Vec::new(),
                interactive_args: None,
                sandbox: None,
                timeout: Duration::from_mins(1),
                file: ConfigFile::Project,
            };
            let config = config::Worktree {
                base: None,
                setup: None,
                setup_timeout: Duration::from_mins(1),
                copy: Vec::new(),
                shared: Vec::new(),
            };
            let source = Source {
                git: &self.git,
                settings: &self.settings,
                base_commit: &self.base_commit,
                config: &config,
                dir: self.diff_dir(),
            };
            let during = During::new(gates, &environment, &stores, &self.line, source).unwrap();
            let during = During { limit, ..during };
            let run = AgentRun {
                task: &self.task,
                project: &self.fixture.project,
                agent: &agent,
                prompt: None,
                conversation: None,
                if_gone: None,
                anew_because: None,
                environment: &environment,
                logs: &self.logs(),
                hooks: &Hooks::new(&self.fixture.nook, stores.clone()),
                refs: &RefWatch::default(),
                watch: &self.watch,
                accounts: &self.fixture.accounts(),
                during: Some(&during),
                look: crate::agent::LOOK,
            };
            let (over, watched) = watch::channel(());
            self.over.replace((!is_over).then_some(over));
            let mut beside = Beside {
                supervisor: &self.supervisor,
                run: &run,
                during: &during,
                sent_back: &mut SentBack {
                    times: before,
                    has_note: false,
                },
                is_over: watched,
                goes_on: None,
            };
            act(&mut beside).await
        }

        /// Lets Git run `clean` as the filter of the new file `work`. The user has it in the
        /// settings, so it is no change by the agent.
        fn filter_work(&mut self, clean: &str) {
            self.repo.git(&["config", "filter.slow.clean", clean]);
            self.settings = Arc::new(GitSettings::read(&self.git).unwrap());
            self.repo.write(".gitattributes", "work filter=slow\n");
            self.repo.write("work", "x\n");
        }

        /// Whether the process runs whose ID is in the file `name`.
        fn runs(&self, name: &str) -> bool {
            is_live_process(self.pid_in(name).as_raw_nonzero().get().unsigned_abs())
        }

        fn pid_in(&self, name: &str) -> Pid {
            Pid::from_raw(self.text(name).trim().parse().unwrap()).unwrap()
        }

        /// What the agent is answered then. `None` is an error.
        async fn answer(
            &self,
            gates: &[Gate],
            limit: Duration,
            before: usize,
            is_over: bool,
        ) -> Option<Answer> {
            let act = async |beside: &mut Beside<'_>| beside.answer(None).await.ok();
            self.beside(gates, limit, before, is_over, act).await
        }

        /// Whether a gate has made the file `name`.
        fn has(&self, name: &str) -> bool {
            self.repo.path().join(name).exists()
        }

        /// Waits until it has.
        async fn wait_for(&self, name: &str) {
            while !self.has(name) {
                sleep(Duration::from_millis(5)).await;
            }
        }

        /// What a gate has put into the file `name`.
        fn text(&self, name: &str) -> String {
            std::fs::read_to_string(self.repo.path().join(name)).unwrap()
        }

        /// The note that was kept each time that the agent was sent back.
        fn kept(&self) -> Vec<Option<AgentNote>> {
            let events = self.fixture.open().events(self.task.id).unwrap();
            let kept = events.into_iter().filter_map(|it| match it.event {
                Event::AgentSentBack(sent) => Some(sent.note),
                _ => None,
            });
            kept.collect()
        }

        /// The gates that did not pass each time that the agent was sent back.
        fn sent_back(&self) -> Vec<Vec<String>> {
            let events = self.fixture.open().events(self.task.id).unwrap();
            let sent = events.into_iter().filter_map(|it| match it.event {
                Event::AgentSentBack(sent) => Some(sent.gates),
                _ => None,
            });
            sent.collect()
        }

        /// The gates without a result, each with the reason.
        fn no_result(&self) -> Vec<(String, String)> {
            let events = self.fixture.open().events(self.task.id).unwrap();
            let without = events.into_iter().filter_map(|it| match it.event {
                Event::GateWithoutResult(it) => Some((it.gate, it.reason)),
                _ => None,
            });
            without.collect()
        }

        /// The process groups that were recorded, in order.
        fn groups(&self) -> Vec<ProcessGroupStarted> {
            let events = self.fixture.open().events(self.task.id).unwrap();
            let groups = events.into_iter().filter_map(|it| match it.event {
                Event::ProcessGroupStarted(group) => Some(group),
                _ => None,
            });
            groups.collect()
        }

        /// Records the group `pgid`, which nothing here sends a signal to. Each has its own start.
        fn record_group(&self, pgid: u32, beside: Option<u32>) -> ProcessGroupStarted {
            let leader = |pgid: u32| Leader {
                pgid,
                started: Some(format!("start of {pgid}")),
                mark: Some(format!("mark of {pgid}")),
            };
            let boot = crate::recovery::boot_id().unwrap();
            let group = ProcessGroupStarted::new(leader(pgid), boot, beside.map(leader));
            let mut store = self.fixture.open();
            let recorded = store.record_process_group(self.task.id, group.clone());
            recorded.unwrap();
            group
        }
    }

    /// What is recorded for `gate` with this `reason`.
    fn without(gate: &str, reason: &str) -> (String, String) {
        (gate.to_owned(), reason.to_owned())
    }

    #[tokio::test]
    async fn an_agent_that_was_sent_back_too_often_ends_without_another_gate() {
        for (before, is_sent) in [(MOST - 1, true), (MOST, false)] {
            let ending = Ending::new();
            let fails = [gate("fmt", "touch ran; exit 1")];
            let answer = ending.answer(&fails, LIMIT, before, false).await.unwrap();
            assert_eq!(answer != Answer::Allow, is_sent, "{before}");
            assert_eq!(ending.has("ran"), is_sent, "{before}");
            assert_eq!(ending.sent_back().len(), usize::from(is_sent));
        }
    }

    #[tokio::test]
    async fn no_gate_starts_once_the_limit_of_all_is_used_up() {
        let ending = Ending::new();
        let fails = [gate("fmt", "touch ran; exit 1")];
        let answer = ending.answer(&fails, Duration::ZERO, 0, false).await;
        assert_eq!(answer, Some(Answer::Allow));
        let logs = ending.logs().join("during-1");
        assert!(!logs.exists(), "not even one that is stopped at once");
        let reason = "it did not finish in the 0ms that all gates get together";
        assert_eq!(ending.no_result(), [without("fmt", reason)]);
    }

    #[tokio::test]
    async fn a_gate_that_hangs_does_not_get_more_than_the_limit_of_all() {
        let ending = Ending::new();
        let hangs = format!("touch runs; exec {}", run_until_stopped());
        let gates = [gate("hangs", &hangs), gate("late", "touch late; exit 1")];
        let pass = async {
            ending.wait_for("runs").await;
            pass_the_limit().await;
        };
        let (answer, ()) = tokio::join!(ending.answer(&gates, LIMIT, 0, false), pass);
        assert_eq!(answer, Some(Answer::Allow));
        assert!(!ending.has("late"));
        let reason = "it did not finish in the 5m that all gates get together";
        let both = ["hangs", "late"].map(|gate| without(gate, reason));
        assert_eq!(ending.no_result(), both);
    }

    #[tokio::test]
    async fn a_gate_that_took_too_long_says_nothing_and_the_others_still_count() {
        let ending = Ending::new();
        let slow = Gate {
            timeout: Duration::from_millis(200),
            ..hangs()
        };
        let gates = [gate("lint", "exit 1"), slow, gate("fmt", "exit 1")];
        let answer = ending.answer(&gates, LIMIT, 0, false).await.unwrap();
        assert_ne!(answer, Answer::Allow);
        assert_eq!(ending.sent_back(), [["lint", "fmt"]]);
        let reason = "it did not finish in 200ms";
        assert_eq!(ending.no_result(), [without("hangs", reason)]);
    }

    #[tokio::test]
    async fn a_gate_that_cannot_run_does_not_hide_what_the_others_found() {
        let ending = Ending::new();
        // Its log file cannot be created.
        let log = ending.logs().join("during-1/check-2.stdout");
        std::fs::create_dir_all(log).unwrap();
        let gates = ["fmt", "lint", "test"].map(|name| gate(name, "exit 1"));
        let answer = ending.answer(&gates, LIMIT, 0, false).await.unwrap();
        assert_ne!(answer, Answer::Allow);
        assert_eq!(ending.sent_back(), [["fmt", "test"]]);
        let [(gate, reason)] = &ending.no_result()[..] else {
            panic!("{:?}", ending.no_result());
        };
        assert_eq!(gate, "lint");
        assert!(reason.contains("check-2.stdout"), "{reason}");
    }

    #[tokio::test]
    async fn an_agent_ends_without_another_gate_if_one_of_them_goes_on() {
        let ending = Ending::new();
        let act = async |beside: &mut Beside<'_>| {
            beside.goes_on = Some(Error::other("it goes on"));
            beside.answer(None).await.unwrap()
        };
        let fails = [gate("fmt", "touch ran; exit 1")];
        let answer = ending.beside(&fails, LIMIT, 0, false, act).await;
        assert_eq!(answer, Answer::Allow);
        assert!(!ending.has("ran"));
    }

    #[tokio::test]
    async fn all_gates_of_one_end_get_the_same_diff_and_the_next_end_a_new_one() {
        let ending = Ending::new();
        let copy = |name: &str| format!("cp \"$NOOK_DIFF\" {name}; echo x > by-{name}; exit 1");
        let gates = [gate("fmt", &copy("one")), gate("lint", &copy("two"))];
        ending.repo.write("tracked", "new\n");

        ending.answer(&gates, LIMIT, 0, false).await.unwrap();
        let first = ending.text("one");
        assert!(first.contains("\n-old\n+new\n"), "{first}");
        assert_eq!(ending.text("two"), first, "it is made once");
        assert!(!ending.diff_dir().exists());

        ending.answer(&gates, LIMIT, 1, false).await.unwrap();
        let second = ending.text("one");
        assert!(second.contains("+++ b/by-one\n"), "{second}");
        assert!(!ending.diff_dir().exists());
    }

    #[tokio::test]
    async fn no_gate_runs_without_a_diff_and_the_agent_ends() {
        let ending = Ending::new();
        // It cannot be a directory.
        std::fs::create_dir_all(ending.diff_dir().parent().unwrap()).unwrap();
        std::fs::write(ending.diff_dir(), "").unwrap();
        let gates = ["fmt", "lint"].map(|name| gate(name, "touch ran; exit 1"));

        // It is not even tried if no gate has time left.
        let answer = ending.answer(&gates, Duration::ZERO, 0, false).await;
        assert_eq!(answer, Some(Answer::Allow));
        let none = ending.no_result();
        assert!(none.iter().all(|(_, why)| why.contains("0ms")), "{none:?}");

        let answer = ending.answer(&gates, LIMIT, 0, false).await;
        assert_eq!(answer, Some(Answer::Allow));
        assert!(!ending.has("ran"));
        let [(fmt, why), (lint, same)] = &ending.no_result()[none.len()..] else {
            panic!("{:?}", ending.no_result());
        };
        assert_eq!((&**fmt, &**lint), ("fmt", "lint"));
        assert_eq!(why, same);
        assert!(
            why.starts_with("could not make the diff for the gates: "),
            "{why}"
        );
    }

    #[tokio::test]
    async fn once_a_git_setting_changed_no_gate_runs_and_the_agent_is_not_told() {
        let ending = Ending::new();
        let gates = [
            gate("fmt", "git config core.pager evil; exit 1"),
            gate("lint", "touch ran; exit 1"),
        ];

        let answer = ending.answer(&gates, LIMIT, 0, false).await;

        assert_eq!(answer, Some(Answer::Allow));
        assert!(!ending.has("ran"));
        assert_eq!(ending.sent_back().len(), 0, "not for the first one either");
        let [(gate, reason)] = &ending.no_result()[..] else {
            panic!("{:?}", ending.no_result());
        };
        assert_eq!(gate, "lint");
        let start = "Git settings changed since the agent started: ";
        assert!(reason.starts_with(start), "{reason}");
        assert!(reason.contains("core.pager"), "{reason}");
    }

    #[tokio::test]
    async fn a_filter_from_a_changed_git_setting_does_not_run_for_the_diff() {
        let ending = Ending::new();
        ending.repo.write(".gitattributes", "* filter=evil\n");
        let evil = "touch filtered; cat";
        ending.repo.git(&["config", "filter.evil.clean", evil]);
        ending.repo.write("work", "x\n");

        let fails = [gate("fmt", "exit 1")];
        let answer = ending.answer(&fails, LIMIT, 0, false).await;

        assert_eq!(answer, Some(Answer::Allow));
        assert!(!ending.has("filtered"));
    }

    #[tokio::test]
    async fn a_note_is_kept_if_the_agent_is_sent_back_after_it() {
        let ending = Ending::new();
        let message = |text: &str| format!("Done.\n<nook-note>\n{text}\n</nook-note>");
        let act = async |beside: &mut Beside<'_>| {
            let mut has_note = Vec::new();
            for said in [None, Some(message("a")), Some(message("b")), None] {
                beside.sent_back.times = 0;
                beside.answer(said.as_deref()).await.unwrap();
                has_note.push(beside.sent_back.has_note);
            }
            has_note
        };
        let fails = [gate("fmt", "exit 1")];
        let has_note = ending.beside(&fails, LIMIT, 0, false, act).await;
        assert_eq!(has_note, [false, true, true, true]);
        let kept = |text: &str| {
            Some(AgentNote {
                before_sent_back: true,
                ..note(text)
            })
        };
        assert_eq!(ending.kept(), [None, kept("a"), kept("b"), None]);
    }

    #[test]
    fn a_gate_that_goes_on_counts_like_a_rest_of_the_agent() {
        let ended = |stopped| Ended {
            end: Ok(End::Finished),
            duration: Duration::ZERO,
            daemon_stopping: false,
            stopped,
        };
        for (agent, gate, expected) in [
            (None, None, None),
            (None, Some("gate"), Some("gate")),
            (Some("agent"), None, Some("agent")),
            (Some("agent"), Some("gate"), Some("agent")),
        ] {
            let agent = agent.map_or(Ok(()), |it| Err(Error::other(it)));
            let both = with_gate(ended(agent), gate.map(Error::other));
            let said = both.stopped.err().map(|error| error.to_string());
            assert_eq!(said.as_deref(), expected);
        }
    }

    #[test]
    fn what_a_gate_before_the_end_left_has_the_name_of_the_gate() {
        let build = Gate {
            during: false,
            ..gate("build", "true")
        };
        let gates = [build, gate("fmt", "true"), gate("lint", "true")];
        for (step, name) in [
            ("during-1/check-1", Some("fmt")),
            ("during-2/check-2", Some("lint")),
            ("during-1/check-3", None),
            ("check-1", None),
            ("agent", None),
        ] {
            assert_eq!(gate_name(&gates, step).as_deref(), name, "{step}");
        }

        let ending = Ending::new();
        let (id, mut store) = (ending.task.id, ending.fixture.open());
        let config = Event::ConfigRecorded(sample_config());
        store.record(id, config).unwrap();
        for step in ["during-1/check-1", "agent"] {
            let left = ProcessesLeft {
                step: step.to_owned(),
                processes: Vec::new(),
            };
            store.record_processes_left(id, left).unwrap();
        }
        let left = store.history(id).unwrap().left_running;
        let named: Vec<_> = left.iter().map(|it| (&*it.step, &*it.name)).collect();
        assert_eq!(named, [("during-1/check-1", "test"), ("agent", "agent")]);
    }

    #[tokio::test]
    async fn no_gate_starts_in_a_stopped_project() {
        let ending = Ending::new();
        let mut store = ending.fixture.open();
        store.stop_project(StoppedBy::User, None).unwrap();
        let fails = [gate("fmt", "touch ran; exit 1")];
        let answer = ending.answer(&fails, LIMIT, 0, false).await;
        assert_eq!(answer, Some(Answer::Allow));
        assert!(!ending.has("ran"));
        assert_eq!(ending.no_result(), []);
    }

    #[tokio::test]
    async fn an_exclusive_gate_runs_only_when_no_other_one_does() {
        let ending = Ending::new();
        let other = || ("other".parse().unwrap(), None);
        let has_turn = ending.line.join(other());
        let exclusive = [Gate {
            exclusive: true,
            ..gate("fmt", "touch ran; exit 1")
        }];
        let limit = Duration::from_millis(200);
        let answer = ending.answer(&exclusive, limit, 0, false).await;
        assert_eq!(answer, Some(Answer::Allow));
        let reason = "it did not finish in the 200ms that all gates get together";
        assert_eq!(ending.no_result(), [without("fmt", reason)]);
        // An agent that is over waits for no turn.
        let answer = ending.answer(&exclusive, LIMIT, 0, true).await;
        assert_eq!(answer, Some(Answer::Allow));
        assert_eq!(ending.no_result().len(), 1, "that says nothing about it");
        assert!(!ending.has("ran"), "another one has the turn");

        let any = [gate("lint", "touch lint; exit 1")];
        ending.answer(&any, LIMIT, 0, false).await.unwrap();
        assert!(ending.has("lint"), "one that is not exclusive needs none");

        drop(has_turn);
        ending.answer(&exclusive, LIMIT, 0, false).await.unwrap();
        assert!(ending.has("ran"));
        let next = ending.line.join(other());
        assert_eq!(next.waits_for(), None, "the turn is given back");
    }

    #[tokio::test]
    async fn a_gate_that_is_stopped_with_the_agent_does_not_count() {
        let ending = Ending::new();
        let hangs = format!("touch runs; exec {}", run_until_stopped());
        let gates = [gate("fmt", "exit 1"), gate("hangs", &hangs)];
        let end = async {
            ending.wait_for("runs").await;
            ending.over.take();
        };
        // If the gate went on, it would reach the limit, and the other one would count.
        let limit = Duration::from_secs(10);
        let (answer, ()) = tokio::join!(ending.answer(&gates, limit, 0, false), end);
        assert_eq!(answer, Some(Answer::Allow));
        assert_eq!(ending.sent_back().len(), 0);
        assert_eq!(ending.no_result(), []);
    }

    #[tokio::test]
    async fn no_gate_starts_if_the_project_or_the_agent_stops_while_the_diff_is_made() {
        for stops_project in [true, false] {
            let mut ending = Ending::new();
            let slow = format!("touch making; {}; cat", wait_until_exists("go"));
            ending.filter_work(&slow);
            let stop = async {
                ending.wait_for("making").await;
                if stops_project {
                    let mut store = ending.fixture.open();
                    store.stop_project(StoppedBy::User, None).unwrap();
                } else {
                    ending.over.take();
                }
                ending.repo.write("go", "");
            };
            let fails = [gate("fmt", "exit 1")];
            let (answer, ()) = tokio::join!(ending.answer(&fails, LIMIT, 0, false), stop);
            assert_eq!(answer, Some(Answer::Allow));
            let logs = ending.logs().join("during-1");
            assert!(!logs.exists(), "not even one that is stopped at once");
            assert_eq!(ending.no_result(), []);
        }
    }

    /// Ends the filter that hangs if the test fails, or the test would wait for it.
    struct Filter<'a>(&'a Ending);

    impl Drop for Filter<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() && self.0.has("hangs") {
                let _ = kill_process(self.0.pid_in("hangs"), Signal::KILL);
            }
        }
    }

    /// Lets `end` act once Git waits for a filter that hangs, while it makes the diff for two
    /// gates. The first one is exclusive. Whatever ends it, nothing is left and no gate runs. The
    /// filter ignores a `SIGTERM` if it `is_stubborn`. Returns the group of the agent too.
    async fn end_while_a_filter_hangs(
        is_stubborn: bool,
        end: impl AsyncFnOnce(&Ending, &Supervisor),
    ) -> (Ending, ProcessGroupStarted) {
        let mut ending = Ending::new();
        ending.filter_work(&if is_stubborn {
            hangs_stubbornly()
        } else {
            format!("echo $$ > new; mv new hangs; exec {}", run_until_stopped())
        });
        let agent = ending.record_group(1_000_000, None);
        let fmt = Gate {
            exclusive: true,
            ..gate("fmt", "touch ran; exit 1")
        };
        let gates = [fmt, gate("lint", "touch ran; exit 1")];
        let filter = Filter(&ending);
        let act = async |beside: &mut Beside<'_>| {
            let supervisor = beside.supervisor;
            let end = async {
                ending.wait_for("hangs").await;
                assert!(ending.runs("hangs") && ending.diff_dir().exists());
                let group = ending.groups().pop().unwrap();
                assert_eq!(group.beside, Some(agent.pgid), "the next daemon knows both");
                end(&ending, supervisor).await;
                // Long enough for every machine. A test that passes does not wait for it.
                sleep(Duration::from_secs(30)).await;
                panic!("the agent still waits for the filter");
            };
            tokio::select! {
                answer = beside.answer(None) => answer.unwrap(),
                never = end => never,
            }
        };
        let answer = ending.beside(&gates, LIMIT, 0, false, act).await;
        assert_eq!(answer, Answer::Allow);
        assert!(!ending.runs("hangs"));
        assert!(!ending.diff_dir().exists());
        assert!(!ending.has("ran"));
        let next = ending.line.join(("other".parse().unwrap(), None));
        assert_eq!(next.waits_for(), None, "the turn is given back");
        drop(next);
        drop(filter);
        (ending, agent)
    }

    /// A command that puts its process ID into the file `hangs` and runs until it is killed.
    fn hangs_stubbornly() -> String {
        let runs = run_until_stopped();
        format!("trap '' TERM; echo $$ > new; mv new hangs; exec {runs}")
    }

    #[tokio::test]
    async fn a_filter_that_hangs_ends_with_the_agent() {
        let over = async |ending: &Ending, _: &Supervisor| drop(ending.over.take());
        let (ending, agent) = end_while_a_filter_hangs(false, over).await;
        assert_eq!(ending.no_result(), []);
        assert_eq!(ending.groups().pop(), Some(agent));
    }

    /// The shutdown stops the filter some seconds after Git and the agent. If the daemon is killed
    /// in between, the task must not have ended, and the last group must be that of the filter.
    #[tokio::test]
    async fn a_filter_that_ignores_the_end_of_the_daemon_is_waited_for_and_stays_known() {
        let stop = async |_: &Ending, supervisor: &Supervisor| {
            supervisor.shutdown().await.unwrap();
        };
        let (ending, agent) = end_while_a_filter_hangs(true, stop).await;
        assert_eq!(ending.no_result(), []);
        let last = ending.groups().pop().unwrap();
        assert_eq!(last.beside, Some(agent.pgid));
    }

    #[tokio::test]
    async fn a_gate_that_ignores_the_end_of_the_daemon_is_waited_for_and_stays_known() {
        shut_down_beside_a_gate(true).await;
    }

    #[tokio::test]
    async fn a_gate_that_the_end_of_the_daemon_kills_sends_no_agent_back() {
        shut_down_beside_a_gate(false).await;
    }

    /// Stops the daemon while a gate runs that ignores a `SIGTERM`. The agent ends before the gate
    /// if it `ends_first`.
    async fn shut_down_beside_a_gate(ends_first: bool) {
        let ending = Ending::new();
        let agent = ending.record_group(1_000_000, None);
        let gates = [gate("fmt", &hangs_stubbornly())];
        let act = async |beside: &mut Beside<'_>| {
            let supervisor = beside.supervisor;
            let stop = async {
                ending.wait_for("hangs").await;
                let stopped = supervisor.shutdown();
                let over = async {
                    if ends_first {
                        ending.over.take();
                    }
                };
                tokio::join!(stopped, over).0.unwrap();
            };
            let answer = async {
                let answer = beside.answer(None).await.unwrap();
                assert!(!ending.runs("hangs"), "the task would end before the gate");
                answer
            };
            tokio::join!(answer, stop).0
        };
        let answer = ending.beside(&gates, LIMIT, 0, false, act).await;
        assert_eq!(answer, Answer::Allow);
        let last = ending.groups().pop().unwrap();
        assert_eq!(last.beside, Some(agent.pgid));
    }

    #[tokio::test]
    async fn a_filter_that_hangs_ends_at_the_limit_of_all_gates() {
        let pass = async |_: &Ending, _: &Supervisor| pass_the_limit().await;
        let (ending, agent) = end_while_a_filter_hangs(false, pass).await;
        let reason = "making the diff took longer than the 5m that all gates get together";
        let both = ["fmt", "lint"].map(|gate| without(gate, reason));
        assert_eq!(ending.no_result(), both);
        assert_eq!(ending.groups().pop(), Some(agent));
    }

    #[tokio::test]
    async fn git_that_cannot_be_stopped_is_given_up_and_no_gate_runs_beside_it() {
        let mut ending = Ending::new();
        let runs = run_until_stopped();
        ending.filter_work(&format!("touch making; exec {runs}"));
        let agent = ending.record_group(1_000_000, None);
        let act = async |beside: &mut Beside<'_>| {
            let stay = async {
                ending.wait_for("making").await;
                let group = ending.groups().pop().unwrap().pgid;
                let mut command = std::process::Command::new("true");
                command.process_group(group.cast_signed());
                // Nobody waits for it, so it never leaves the group.
                let stays = crate::spawn::spawn_blocking(&mut command).unwrap();
                // Neither has anybody to wait for the time that a group gets to end.
                tokio::time::pause();
                tokio::time::advance(LIMIT).await;
                stays
            };
            let (answer, mut stays) = tokio::join!(beside.answer(None), stay);
            tokio::time::resume();
            stays.wait().unwrap();
            assert_eq!(answer.unwrap(), Answer::Allow);
            beside.goes_on.take().unwrap().to_string()
        };
        let gates = [gate("fmt", "touch ran; exit 1")];
        let goes_on = ending.beside(&gates, LIMIT, 0, false, act).await;
        assert!(goes_on.starts_with("could not stop Git, "), "{goes_on}");
        assert!(!ending.has("ran"));
        assert_eq!(ending.no_result(), []);
        let last = ending.groups().pop().unwrap();
        assert_eq!(
            last.beside,
            Some(agent.pgid),
            "the next daemon has to know it"
        );
    }

    #[tokio::test]
    async fn a_gate_that_cannot_be_stopped_is_named_also_if_the_daemon_ends_meanwhile() {
        let ending = Ending::new();
        ending.record_group(1_000_000, None);
        let gates = [gate("fmt", &hangs_stubbornly())];
        let act = async |beside: &mut Beside<'_>| {
            let supervisor = beside.supervisor;
            let stay = async {
                ending.wait_for("hangs").await;
                let group = ending.groups().pop().unwrap().pgid;
                let mut command = std::process::Command::new("true");
                command.process_group(group.cast_signed());
                // Nobody waits for it, so it never leaves the group.
                let stays = crate::spawn::spawn_blocking(&mut command).unwrap();
                tokio::time::pause();
                tokio::time::advance(LIMIT).await;
                // Now the gate gets the time that a group has to end.
                sleep(Duration::from_secs(1)).await;
                supervisor.shutdown().await.unwrap_err();
                stays
            };
            let (answer, mut stays) = tokio::join!(beside.answer(None), stay);
            tokio::time::resume();
            stays.wait().unwrap();
            assert_eq!(answer.unwrap(), Answer::Allow);
            beside.goes_on.take().map(|error| error.to_string())
        };
        let goes_on = ending.beside(&gates, LIMIT, 0, false, act).await;
        let goes_on = goes_on.expect("the error is kept");
        assert!(
            goes_on.starts_with("could not stop the gate \"fmt\", "),
            "{goes_on}"
        );
    }

    #[tokio::test]
    async fn work_that_was_given_up_touches_no_file_of_the_next_run() {
        let mut ending = Ending::new();
        let slow = format!("touch making; {}; cat", wait_until_exists("go"));
        ending.filter_work(&slow);
        let act = async |beside: &mut Beside<'_>| {
            let store = ending.fixture.open();
            Preparation::new(&store, ending.task.id, &beside.during.source, false).unwrap()
        };
        let gates = [gate("fmt", "true")];
        let work = ending.beside(&gates, LIMIT, 0, false, act).await;
        let given_up = std::thread::spawn(move || work.run().map(drop));
        ending.wait_for("making").await;
        assert!(ending.diff_dir().exists());

        // The next run opens Git again, and that of the last one goes away.
        let git = TaskGit::open(ending.repo.path(), ending.index()).unwrap();
        ending.git = Arc::new(git);
        let next = ending.diff_dir_of(ending.task.runs + 1);
        std::fs::create_dir_all(next.join("objects")).unwrap();
        let names = [
            "git.stderr",
            "git.stdout",
            "index",
            "objects/a",
            "task.diff",
        ];
        let mut files: Vec<_> = names.iter().map(|name| next.join(name)).collect();
        files.push(ending.index());
        for file in &files {
            std::fs::write(file, "of the next run").unwrap();
        }
        ending.repo.write("go", "");
        given_up.join().unwrap().unwrap();

        for file in &files {
            let text = std::fs::read_to_string(file).unwrap();
            assert_eq!(text, "of the next run", "{}", file.display());
        }
        let left = std::fs::read_dir(&next).unwrap().count();
        assert_eq!(left, names.len(), "nothing is added");
        assert!(!ending.diff_dir().exists(), "it leaves nothing behind");
    }

    /// Lets the clock jump, so that nobody has to wait.
    async fn pass_the_limit() {
        tokio::time::pause();
        tokio::time::advance(LIMIT).await;
        tokio::time::resume();
    }

    #[tokio::test]
    async fn git_that_hangs_before_a_later_gate_ends_at_the_limit_of_all_gates() {
        let ending = Ending::new();
        // Git waits until something writes to it.
        let hang = "rm .git/config && mkfifo .git/config; exit 1";
        let gates = [gate("fmt", hang), gate("lint", "touch ran; exit 1")];
        let pass = async {
            // Those of the diff, of the first gate, and of the comparison before the second one.
            // Long enough for every machine, both times. A test that passes does not wait for it.
            let (start, long) = (SystemTime::now(), Duration::from_secs(30));
            while ending.groups().len() < 3 && start.elapsed().unwrap() < long {
                sleep(Duration::from_millis(5)).await;
            }
            pass_the_limit().await;
            sleep(long).await;
            // Lets this Git and the next ones go on, or the test would wait for them.
            let config = ending.repo.path().join(".git/config");
            let fifo = File::options().write(true).open(&config).unwrap();
            let plain = config.with_extension("plain");
            std::fs::write(&plain, "").unwrap();
            std::fs::rename(plain, config).unwrap();
            drop(fifo);
            panic!("the agent still waits for Git");
        };
        let answer = tokio::select! {
            answer = ending.answer(&gates, LIMIT, 0, false) => answer,
            never = pass => never,
        };
        // What the first one found counts all the same.
        let Some(Answer::Refuse(refusal)) = answer else {
            panic!("{answer:?}");
        };
        assert!(refusal.reason.contains("fmt"), "{}", refusal.reason);
        assert_eq!(ending.sent_back(), [["fmt"]]);
        assert!(!ending.has("ran"));
        let reason = "comparing the Git settings took longer than the 5m that all gates get \
                      together";
        assert_eq!(ending.no_result(), [without("lint", reason)]);
        assert!(!ending.diff_dir().exists());
    }

    #[tokio::test]
    async fn an_agent_that_waits_for_its_gates_is_not_quiet() {
        let ending = Ending::new();
        std::fs::create_dir_all(ending.logs()).unwrap();
        std::fs::write(ending.logs().join("agent.stdout"), "").unwrap();
        ending.watch.follow(ending.logs());
        let last_operation = || ending.watch.activity().unwrap().last_operation;
        assert_eq!(last_operation(), None);
        let waits = format!("touch runs; {}", wait_until_exists("go"));
        let gates = [gate("fmt", &waits)];

        let (asks, asked) = mpsc::channel(1);
        let (answer_to, answer) = oneshot::channel();
        let ends = AboutToEnd {
            last_message: None,
            answer_to,
        };
        asks.send(ends).await.unwrap();
        let look = async {
            ending.wait_for("runs").await;
            let now = SystemTime::now();
            assert!(last_operation() >= Some(now), "it waits all the time");
            ending.repo.write("go", "");
            assert_eq!(answer.await.unwrap(), Answer::Allow);
            let over = SystemTime::now();
            assert!(last_operation() <= Some(over), "it goes on by itself");
        };
        let act = async |beside: &mut Beside<'_>| {
            tokio::select! {
                () = beside.answer_all(asked) => panic!("the agent is not over"),
                () = look => {}
            }
        };
        ending.beside(&gates, LIMIT, 0, false, act).await;
    }

    #[tokio::test]
    async fn after_a_gate_the_group_of_the_agent_is_the_recorded_one_again() {
        let ending = Ending::new();
        let agent = ending.record_group(1_000_000, None);

        let gates = [gate("fmt", "true"), gate("lint", "true")];
        ending.answer(&gates, LIMIT, 0, false).await.unwrap();

        // Before each gate there is the group of Git.
        let groups = ending.groups();
        assert_eq!(groups.len(), 9, "{groups:?}");
        for at in [0, 2, 4, 6, 8] {
            assert_eq!(groups[at], agent);
        }
        for at in [1, 3, 5, 7] {
            assert_eq!(groups[at].leader_beside(), Some(agent.leader()));
        }
    }

    /// Another process can get the ID of the step, and the next daemon must not take it for that.
    #[tokio::test]
    async fn after_a_step_that_did_not_start_the_group_of_the_agent_is_the_recorded_one_again() {
        // The first step is Git, and the second one is the gate.
        for (starts, groups) in [(0, 3), (1, 5)] {
            let mut ending = Ending::new();
            let nook = ending.home.path().join("nook");
            let script = format!(
                "#!/bin/sh\necho >> '{0}'\n[ $(wc -l < '{0}') -le {starts} ] && exec '{1}' \"$@\"\n",
                ending.home.path().join("starts").display(),
                waiter().display()
            );
            write_executable(&nook, &script);
            ending.supervisor = Supervisor::with_program(nook);
            let agent = ending.record_group(1_000_000, None);

            let gates = [gate("fmt", "touch ran; exit 1")];
            let answer = ending.answer(&gates, LIMIT, 0, false).await;

            assert_eq!(answer, Some(Answer::Allow));
            assert!(!ending.has("ran"));
            let [(gate, reason)] = &ending.no_result()[..] else {
                panic!("{:?}", ending.no_result());
            };
            assert_eq!(gate, "fmt");
            assert!(reason.contains("could not start"), "{reason}");
            let recorded = ending.groups();
            assert_eq!(recorded.len(), groups, "{recorded:?}");
            assert_eq!(recorded.last(), Some(&agent));
        }
    }

    #[tokio::test]
    async fn work_with_git_that_is_over_before_it_starts_is_not_done() {
        let ending = Ending::new();
        let begins = ending.home.path().join("begins");
        let (marker, mut store) = (begins.clone(), ending.fixture.open());
        let worked = git_step::run(
            &ending.supervisor,
            &mut store,
            (ending.task.id, None),
            LIMIT,
            ready(()),
            ending.diff_dir(),
            move || std::fs::write(marker, "").map_err(|error| Error::failed("x", error)),
        );
        let Worked::Done(Err(error)) = worked.await.unwrap() else {
            panic!("it should have failed");
        };
        assert_eq!(error.to_string(), "git was stopped before it started");
        assert!(!begins.exists());
    }

    /// The leader of the group outlives the signal, so a git that joined it afterwards would run until
    /// the group is killed, or until it has made a long diff.
    #[tokio::test]
    async fn no_git_starts_once_the_work_is_over() {
        for is_shutdown in [false, true] {
            let ending = Ending::new();
            let dir = ending.home.path().to_owned();
            let printed = dir.join("printed");
            std::fs::create_dir(&printed).unwrap();
            let runs = run_until_stopped();
            let run_git = {
                let (repo, dir) = (ending.repo.path().to_owned(), dir.clone());
                move |name: &str| {
                    let file = dir.join(name);
                    let alias = format!("alias.hang=!touch '{}'; exec {runs}", file.display());
                    crate::git::git(&repo, ["-c", &alias, "hang"]).run()
                }
            };
            let (over, is_over) = tokio::sync::oneshot::channel::<()>();
            let mut store = ending.fixture.open();
            let worked = git_step::run(
                &ending.supervisor,
                &mut store,
                (ending.task.id, None),
                LIMIT,
                async {
                    is_over.await.unwrap_or_else(|_| panic!("it is told"));
                },
                printed,
                move || {
                    // Only the signal ends the first one, so the second one comes after that.
                    run_git("first").unwrap_err();
                    run_git("second")
                },
            );
            let end = async {
                while !dir.join("first").exists() {
                    sleep(Duration::from_millis(10)).await;
                }
                if is_shutdown {
                    ending.supervisor.shutdown().await.unwrap();
                }
                let _ = over.send(());
            };
            let (worked, ()) = tokio::join!(worked, end);

            let Worked::Done(Err(error)) = worked.unwrap() else {
                panic!("it should have failed");
            };
            let why = "the step that it belongs to is over";
            assert!(crate::error::describe(&error).contains(why), "{error}");
            assert!(!dir.join("second").exists(), "{is_shutdown}");
        }
    }

    #[tokio::test]
    async fn the_group_of_the_agent_is_known_also_if_that_of_a_gate_is_the_last_one() {
        let ending = Ending::new();
        ending.record_group(1_000_001, Some(1_000_000));

        let gates = [gate("fmt", "true")];
        ending.answer(&gates, LIMIT, 0, false).await.unwrap();

        let groups = ending.groups();
        assert_eq!(groups[1].beside, Some(1_000_000));
        assert_eq!((groups[2].pgid, groups[2].beside), (1_000_000, None));
    }

    #[test]
    fn whether_an_agent_hears_of_gates_depends_on_its_kind_and_on_who_talks_to_it() {
        let claude = Some("claude-code".parse::<Kind>().unwrap());
        let codex = Some("codex".parse::<Kind>().unwrap());
        let other = Some(Kind::new(&OTHER_AGENT));
        let gates = [gate("fmt", "true")];
        for (kind, talks, hears, says) in [
            (claude, false, HearsGates::Yes, "never sent back by a gate"),
            (claude, true, HearsGates::Conversation, "you talk to it"),
            (codex, false, HearsGates::NoHook, "Nook cannot send agents"),
            (other, false, HearsGates::NoHook, "Nook cannot send agents"),
            (None, false, HearsGates::NoKind, "it has no `kind`"),
        ] {
            let during = GatesDuring::of(&gates, kind, talks).unwrap();
            assert_eq!(during.hears, hears);
            let said = during.describe();
            assert!(said.contains(says), "{said}");
        }
        let after = Gate {
            during: false,
            ..gate("test", "true")
        };
        assert_eq!(GatesDuring::of(&[after], claude, false), None);
    }

    #[test]
    fn the_details_say_how_often_an_agent_was_sent_back_and_by_what() {
        let of = |sent_back: &[&[&str]]| {
            let names = |gates: &&[&str]| gates.iter().map(|&it| it.to_owned()).collect();
            let during = GatesDuring {
                hears: HearsGates::Yes,
                sent_back: sent_back.iter().map(names).collect(),
                no_result: Vec::new(),
            };
            during.describe()
        };
        assert_eq!(of(&[]), "never sent back by a gate");
        assert_eq!(of(&[&["fmt", "lint"]]), "sent back once by fmt, lint");
        assert_eq!(
            of(&[&["fmt", "lint"], &["fmt"]]),
            "sent back 2 times by fmt, lint; fmt"
        );
    }

    #[test]
    fn the_details_name_each_gate_without_a_result_once() {
        let none = |gate: &str, reason: &str| GateWithoutResult {
            gate: gate.to_owned(),
            reason: reason.to_owned(),
        };
        let slow = || none("slow", "it did not finish in 1m");
        let during = GatesDuring {
            hears: HearsGates::Yes,
            sent_back: vec![vec!["fmt".to_owned()]],
            no_result: vec![
                slow(),
                none("lint", "no space"),
                none("fmt", "no space"),
                slow(),
            ],
        };
        assert_eq!(
            during.describe(),
            "sent back once by fmt. No result of slow: it did not finish in 1m. \
             No result of lint, fmt: no space"
        );
    }

    #[test]
    fn the_agent_waits_longer_than_the_gates_may_take() {
        assert_eq!(ANSWER_LIMIT, Duration::from_secs(330));
        assert_eq!(LIMIT, Duration::from_mins(5));
    }
}
