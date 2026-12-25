//! Stopping what a task left running, before its worktree goes.
//!
//! A process is of a task if a step named it when it ended and it still has the same ID and
//! start time, or if its environment names the task and its worktree. It is stopped only if it
//! also works in the worktree or in the directory for the temporary files of the task. A server
//! that is shared by everything of the user, such as that of sccache or the daemon of Gradle,
//! has the environment of the task that happened to start it, and works elsewhere. While such a
//! process goes on, it needs the directory for the temporary files of the task, which is its
//! `TMPDIR`. The details are in `docs/platform-behavior.md`, section 19.

use std::collections::HashMap;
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
use crate::worktree::canonical;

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
    /// The directories that are only for the task, without links in their paths.
    places: [PathBuf; 2],
    /// What its steps have named when they ended.
    named: Vec<LeftProcess>,
}

/// Stops every process that provably belongs to `task` and works in its worktree or in
/// `temporary`, the directory for its temporary files, and waits until they are gone. The others
/// that belong to it may serve somebody else by now, so they go on, and the log names them. So
/// does one of which the system does not say where it works. Returns those that go on.
///
/// Must be called when no step of the task runs.
///
/// # Errors
///
/// Fails if the processes cannot be listed, or if one still runs at the end.
pub(crate) async fn stop(
    store: &EventStore,
    task: &Task,
    temporary: &Path,
) -> Result<Vec<LeftProcess>, Error> {
    let recorded = store.events(task.id)?.into_iter();
    let named = recorded.filter_map(|recorded| match recorded.event {
        Event::ProcessesLeft(left) => Some(left.processes),
        _ => None,
    });
    let owner = Owner {
        id: task.id,
        worktree: task.worktree.clone(),
        places: [&task.worktree, temporary].map(canonical),
        named: named.flatten().collect(),
    };
    let failed = |error| Error::failed(format!("could not stop what task {} left", task.id), error);
    let going_on = owner
        .stop(GRACE, running, working_dirs)
        .await
        .map_err(failed)?;
    for LeftProcess { pid, command, .. } in &going_on {
        tracing::info!(
            task = %task.id,
            pid,
            command,
            "the task started this, but it works elsewhere, or the system does not say where, so \
             it goes on"
        );
    }
    Ok(going_on)
}

/// Logs what still works in the worktree of `task`, which goes. That does not prove that it
/// belongs to the task, because it can be the shell of a person, so it is not stopped.
pub(crate) async fn log_who_works_in(task: &Task) {
    match working_in(&canonical(&task.worktree)).await {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => tracing::info!(task = %task.id, ?ids, "these work in the worktree that goes"),
        Err(error) => tracing::warn!(%error, "could not find what works in the worktree"),
    }
}

/// The IDs of the processes whose working directory is `dir` or below it.
async fn working_in(dir: &Path) -> io::Result<Vec<u32>> {
    let running = running().await?.into_iter();
    let ids = running.map(|running| running.process.pid).collect();
    let dirs = working_dirs(ids).await?.into_iter();
    let inside = dirs.filter(|(_, works_in)| works_in.starts_with(dir));
    Ok(inside.map(|(id, _)| id).collect())
}

/// Whether both are the same process, and not another one that got its ID later. The command
/// does not count, because a process can change it.
fn is_same(one: &LeftProcess, other: &LeftProcess) -> bool {
    one.pid == other.pid && one.started.is_some() && one.started == other.started
}

