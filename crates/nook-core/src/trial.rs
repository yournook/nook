//! Trying the setup and the gates of a project once, before a task needs them.
//!
//! A gate that does not pass on the unchanged code fails every task, and it looks as if the
//! agent had made the mistake. A trial finds this out when a project is added.
//!
//! It runs the commands as those of a task: in a worktree of its own, with the copied and
//! linked files, `[env]`, the limits of time, and the turn of an exclusive gate. The commit
//! is the one that the working tree of the user has checked out, and the `nook.toml` is the
//! one that is written there, because it is not committed yet.
//!
//! A trial is no task, so it leaves nothing behind. Its worktree is on no branch. What it
//! records is in a data directory of its own, [`NookDir::trial`], which is deleted at the end
//! together with the worktree. If the daemon crashes meanwhile, the next one finds the process
//! group there, stops it, and deletes both. `NOOK_TASK_ID` is 0, which no task has. Only its
//! temporary files stay while a server that it started needs them, see `trial/left.rs`.
//!
//! Unlike the checks of a task, all gates run, also after one that did not pass, so that the
//! user hears of every problem at once. After a setup that fails, only the teardown runs.

pub(crate) mod left;
pub(crate) mod protocol;

use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::task::spawn_blocking;

pub use protocol::{EndedStep, StepFailure, TrialProgress, TrialStep};

use crate::Error;
use crate::check;
use crate::config::{self, Config, Gate};
use crate::environment::{CheckVariables, Environment};
use crate::error::{describe, describe_exit};
use crate::event::{LeftProcess, OtherTask, TaskCreated, WaitsFor, WorktreePrepared};
use crate::exclusive::{Line, Place};
use crate::git::git;
use crate::limit;
use crate::lock::ProjectLock;
use crate::note;
use crate::paths::NookDir;
use crate::private;
use crate::project::{self, Project, ProjectName, Registry};
use crate::protocol::{ErrorCode, Response};
use crate::room;
use crate::step::{self, End, Surroundings};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::Task;
use crate::task_dir::Whose;
use crate::task_log::{self, check_step};
use crate::transition::Trigger;
use crate::worktree;
use crate::worktree::rest::{self, Keeper};

/// How many lines of the end of each output a failed step shows.
const SHOWN_LINES: usize = 20;

/// The most bytes of the end of each output that are read for these lines.
const SHOWN_BYTES: usize = 16_384;

/// What to try.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub(crate) project: Project,
    pub(crate) config: Config,
    commit: String,
}

impl Plan {
    /// The plan for the project whose working tree contains `dir`.
    ///
    /// # Errors
    ///
    /// Fails if `dir` is in no registered repository, if a `nook.toml` is not valid, and if
    /// there is no commit or nothing to run.
    pub(crate) fn read(nook: &NookDir, dir: &Path) -> Result<Self, Error> {
        let project = Registry::load(nook)?.resolve(dir)?;
        let root = project::worktree_root(dir)?;
        let config = config::load_as_written(nook, &root)?;
        if config.gates.is_empty() && config.worktree.setup.is_none() {
            return Err(Error::other(
                "there is nothing to try, because nook.toml has no gate and no setup",
            ));
        }
        let commit = git(&root, ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .line()?
            .ok_or_else(|| {
                Error::other("the gates cannot be tried, because the repository has no commit yet")
            })?;
        Ok(Self {
            project,
            config,
            commit,
        })
    }
}

/// What a client follows a trial with. Dropping it stops the trial.
#[derive(Debug)]
pub struct Watched {
    messages: mpsc::UnboundedReceiver<Response>,
    running: Option<oneshot::Sender<Infallible>>,
}

impl Watched {
    /// The next message, or `None` after the last one.
    pub(crate) async fn next(&mut self) -> Option<Response> {
        self.messages.recv().await
    }

