//! Stopping what a task left running, before its worktree goes.
//!
//! A process belongs to a task if a step named it when it ended and it still has the same ID
//! and start time, or if its environment names the task and its worktree. The details are in
//! `docs/platform-behavior.md`, section 19.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::event::{Event, LeftProcess};
use crate::store::EventStore;
use crate::supervisor::{GRACE, KILL_DEADLINE};
use crate::task::{Task, TaskId};

/// How often is looked whether the processes are gone. Looking takes some milliseconds.
const POLL: Duration = Duration::from_millis(50);

/// What stands between two variables in the environment of a [`Running`].
const SEPARATOR: char = if cfg!(target_os = "linux") { '\0' } else { ' ' };

/// A process that runs now.
struct Running {
    process: LeftProcess,
    /// Its environment as far as the system shows it. macOS shows none for its own programs.
    environment: String,
}

/// The task whose processes are looked for.
struct Owner {
    id: TaskId,
    worktree: PathBuf,
    /// What its steps have named when they ended.
    named: Vec<LeftProcess>,
}

/// Stops every process that provably belongs to `task`, and waits until they are gone.
///
/// Must be called when no step of the task runs.
///
/// # Errors
///
/// Fails if the processes cannot be listed, or if one still runs at the end.
pub(crate) async fn stop(store: &EventStore, task: &Task) -> Result<(), Error> {
    let recorded = store.events(task.id)?.into_iter();
    let named = recorded.filter_map(|recorded| match recorded.event {
        Event::ProcessesLeft(left) => Some(left.processes),
        _ => None,
    });
    let owner = Owner {
        id: task.id,
        worktree: task.worktree.clone(),
        named: named.flatten().collect(),
    };
    let failed = |error| Error::failed(format!("could not stop what task {} left", task.id), error);
    owner.stop(GRACE).await.map_err(failed)
}

/// Logs what still works in the worktree of `task`, which goes. That does not prove that it
/// belongs to the task, because it can be the shell of a person, so it is not stopped.
pub(crate) async fn log_who_works_in(task: &Task) {
    match working_in(&task.worktree).await {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => tracing::info!(task = %task.id, ?ids, "these work in the worktree that goes"),
        Err(error) => tracing::warn!(%error, "could not find what works in the worktree"),
    }
}

impl Owner {
    /// Asks the processes to end, and kills those that still run after `grace`.
    async fn stop(&self, grace: Duration) -> io::Result<()> {
        for (signal, limit) in [(Signal::TERM, grace), (Signal::KILL, KILL_DEADLINE)] {
            // Looked up right before the signal, so that no other process has the ID.
            for LeftProcess { pid, command, .. } in self.processes().await? {
                tracing::info!(task = %self.id, pid, command, ?signal, "stopping what is left");
                // It can have ended just now.
                let _ = Pid::from_raw(pid.cast_signed()).map(|pid| kill_process(pid, signal));
            }
            let deadline = Instant::now() + limit;
            loop {
                if self.processes().await?.is_empty() {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    break;
                }
                sleep(POLL).await;
            }
        }
        Err(io::Error::other("a process did not end"))
    }

    /// The processes of the task that run now.
    async fn processes(&self) -> io::Result<Vec<LeftProcess>> {
        let running = running().await?.into_iter();
        let own = running.filter(|running| self.owns(running));
        // An agent can start another daemon, but this one never stops itself.
        let others = own.filter(|running| running.process.pid != std::process::id());
        Ok(others.map(|running| running.process).collect())
    }

    fn owns(&self, running: &Running) -> bool {
        let Running {
            process,
            environment,
        } = running;
        let is_named = self.named.iter().any(|named| {
            named.pid == process.pid && named.started.is_some() && named.started == process.started
        });
        let has = |name: &str, value: &str| {
            let environment = format!("{SEPARATOR}{environment}{SEPARATOR}");
            environment.contains(&format!("{SEPARATOR}{name}={value}{SEPARATOR}"))
        };
        // A later task can get the path of a worktree that is gone, so the path is not enough.
        is_named
            || self.worktree.to_str().is_some_and(|worktree| {
                has("NOOK_WORKTREE", worktree) && has("NOOK_TASK_ID", &self.id.to_string())
            })
    }
}