impl Owner {
    /// Asks the processes that work in the places of the task to end, and kills those that
    /// still run after `grace`. Returns the others that belong to the task, which go on.
    ///
    /// `running` says what runs, and `working_dirs` where the processes with some IDs work. The
    /// latter is asked about each one when it is first seen, and once more before it is killed,
    /// because a daemon starts where its parent works and goes elsewhere a moment later. Not more
    /// often, because it can take long.
    async fn stop(
        &self,
        grace: Duration,
        running: impl AsyncFn() -> io::Result<Vec<Running>>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) -> io::Result<Vec<LeftProcess>> {
        let mut seen = Vec::new();
        // The last one is for what was first seen when the others were killed.
        for limit in [grace, KILL_DEADLINE, KILL_DEADLINE] {
            if !seen.is_empty() {
                self.ask_again(&mut seen, &working_dirs).await;
            }
            let asked_twice = seen.clone();
            let (here, _) = self.processes(&mut seen, &running, &working_dirs).await?;
            // To ask where they work can have taken long, and another process can have got the ID
            // of one that has ended meanwhile.
            let now = running().await?;
            for process in here {
                if !now.iter().any(|now| is_same(&now.process, &process)) {
                    continue;
                }
                let is_known = asked_twice.iter().any(|(it, _)| is_same(it, &process));
                let signal = if is_known { Signal::KILL } else { Signal::TERM };
                let LeftProcess { pid, command, .. } = process;
                tracing::info!(task = %self.id, pid, command, ?signal, "stopping what is left");
                // It can have ended just now.
                let _ = Pid::from_raw(pid.cast_signed()).map(|pid| kill_process(pid, signal));
            }
            let deadline = Instant::now() + limit;
            loop {
                let (here, elsewhere) = self.processes(&mut seen, &running, &working_dirs).await?;
                if here.is_empty() {
                    return Ok(elsewhere);
                }
                if Instant::now() >= deadline {
                    break;
                }
                sleep(POLL).await;
            }
        }
        Err(io::Error::other("a process did not end"))
    }

    /// The processes of the task that run now: those that work in its places, and the others,
    /// also if the system does not say where one works. `seen` has those about which
    /// `working_dirs` was asked, and whether they work in the places.
    async fn processes(
        &self,
        seen: &mut Vec<(LeftProcess, bool)>,
        running: impl AsyncFn() -> io::Result<Vec<Running>>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) -> io::Result<(Vec<LeftProcess>, Vec<LeftProcess>)> {
        let running = running().await?.into_iter();
        let own = running.filter(|running| self.owns(running));
        // An agent can start another daemon, but this one never stops itself.
        let others = own.filter(|running| running.process.pid != std::process::id());
        let others: Vec<_> = others.map(|running| running.process).collect();
        let mut new = others.clone();
        new.retain(|process| !seen.iter().any(|(it, _)| is_same(it, process)));
        if !new.is_empty() {
            let ids = new.iter().map(|process| process.pid).collect();
            let here = self.which_are_here(ids, working_dirs).await;
            seen.extend(new.into_iter().map(|process| {
                let is_here = here.get(&process.pid).copied().unwrap_or(false);
                (process, is_here)
            }));
        }
        let mut here = seen.clone();
        here.retain(|(_, is_here)| *is_here);
        let is_here = |process: &LeftProcess| here.iter().any(|(it, _)| is_same(it, process));
        Ok(others.into_iter().partition(is_here))
    }

    /// Asks once more where those of `seen` work that worked in the places of the task. The
    /// earlier answer stays if there is none now, because a process that is ending works nowhere.
    async fn ask_again(
        &self,
        seen: &mut [(LeftProcess, bool)],
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) {
        let were_here = seen.iter().filter(|(_, is_here)| *is_here);
        let ids = were_here.map(|(process, _)| process.pid).collect();
        let here = self.which_are_here(ids, working_dirs).await;
        for (process, is_here) in seen {
            if let Some(now) = here.get(&process.pid) {
                *is_here = *now;
            }
        }
    }

    /// Whether each process in `ids` works in the places of the task, by its ID, without those
    /// of which the system does not say where they work.
    async fn which_are_here(
        &self,
        ids: Vec<u32>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) -> HashMap<u32, bool> {
        let dirs = working_dirs(ids).await.unwrap_or_else(|error| {
            tracing::warn!(task = %self.id, %error, "could not find where processes work");
            HashMap::new()
        });
        let is_here = |dir: &Path| self.places.iter().any(|place| dir.starts_with(place));
        let dirs = dirs.into_iter();
        dirs.map(|(id, dir)| (id, is_here(&dir))).collect()
    }