    /// Stops the trial. Its last messages still come.
    pub(crate) fn stop(&mut self) {
        self.running = None;
    }
}

/// Where a trial tells what happens, until its client is gone or stops it.
#[derive(Debug)]
pub(crate) struct Teller {
    pub(crate) messages: mpsc::UnboundedSender<Response>,
    /// Completes when the trial is to stop.
    pub(crate) stopped: oneshot::Receiver<Infallible>,
}

pub(crate) fn channel() -> (Teller, Watched) {
    let (sender, messages) = mpsc::unbounded_channel();
    let (running, stopped) = oneshot::channel();
    let teller = Teller {
        messages: sender,
        stopped,
    };
    let running = Some(running);
    (teller, Watched { messages, running })
}

/// One trial, with what it needs of the daemon.
pub(crate) struct Trial<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) supervisor: &'a Supervisor,
    pub(crate) line: &'a Line,
    /// The environment of the project, with its `[env]` applied.
    pub(crate) environment: Environment,
    pub(crate) plan: &'a Plan,
}

/// A command of a trial.
struct Step<'a> {
    kind: TrialStep,
    /// The name of its logs.
    name: String,
    command: &'a str,
    timeout: Duration,
}

impl Trial<'_> {
    /// Runs the trial and removes what it made. Tells `messages` what happens, and returns
    /// the last message.
    pub(crate) async fn run(
        &self,
        messages: &mpsc::UnboundedSender<Response>,
        stopped: oneshot::Receiver<Infallible>,
    ) -> Response {
        // Nobody can send anything, so it completes when the client stops the trial.
        let cancel = pin!(async { drop(stopped.await) });
        let tell = |progress| {
            // Without a client, the trial is about to be stopped.
            let _ = messages.send(Response::Trial(progress));
        };
        match self.run_and_discard(&tell, cancel).await {
            Ok((is_stopped, left)) => Response::Trial(TrialProgress::Over { is_stopped, left }),
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(project = self.name().as_str(), error, "a trial failed");
                Response::error(ErrorCode::RequestFailed, error)
            }
        }
    }

    fn name(&self) -> &ProjectName {
        &self.plan.project.name
    }

    /// Returns whether the trial was stopped, and what its steps left running.
    async fn run_and_discard(
        &self,
        tell: &impl Fn(TrialProgress),
        cancel: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<(bool, Vec<LeftProcess>), Error> {
        let (nook, plan) = (self.nook.clone(), self.plan.clone());
        let ended = match blocking(move || prepare(&nook, &plan)).await {
            Ok((mut store, task, temporary)) => {
                let trial = Trial {
                    environment: self.environment.with_temporary(temporary),
                    ..*self
                };
                let result = trial.run_steps(&mut store, &task, tell, cancel).await;
                let is_stopped = matches!(result, Err(Error::Interrupted { .. }));
                if is_stopped { Ok(()) } else { result }
                    .and_then(|()| store.history(task.id))
                    .map(|history| {
                        let left = history.left_running.into_iter();
                        (is_stopped, left.flat_map(|left| left.processes).collect())
                    })
            }
            Err(error) => Err(error),
        };
        let (nook, project) = (self.nook.clone(), self.plan.project.clone());
        // A daemon that stops does not wait for what the trial left. The next one looks for it.
        let is_stopping = self.supervisor.is_stopping();
        let discarded = blocking(move || {
            if is_stopping {
                discard(&nook, &project).map(|()| None)
            } else {
                end(&nook, &project)
            }
        });
        let discarded = discarded.await;
        let (is_stopped, recorded) = ended.inspect_err(|_| {
            if let Err(error) = &discarded {
                tracing::error!(error = describe(error), "could not remove a trial");
            }
        })?;
        discarded.map(|going_on| (is_stopped, going_on.unwrap_or(recorded)))
    }

    /// Runs the setup, then every gate, and at the end the teardown, also after a setup that
    /// failed, which can have made something already. Returns [`Error::Interrupted`] if
    /// `cancel` completed first, and then the teardown does not run.
    async fn run_steps(
        &self,
        store: &mut EventStore,
        task: &Task,
        tell: &impl Fn(TrialProgress),
        mut cancel: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<(), Error> {
        self.run_setup_and_gates(store, task, tell, cancel.as_mut())
            .await?;
        if let Some(teardown) = &self.plan.config.teardown {
            let teardown = Step {
                kind: TrialStep::Teardown,
                name: "teardown".to_owned(),
                command: &teardown.command,
                timeout: teardown.timeout,
            };
            self.run_step(store, task, teardown, tell, cancel).await?;
        }
        Ok(())
    }

    async fn run_setup_and_gates(
        &self,
        store: &mut EventStore,
        task: &Task,
        tell: &impl Fn(TrialProgress),
        mut cancel: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<(), Error> {
        let Config {
            worktree, gates, ..
        } = &self.plan.config;
        if let Some(setup) = &worktree.setup {
            let setup = Step {
                kind: TrialStep::Setup,
                name: "setup".to_owned(),
                command: setup,
                timeout: worktree.setup_timeout,
            };
            let ended = self.run_step(store, task, setup, tell, cancel.as_mut());
            if !ended.await? {
                return Ok(());
            }
        }
        for (number, gate) in (1..).zip(check::in_order(gates)) {
            // Kept until the gate has ended.
            let _turn = loop {
                let mut turn = if gate.exclusive {
                    Some(self.wait_for_turn(gate, tell, cancel.as_mut()).await?)
                } else {
                    None
                };
                if !self.plan.config.wait_for_memory {
                    break turn;
                }
                let step = TrialStep::Gate(gate.name.clone());
                let waiting = TrialProgress::Waiting {
                    step: step.clone(),
                    waits_for: WaitsFor::MEMORY,
                };
                let tell = || {
                    tell(waiting);
                    Ok(())
                };
                let name = || step.to_string();
                let (supervisor, cancel) = (self.supervisor, cancel.as_mut());
                let gave_back = room::wait_for_memory(supervisor, name, cancel, &mut turn, tell);
                if !gave_back.await? {
                    break turn;
                }
            };
            let gate = Step {
                kind: TrialStep::Gate(gate.name.clone()),
                name: check_step(number),
                command: &gate.command,
                timeout: gate.timeout,
            };
            self.run_step(store, task, gate, tell, cancel.as_mut())
                .await?;
        }
        Ok(())
    }

    /// Waits until no other exclusive gate runs, as the check of a task does.
    async fn wait_for_turn(
        &self,
        gate: &Gate,
        tell: &impl Fn(TrialProgress),
        mut cancel: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<Place, Error> {
        let place = self.line.join((self.name().clone(), None));
        while let Some(holder) = place.waits_for() {
            let step = TrialStep::Gate(gate.name.clone());
            tell(TrialProgress::Waiting {
                step: step.clone(),
                waits_for: WaitsFor::Task(OtherTask::seen_from(self.name(), &holder)),
            });
            let _rests = self.supervisor.room().rest();
            tokio::select! {
                biased;
                () = cancel.as_mut() => return Err(interrupted(&step)),
                () = place.ended(&holder) => {}
            }
            if self.supervisor.is_stopping() {
                return Err(Error::daemon_stopping());
            }
        }
        Ok(place)
    }

    /// Runs one command to its end and returns whether it passed.
    async fn run_step(
        &self,
        store: &mut EventStore,
        task: &Task,
        Step {
            kind: step,
            name,
            command,
            timeout,
        }: Step<'_>,
        tell: &impl Fn(TrialProgress),
        cancel: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<bool, Error> {
        let trial = self.nook.trial(self.name());
        let logs = trial.task_logs(self.name(), task.id);
        let diff = trial.task_diff(self.name(), task.id);
        let dir = task_log::check_dir(&logs, &name);
        let is_gate = matches!(step, TrialStep::Gate(_));
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", command]);
        let surroundings = Surroundings {
            task,
            project: self.name(),
            environment: &self.environment,
            logs: &logs,
            check: is_gate.then_some(CheckVariables {
                diff: &diff,
                dir: &dir,
                stopped: None,
            }),
            is_trial: true,
        };
        let command = surroundings.apply(shell, &name, None)?;
        if is_gate {
            task_log::create_check_dir(&dir)?;
        }
        tell(TrialProgress::Started { step: step.clone() });
        let ended = step::run(self.supervisor, store, task.id, command, timeout, cancel).await?;
        if ended.daemon_stopping {
            return Err(Error::daemon_stopping());
        }
        ended.stopped?;
        let reason = match ended.end? {
            End::Exited(status) if status.success() => None,
            End::Exited(status) => Some(describe_exit(status)),
            End::TimedOut => Some(format!("did not finish in {}", limit::show(timeout))),
            End::Interrupted | End::Finished => return Err(interrupted(&step)),
        };
        let failure = reason.map(|reason| StepFailure {
            reason,
            output: end_of_output(&logs, &name),
        });
        let has_passed = failure.is_none();
        tell(TrialProgress::Ended(EndedStep {
            step,
            duration: ended.duration,
            failure,
        }));
        Ok(has_passed)
    }
}

fn interrupted(step: &TrialStep) -> Error {
    Error::Interrupted {
        step: step.to_string(),
    }
}

/// Does `work` where it may block. A panic of it goes on in the caller.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let done = spawn_blocking(work).await;
    done.unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()))
}

/// Makes the worktree of the trial with its files, the task that stands for the trial where a
/// crash is recovered from, and the directory for its temporary files.
fn prepare(nook: &NookDir, plan: &Plan) -> Result<(EventStore, Task, PathBuf), Error> {
    let Plan {
        project,
        config,
        commit,
    } = plan;
    // An earlier trial may have left something that could not be removed then.
    discard(nook, project)?;
    let (name, trial) = (&project.name, nook.trial(&project.name));
    let lock = nook.project_lock(name);
    let temporary = {
        // Whoever removes the directory of an earlier trial has it, and looks for a new one first.
        let _lock = ProjectLock::acquire(&lock)?;
        left::create_temporary(nook, name)?
    };
    let mut store = EventStore::open(&trial, name)?;
    let created = TaskCreated::new(
        Trigger::Run,
        "HEAD".to_owned(),
        worktree_of(nook, name),
        "a trial of the gates".to_owned(),
    )?;
    let task = store.create_task(|_| created)?;
    let diff = trial.task_diff(name, task.id);
    private::create_parent(&diff)
        .and_then(|()| fs::write(&diff, ""))
        .map_err(|source| Error::failed(format!("could not write {}", diff.display()), source))?;
    worktree::create_detached(&lock, &project.git_dir, &task.worktree, commit)?;
    let kept = WorktreePrepared::default();
    let repo = worktree::main_worktree(&project.git_dir)?;
    worktree::place_files(&repo, &task.worktree, &config.worktree, &kept)?;
    Ok((store, task, temporary))
}

/// Where the trial of `project` has its worktree.
fn worktree_of(nook: &NookDir, project: &ProjectName) -> PathBuf {
    nook.trial(project).worktrees(project).join("trial")
}

/// Removes what a trial of `project` made, however far it got, except its temporary files, for
/// which [`left::remove`] is. The process groups of its steps must have been stopped. Does nothing
/// if there is nothing. What cannot be deleted goes to the temporary files, and the log names it.
///
/// # Errors
///
/// Fails if the names of the processes that the trial left cannot be kept, or if Git fails. Records
/// that cannot be read are no failure, but the temporary files then stay.
pub(crate) fn discard(nook: &NookDir, project: &Project) -> Result<(), Error> {
    let name = &project.name;
    let trial = nook.trial(name);
    if !trial.root().exists() {
        return Ok(());
    }
    let keeper = Keeper {
        nook,
        project: name,
        whose: Whose::Trial,
    };
    // First, because the names cannot be kept on a full disk, and this makes room for them.
    let worktree = worktree::remove_detached(&project.git_dir, &worktree_of(nook, name), keeper)?;
    // The records that have them go now.
    left::keep_names(nook, name)?;
    let others = rest::delete(trial.root(), Some(keeper));
    for left in [worktree, others].into_iter().flatten() {
        tracing::warn!(project = %name, left, "files of a trial are left");
    }
    Ok(())
}

/// Removes the trial of `project`, whose steps have ended, with what they left running. Returns
/// what goes on, or `None` if that could not be found out, which the log says.
fn end(nook: &NookDir, project: &Project) -> Result<Option<Vec<LeftProcess>>, Error> {
    let log = |error: &Error| {
        let error = describe(error);
        tracing::warn!(project = %project.name, error, "a trial left something running");
    };
    // Before the worktree goes, in which they work.
    let stopped = left::keep_names(nook, &project.name)
        .and_then(|()| left::stop(nook, &project.name))
        .inspect_err(log);
    discard(nook, project)?;
    if stopped.is_err() {
        // Trying it again now would only take as long again.
        return Ok(None);
    }
    Ok(left::remove(nook, &project.name).inspect_err(log).ok())
}

/// The last lines of both outputs of the step `name`. What cannot be read is left out.
fn end_of_output(logs: &Path, name: &str) -> String {
    let mut shown = String::new();
    for stream in ["stdout", "stderr"] {
        let path = logs.join(format!("{name}.{stream}"));
        let (text, _) = note::end_of(&path, SHOWN_BYTES).unwrap_or_default();
        let lines: Vec<_> = text.trim_end().lines().collect();
        for line in &lines[lines.len().saturating_sub(SHOWN_LINES)..] {
            shown.push_str(line);
            shown.push('\n');
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use nook_test_support::{TempHome, TestRepo};

    use super::*;
    use crate::event::ProcessesLeft;

    fn plan_in(home: &TempHome) -> (NookDir, Plan) {
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml("[[gate]]\nname = \"test\"\ncommand = \"true\"\n");
        repo.commit("a commit");
        home.register_project("app", repo.path());
        let nook = NookDir::new(home.nook_dir());
        let plan = Plan::read(&nook, repo.path()).unwrap();
        (nook, plan)
    }

    /// A server of an earlier trial can still use its directory.
    #[test]
    fn each_trial_gets_an_empty_directory_and_those_of_earlier_ones_stay() {
        let home = TempHome::new();
        let (nook, plan) = plan_in(&home);
        let of_all = nook.trial_tmp(&plan.project.name);
        for number in ["1", "2", "3"] {
            let (_, _, temporary) = prepare(&nook, &plan).unwrap();

            assert_eq!(temporary, of_all.join(number));
            assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
            let mode = fs::metadata(&temporary).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
            fs::write(temporary.join("file"), number).unwrap();
            // As if a file in it could not be deleted.
            let stuck = home.path().join("stuck");
            fs::create_dir(&stuck).unwrap();
            let project = &plan.project.name;
            crate::task_dir::take_in(&nook, project, Whose::Trial, &stuck).unwrap();
            assert!(of_all.join(format!(".nook-left-{number}")).exists());
        }
        for number in ["1", "2", "3"] {
            let file = of_all.join(number).join("file");
            assert_eq!(fs::read_to_string(file).unwrap(), number);
        }
    }

    /// Removing the worktree is what makes room on a full disk.
    #[test]
    fn a_trial_whose_processes_cannot_be_written_down_loses_its_worktree_but_not_their_names() {
        let home = TempHome::new();
        let (nook, plan) = plan_in(&home);
        let (mut store, task, _) = prepare(&nook, &plan).unwrap();
        let server = LeftProcess {
            pid: 4321,
            command: "server".to_owned(),
            started: Some("today".to_owned()),
        };
        let left = ProcessesLeft {
            step: "check-1".to_owned(),
            processes: vec![server.clone()],
        };
        store.record_processes_left(task.id, left).unwrap();
        drop(store);
        // No file can be written here, as on a full disk.
        let names = nook.trial_left(&plan.project.name);
        fs::create_dir_all(&names).unwrap();
        assert!(task.worktree.exists());

        discard(&nook, &plan.project).unwrap_err();
        assert!(!task.worktree.exists());

        fs::remove_dir(&names).unwrap();
        discard(&nook, &plan.project).unwrap();
        assert!(!nook.trial(&plan.project.name).root().exists());
        let kept: serde_json::Value = serde_json::from_slice(&fs::read(&names).unwrap()).unwrap();
        assert_eq!(kept, serde_json::json!({ "processes": [server] }));
    }
}