/// Every process that can be read, without those that have exited.
#[cfg(target_os = "linux")]
#[expect(clippy::unused_async, reason = "it waits for programs on macOS")]
async fn running() -> io::Result<Vec<Running>> {
    let ids = crate::supervisor::process_ids()?.into_iter();
    let running = ids.filter_map(|id| {
        // That of a process of another user cannot be read.
        let environment = std::fs::read(format!("/proc/{id}/environ")).ok()?;
        Some(Running {
            process: super::process(id)?,
            environment: String::from_utf8_lossy(&environment).into_owned(),
        })
    });
    Ok(running.collect())
}

/// Every process, without those that have exited.
#[cfg(not(target_os = "linux"))]
async fn running() -> io::Result<Vec<Running>> {
    let processes = super::output_of("/bin/ps", &["-Aww", "-o", super::COLUMNS]).await?;
    // It prints the environment right after the arguments. Without them, an argument that
    // names the worktree would count.
    let args = ["-AEww", "-o", "pid=,command="];
    let with_environment = super::output_of("/bin/ps", &args).await?;
    let with_environment: std::collections::HashMap<&str, &str> = with_environment
        .lines()
        .filter_map(|line| line.trim_start().split_once(' '))
        .collect();
    let running = processes.lines().filter_map(super::process).map(|process| {
        let whole = with_environment.get(&*process.pid.to_string());
        let environment = whole.and_then(|whole| whole.trim_start().strip_prefix(&process.command));
        Running {
            environment: environment.unwrap_or_default().trim_start().to_owned(),
            process,
        }
    });
    Ok(running.collect())
}

/// The IDs of the processes whose working directory is `worktree` or below it.
#[cfg(target_os = "linux")]
#[expect(clippy::unused_async, reason = "it waits for a program on macOS")]
async fn working_in(worktree: &Path) -> io::Result<Vec<u32>> {
    let ids = crate::supervisor::process_ids()?.into_iter();
    let works_there = |id: &i32| {
        std::fs::read_link(format!("/proc/{id}/cwd")).is_ok_and(|dir| dir.starts_with(worktree))
    };
    Ok(ids.filter(works_there).map(i32::cast_unsigned).collect())
}