    fn owns(&self, running: &Running) -> bool {
        let Running {
            process,
            environment,
        } = running;
        let is_named = self.named.iter().any(|named| is_same(named, process));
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

/// The working directory of each process in `ids` that can be read, by its ID.
#[cfg(target_os = "linux")]
async fn working_dirs(ids: Vec<u32>) -> io::Result<HashMap<u32, PathBuf>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let dirs = ids.into_iter().filter_map(|id| {
        let dir = std::fs::read_link(format!("/proc/{id}/cwd")).ok()?;
        // Linux adds this if the directory is gone.
        let path = dir.as_os_str().as_bytes();
        let path = path.strip_suffix(b" (deleted)").unwrap_or(path);
        Some((id, PathBuf::from(OsStr::from_bytes(path))))
    });
    Ok(dirs.collect())
}

/// The working directory of each process in `ids` that can be read, by its ID.
#[cfg(not(target_os = "linux"))]
async fn working_dirs(ids: Vec<u32>) -> io::Result<HashMap<u32, PathBuf>> {
    let ids: Vec<String> = ids.iter().map(u32::to_string).collect();
    let ids = ids.join(",");
    // With `-b`, it avoids the calls of the system that wait for a network drive that does not
    // answer.
    let args = ["-w", "-b", "-a", "-p", &ids, "-d", "cwd", "-F", "pn"];
    let files = super::output_of("/usr/sbin/lsof", &args).await?;
    let (mut pid, mut dirs) = (None, HashMap::new());
    for line in files.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse::<u32>().ok();
        } else if let (Some(dir), Some(pid)) = (line.strip_prefix('n'), pid) {
            dirs.insert(pid, PathBuf::from(dir));
        }
    }
    Ok(dirs)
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
            places: ["/n/worktrees/app/login", "/n/tmp/app/7"].map(PathBuf::from),
            named,
        }
    }

    /// The owner of a worktree and a directory for temporary files in `home`.
    fn owner_in(home: &TempHome, named: Vec<LeftProcess>) -> Owner {
        let home = home.path().canonicalize().unwrap();
        let places = ["worktree", "tmp"].map(|name| home.join(name));
        for place in &places {
            std::fs::create_dir_all(place.join("sub")).unwrap();
        }
        Owner {
            worktree: places[0].clone(),
            places,
            ..owner(named)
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
    async fn what_a_step_named_is_stopped_where_the_task_worked_and_also_if_it_ignores_that() {
        let home = TempHome::new();
        let [worktree, tmp] = owner_in(&home, Vec::new()).places;
        let runs = run_until_stopped();
        let mut other = Started::new(&format!("echo; exec {runs}"), &worktree);
        for (script, dir) in [
            (format!("echo; exec {runs}"), worktree.clone()),
            (format!("trap '' TERM; echo; exec {runs}"), tmp.join("sub")),
        ] {
            let mut left = Started::new(&script, &dir);
            let owner = owner_in(&home, vec![named(&left.0).await]);
            assert!(owner.named[0].started.is_some());

            // With no time to end by itself, the second one has to be killed.
            let elsewhere = owner
                .stop(Duration::ZERO, running, working_dirs)
                .await
                .unwrap();

            assert!(left.has_ended(), "{script}");
            assert_eq!(elsewhere, []);
        }
        assert!(!other.has_ended());
    }

    /// Such as the server of sccache, which the next task and the user use too.
    #[tokio::test]
    async fn what_a_step_named_goes_on_if_it_works_elsewhere_and_is_told() {
        let home = TempHome::new();
        let script = format!("echo; exec {}", run_until_stopped());
        let mut shared = Started::new(&script, home.path());
        let mut left = Started::new(&script, &owner_in(&home, Vec::new()).places[0]);
        let both = vec![named(&shared.0).await, named(&left.0).await];
        let owner = owner_in(&home, both.clone());

        let elsewhere = owner
            .stop(Duration::ZERO, running, working_dirs)
            .await
            .unwrap();

        assert_eq!(elsewhere, both[..1]);
        assert!(!shared.has_ended());
        assert!(left.has_ended());
    }

    /// Another process can have files on a network drive that does not answer, and then `lsof`
    /// hangs if it is asked about that one too.
    #[tokio::test]
    async fn only_the_processes_of_the_task_are_asked_about_at_first_and_before_a_kill() {
        let home = TempHome::new();
        let [worktree, _] = owner_in(&home, Vec::new()).places;
        let runs = run_until_stopped();
        let mut left = Started::new(&format!("trap '' TERM; echo; exec {runs}"), &worktree);
        let _other = Started::new(&format!("echo; exec {runs}"), &worktree);
        let owner = owner_in(&home, vec![named(&left.0).await]);
        let asked = std::cell::RefCell::new(Vec::new());

        let stopped = owner.stop(Duration::ZERO, running, async |ids: Vec<u32>| {
            asked.borrow_mut().push(ids.clone());
            working_dirs(ids).await
        });

        assert_eq!(stopped.await.unwrap(), []);
        assert_eq!(asked.into_inner(), [[left.0.id()], [left.0.id()]]);
        assert!(left.has_ended());
    }

    /// A daemon can be seen after its `fork` and before its `chdir`.
    #[tokio::test]
    async fn a_process_goes_on_if_it_works_elsewhere_by_the_time_it_would_be_killed() {
        let home = TempHome::new();
        let [worktree, _] = owner_in(&home, Vec::new()).places;
        let script = format!("trap '' TERM; echo; exec {}", run_until_stopped());
        let mut started = [(); 3].map(|()| Started::new(&script, &worktree));
        let [moved, silent, stays] = started.each_ref().map(|started| started.0.id());
        let mut processes = Vec::new();
        for started in &started {
            processes.push(named(&started.0).await);
        }
        let was_asked = std::cell::Cell::new(false);

        let owner = owner_in(&home, processes);
        let elsewhere = owner.stop(Duration::ZERO, running, async |ids| {
            let mut dirs = working_dirs(ids).await?;
            assert!(dirs.contains_key(&stays));
            if was_asked.replace(true) {
                dirs.insert(moved, PathBuf::from("/"));
                // The first answer about this one still counts.
                dirs.remove(&silent);
            }
            Ok(dirs)
        });

        let elsewhere = elsewhere.await.unwrap().into_iter();
        let elsewhere: Vec<_> = elsewhere.map(|process| process.pid).collect();
        assert_eq!(elsewhere, [moved]);
        let ended = started.each_mut().map(Started::has_ended);
        assert_eq!(ended, [false, true, true]);
    }

    /// To ask where a process works can take long.
    #[tokio::test]
    async fn another_process_that_got_the_id_meanwhile_is_not_stopped() {
        let home = TempHome::new();
        let [worktree, _] = owner_in(&home, Vec::new()).places;
        let mut other = Started::new(&format!("echo; exec {}", run_until_stopped()), &worktree);
        let mut earlier = named(&other.0).await;
        earlier.started = Some("earlier".to_owned());
        let owner = owner_in(&home, vec![earlier.clone()]);
        let was_asked = std::cell::Cell::new(false);

        let runs = async || {
            let mut runs = running().await?;
            for running in &mut runs {
                if running.process.pid == earlier.pid && !was_asked.get() {
                    running.process.started.clone_from(&earlier.started);
                }
            }
            Ok(runs)
        };
        let asks = async |ids| {
            was_asked.set(true);
            working_dirs(ids).await
        };
        let elsewhere = owner.stop(Duration::ZERO, runs, asks).await.unwrap();

        assert!(was_asked.get());
        assert_eq!(elsewhere, []);
        assert!(!other.has_ended());
    }

    /// Nobody has asked twice where such a process works.
    #[tokio::test]
    async fn a_process_that_is_first_seen_when_others_are_killed_is_asked_to_end_first() {
        let home = TempHome::new();
        let [worktree, _] = owner_in(&home, Vec::new()).places;
        let ignores = format!("trap '' TERM; echo; exec {}", run_until_stopped());
        let ends = format!(
            "trap 'echo > asked; kill $!; exit' TERM; {} & echo; wait",
            run_until_stopped()
        );
        let mut started = [&ignores, &ends, &ignores].map(|script| Started::new(script, &worktree));
        let mut processes = Vec::new();
        for started in &started {
            processes.push(named(&started.0).await);
        }
        let owner = owner_in(&home, processes);
        let first = started[0].0.id();
        let asked = std::cell::Cell::new(0);

        let runs = async || {
            let mut runs = running().await?;
            runs.retain(|running| asked.get() >= 2 || running.process.pid == first);
            Ok(runs)
        };
        let asks = async |ids| {
            asked.set(asked.get() + 1);
            working_dirs(ids).await
        };
        let elsewhere = owner.stop(Duration::ZERO, runs, asks).await.unwrap();

        assert_eq!(elsewhere, []);
        assert!(worktree.join("asked").exists());
        let ended = started.each_mut().map(Started::has_ended);
        assert_eq!(ended, [true, true, true]);
    }

    #[tokio::test]
    async fn a_process_goes_on_and_is_told_if_the_system_does_not_say_where_it_works() {
        let home = TempHome::new();
        let [worktree, _] = owner_in(&home, Vec::new()).places;
        let script = format!("echo; exec {}", run_until_stopped());
        let mut silent = Started::new(&script, &worktree);
        let mut left = Started::new(&script, &worktree);
        let both = vec![named(&silent.0).await, named(&left.0).await];

        let fails = async |_| Err(io::Error::other("lsof did not end in 20s"));
        let owner = owner_in(&home, both[..1].to_vec());
        let elsewhere = owner.stop(Duration::ZERO, running, fails).await.unwrap();
        assert_eq!(elsewhere, both[..1]);

        // What it says about another process still counts.
        let says_nothing_about_one = async |ids| {
            let mut dirs = working_dirs(ids).await?;
            dirs.remove(&both[0].pid);
            Ok(dirs)
        };
        let owner = owner_in(&home, both.clone());
        let elsewhere = owner
            .stop(Duration::ZERO, running, says_nothing_about_one)
            .await;

        assert_eq!(elsewhere.unwrap(), both[..1]);
        assert!(!silent.has_ended());
        assert!(left.has_ended());
    }

    /// The worktree is gone before its last processes are looked for.
    #[tokio::test]
    async fn a_process_whose_directory_is_gone_still_works_there() {
        let home = TempHome::new();
        let script = format!("echo; exec {}", run_until_stopped());
        let [worktree, _] = owner_in(&home, Vec::new()).places;
        let mut left = Started::new(&script, &worktree.join("sub"));
        let owner = owner_in(&home, vec![named(&left.0).await]);
        std::fs::remove_dir_all(&worktree).unwrap();

        owner
            .stop(Duration::ZERO, running, working_dirs)
            .await
            .unwrap();

        assert!(left.has_ended());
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
        let owner = owner_in(&home, Vec::new());
        let script = format!("echo; exec {}", run_until_stopped());
        let mut inside = Started::new(&script, &owner.worktree.join("sub"));
        let _outside = Started::new(&script, home.path());

        assert_eq!(working_in(&owner.worktree).await.unwrap(), [inside.0.id()]);
        owner
            .stop(Duration::ZERO, running, working_dirs)
            .await
            .unwrap();

        assert!(!inside.has_ended());
    }
}
