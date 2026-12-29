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
pub(crate) mod git_step;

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
            (id, "during-diff", agent.map(ProcessGroupStarted::leader)),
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
mod tests;