/// The IDs of the processes whose working directory is `worktree` or below it.
#[cfg(not(target_os = "linux"))]
async fn working_in(worktree: &Path) -> io::Result<Vec<u32>> {
    let user = rustix::process::getuid().as_raw().to_string();
    let args = ["-w", "-a", "-u", &user, "-d", "cwd", "-F", "pn"];
    let files = super::output_of("/usr/sbin/lsof", &args).await?;
    let (mut pid, mut ids) = (None, Vec::<u32>::new());
    for line in files.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse::<u32>().ok();
        } else if let Some(dir) = line.strip_prefix('n')
            && Path::new(dir).starts_with(worktree)
        {
            ids.extend(pid);
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};

    use nook_test_support::{TempHome, run_until_stopped};

    use super::*;

    /// Ends the process with the test.
    struct Started(Child);

    impl Drop for Started {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Started {
        /// Runs `script` in `dir`, and returns once it has printed a line.
        fn new(script: &str, dir: &Path) -> Self {
            use std::io::{BufRead, BufReader};

            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]).current_dir(dir);
            command.stdin(Stdio::null()).stdout(Stdio::piped());
            let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
            let mut output = BufReader::new(child.stdout.take().unwrap());
            output.read_line(&mut String::new()).unwrap();
            Self(child)
        }

        fn has_ended(&mut self) -> bool {
            self.0.try_wait().unwrap().is_some()
        }
    }

    fn owner(named: Vec<LeftProcess>) -> Owner {
        Owner {
            id: TaskId::new(7).unwrap(),
            worktree: "/n/worktrees/app/login".into(),
            named,
        }
    }

    fn sample(started: Option<&str>, environment: &str) -> Running {
        Running {
            process: LeftProcess {
                pid: 4242,
                command: "server".to_owned(),
                started: started.map(str::to_owned),
            },
            environment: environment.replace(' ', &SEPARATOR.to_string()),
        }
    }

    #[test]
    fn a_process_is_of_the_task_if_its_id_and_start_or_its_environment_say_so() {
        let process = |started| sample(started, "").process;
        let named = |started, now| owner(vec![process(started)]).owns(&sample(now, "HOME=/h"));
        assert!(named(Some("noon"), Some("noon")));
        assert!(!named(Some("noon"), Some("later")), "the ID was used again");
        assert!(
            !named(None, None),
            "an older version did not record the start"
        );
        let mut other = sample(Some("noon"), "");
        other.process.pid = 4243;
        assert!(!owner(vec![process(Some("noon"))]).owns(&other));

        let has = |environment| owner(Vec::new()).owns(&sample(None, environment));
        assert!(has("NOOK_TASK_ID=7 NOOK_WORKTREE=/n/worktrees/app/login"));
        assert!(has(
            "NOOK_WORKTREE=/n/worktrees/app/login A=1 NOOK_TASK_ID=7 B=2"
        ));
        for environment in [
            "",
            "NOOK_TASK_ID=7",
            "NOOK_WORKTREE=/n/worktrees/app/login",
            "NOOK_TASK_ID=70 NOOK_WORKTREE=/n/worktrees/app/login",
            "NOOK_TASK_ID=7 NOOK_WORKTREE=/n/worktrees/app/login-2",
            "NOOK_TASK_ID=7 OLD_NOOK_WORKTREE=/n/worktrees/app/login",
        ] {
            assert!(!has(environment), "{environment}");
        }
    }

    /// The process `child` as a step would have named it.
    async fn named(child: &Child) -> LeftProcess {
        let mut running = running().await.unwrap().into_iter();
        let found = running.find(|running| running.process.pid == child.id());
        found.expect("it runs").process
    }

    #[tokio::test]
    async fn what_a_step_named_is_stopped_and_also_if_it_ignores_that() {
        let home = TempHome::new();
        let runs = run_until_stopped();
        let mut other = Started::new(&format!("echo; exec {runs}"), home.path());
        for script in [
            format!("echo; exec {runs}"),
            format!("trap '' TERM; echo; exec {runs}"),
        ] {
            let mut left = Started::new(&script, home.path());
            let owner = owner(vec![named(&left.0).await]);
            assert!(owner.named[0].started.is_some());

            // With no time to end by itself, the second one has to be killed.
            owner.stop(Duration::ZERO).await.unwrap();

            assert!(left.has_ended(), "{script}");
        }
        assert!(!other.has_ended());
    }

    #[tokio::test]
    async fn the_environment_of_a_process_is_told_from_its_arguments() {
        // The programs of macOS hide their environment, and this one does not.
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "left::stop::tests::waits_for_its_input"]);
        command.args(["--ignored", "--skip", "ARGUMENT=1"]);
        command.env("NOOK_TEST_LEFT", "yes");
        command.stdin(Stdio::piped()).stdout(Stdio::null());
        let child = Started(crate::spawn::spawn_blocking(&mut command).unwrap());

        let mut running = running().await.unwrap().into_iter();
        let found = running.find(|running| running.process.pid == child.0.id());
        let found = found.expect("it runs");

        assert!(found.process.command.contains("ARGUMENT=1"));
        assert!(!found.environment.contains("ARGUMENT=1"));
        let mut variables = found.environment.split(SEPARATOR);
        assert!(variables.any(|variable| variable == "NOOK_TEST_LEFT=yes"));
    }

    #[test]
    #[ignore = "runs as a process of another test"]
    fn waits_for_its_input() {
        if std::env::var_os("NOOK_TEST_LEFT").is_some() {
            std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
        }
    }

    #[tokio::test]
    async fn a_process_that_works_in_the_worktree_is_found_and_goes_on() {
        let home = TempHome::new();
        let worktree = home.path().canonicalize().unwrap().join("worktree");
        std::fs::create_dir_all(worktree.join("sub")).unwrap();
        let script = format!("echo; exec {}", run_until_stopped());
        let mut inside = Started::new(&script, &worktree.join("sub"));
        let _outside = Started::new(&script, home.path());

        assert_eq!(working_in(&worktree).await.unwrap(), [inside.0.id()]);
        let owner = Owner {
            worktree,
            ..owner(Vec::new())
        };
        owner.stop(Duration::ZERO).await.unwrap();

        assert!(!inside.has_ended());
    }
}
