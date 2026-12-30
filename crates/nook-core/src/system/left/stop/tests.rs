//! Which processes end with a task and which go on, see
//! `docs/security-model.md#what-nook-protects`, "What a task made goes with its worktree."

use std::process::{Child, Command, Stdio};

use nook_test_support::{TempHome, run_until_stopped, wait_until_exists};

use super::*;

const DEADLINE: Duration = Duration::from_secs(60);

/// No process has time to end by itself, but a slow computer has time to end them.
const AT_ONCE: Limits = Limits {
    grace: Duration::ZERO,
    kill: DEADLINE,
};

async fn until_there(file: &Path) {
    let written = async {
        while !file.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(DEADLINE, written).await;
    waited.expect("the process writes it");
}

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
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).current_dir(dir);
        command.stdin(Stdio::null());
        Self::with_output(command)
    }

    /// Runs `command`, and returns once it has printed a line.
    fn with_output(mut command: Command) -> Self {
        use std::io::{BufRead, BufReader};

        command.stdout(Stdio::piped());
        let mut child = crate::system::spawn::spawn_blocking(&mut command).unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        output.read_line(&mut String::new()).unwrap();
        Self(child)
    }

    fn has_ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}

/// Prints a line and runs until a signal stops it. The line comes once the last program has
/// started, because the system says less about a process that is just starting one.
fn goes_on() -> String {
    let test = std::process::id();
    format!("exec perl -e 'syswrite STDOUT, qq(\\n); sleep 1 while kill 0, {test}'")
}

fn ignores_sigterm() -> String {
    format!("trap '' TERM; {}", goes_on())
}

fn owner(named: Vec<LeftProcess>) -> Owner {
    Owner {
        id: 7,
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
    let mut other = Started::new(&goes_on(), &worktree);
    for (script, dir) in [
        (goes_on(), worktree.clone()),
        (ignores_sigterm(), tmp.join("sub")),
    ] {
        let mut left = Started::new(&script, &dir);
        let owner = owner_in(&home, vec![named(&left.0).await]);
        assert!(owner.named[0].started.is_some());

        // With no time to end by itself, the second one has to be killed.
        let elsewhere = owner.stop(AT_ONCE, running, working_dirs).await.unwrap();

        assert!(left.has_ended(), "{script}");
        assert_eq!(elsewhere, []);
    }
    assert!(!other.has_ended());
}

/// Such as the server of sccache, which the next task and the user use too.
#[tokio::test]
async fn what_a_step_named_goes_on_if_it_works_elsewhere_and_is_told() {
    let home = TempHome::new();
    let script = goes_on();
    let mut shared = Started::new(&script, home.path());
    let mut left = Started::new(&script, &owner_in(&home, Vec::new()).places[0]);
    let both = vec![named(&shared.0).await, named(&left.0).await];
    let owner = owner_in(&home, both.clone());

    let elsewhere = owner.stop(AT_ONCE, running, working_dirs).await.unwrap();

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
    let mut left = Started::new(&ignores_sigterm(), &worktree);
    let _other = Started::new(&goes_on(), &worktree);
    let owner = owner_in(&home, vec![named(&left.0).await]);
    let asked = std::cell::RefCell::new(Vec::new());

    let stopped = owner.stop(AT_ONCE, running, async |ids: Vec<u32>| {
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
    let script = ignores_sigterm();
    let mut started = [(); 3].map(|()| Started::new(&script, &worktree));
    let [moved, silent, _] = started.each_ref().map(|started| started.0.id());
    let mut processes = Vec::new();
    for started in &started {
        processes.push(named(&started.0).await);
    }
    let was_asked = std::cell::Cell::new(false);

    let owner = owner_in(&home, processes);
    let elsewhere = owner.stop(AT_ONCE, running, async |ids| {
        let mut dirs = working_dirs(ids).await?;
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
    let mut other = Started::new(&goes_on(), &worktree);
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
    let elsewhere = owner.stop(AT_ONCE, runs, asks).await.unwrap();

    assert!(was_asked.get());
    assert_eq!(elsewhere, []);
    assert!(!other.has_ended());
}

/// Nobody has asked twice where such a process works.
#[tokio::test]
async fn a_process_that_is_first_seen_when_others_are_killed_is_asked_to_end_first() {
    let home = TempHome::new();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let ignores = ignores_sigterm();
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
        // The fourth time is before the later ones are killed.
        if asked.get() == 4 {
            until_there(&worktree.join("asked")).await;
        }
        working_dirs(ids).await
    };
    let elsewhere = owner.stop(AT_ONCE, runs, asks).await.unwrap();

    assert_eq!(elsewhere, []);
    assert!(worktree.join("asked").exists());
    let ended = started.each_mut().map(Started::has_ended);
    assert_eq!(ended, [true, true, true]);
}

/// Such as a server that another one starts again when it ends.
#[tokio::test]
async fn a_process_that_starts_while_others_have_time_to_end_is_asked_to_end_first() {
    let home = TempHome::new();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let ends = format!(
        "trap 'echo > asked; kill $!; exit' TERM; {} & echo; wait",
        run_until_stopped()
    );
    let ignores = ignores_sigterm();
    let mut started = [&ignores, &ends].map(|script| Started::new(script, &worktree));
    let mut processes = Vec::new();
    for started in &started {
        processes.push(named(&started.0).await);
    }
    let owner = owner_in(&home, processes);
    let [first, later] = started.each_ref().map(|started| started.0.id());
    let looks = std::cell::Cell::new(0);

    // The first two looks are before the first signal.
    let runs = async || {
        looks.set(looks.get() + 1);
        let mut runs = running().await?;
        runs.retain(|running| looks.get() > 2 || running.process.pid == first);
        Ok(runs)
    };
    let asked = std::cell::Cell::new(0);
    let asks = async |ids: Vec<u32>| {
        asked.set(asked.get() + usize::from(ids.contains(&later)));
        // The second time is before it is killed.
        if asked.get() == 2 {
            until_there(&worktree.join("asked")).await;
        }
        working_dirs(ids).await
    };
    let elsewhere = owner.stop(AT_ONCE, runs, asks).await;

    assert_eq!(elsewhere.unwrap(), []);
    assert!(worktree.join("asked").exists());
    assert_eq!(started.each_mut().map(Started::has_ended), [true, true]);
}

/// However late it is seen, it is not only asked to end.
#[tokio::test]
async fn a_process_that_starts_once_another_one_was_killed_is_killed_too() {
    let home = TempHome::new();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let ignores = ignores_sigterm();
    let mut started = [(); 3].map(|()| Started::new(&ignores, &worktree));
    let mut processes = Vec::new();
    for started in &started {
        processes.push(named(&started.0).await);
    }
    let ids: Vec<u32> = processes.iter().map(|process| process.pid).collect();
    let owner = owner_in(&home, processes);

    // Each one is there once the one before it is gone.
    let runs = async || {
        let mut runs = running().await?;
        let is_there = |id: &&u32| runs.iter().any(|running| running.process.pid == **id);
        let first = ids.iter().find(is_there).copied();
        runs.retain(|running| Some(running.process.pid) == first);
        Ok(runs)
    };
    let elsewhere = owner.stop(AT_ONCE, runs, working_dirs).await;

    assert_eq!(elsewhere.unwrap(), []);
    assert_eq!(started.each_mut().map(Started::has_ended), [true; 3]);
}

#[tokio::test]
async fn a_process_has_time_to_end_by_itself() {
    let home = TempHome::new();
    let owner = owner_in(&home, Vec::new());
    let file = |name: &str| owner.worktree.join(name);
    let ends = format!(
        "end() {{ echo > asked; {}; echo > done; exit; }}; trap end TERM; {} & echo; wait",
        wait_until_exists("go"),
        run_until_stopped()
    );
    let mut left = Started::new(&ends, &owner.worktree);
    let owner = Owner {
        named: vec![named(&left.0).await],
        ..owner_in(&home, Vec::new())
    };
    let looks = std::cell::Cell::new(0);

    // It ends only after Nook has seen several times that it still runs.
    let runs = async || {
        looks.set(looks.get() + usize::from(file("asked").exists()));
        if looks.get() == 4 {
            std::fs::write(file("go"), "")?;
        }
        running().await
    };
    let limits = Limits {
        grace: DEADLINE,
        ..AT_ONCE
    };
    let elsewhere = owner.stop(limits, runs, working_dirs).await;

    assert_eq!(elsewhere.unwrap(), []);
    assert!(left.has_ended());
    assert!(file("done").exists());
}

/// Nothing has the IDs of these, so the signals reach nobody, and they never end.
#[tokio::test(start_paused = true)]
async fn stopping_ends_by_time_but_first_kills_what_was_asked_to_end() {
    let process = |pid| LeftProcess {
        pid,
        command: "server".to_owned(),
        started: Some("noon".to_owned()),
    };
    let [first, late, too_late] = [99_999_997, 99_999_998, 99_999_999].map(process);
    let owner = owner(vec![first.clone(), late.clone(), too_late.clone()]);
    let start = Instant::now();
    let runs = async || {
        let seconds = start.elapsed().as_secs();
        let there = [(0, &first), (9, &late), (12, &too_late)].into_iter();
        let there = there.filter(|(from, _)| *from <= seconds);
        let runs = there.map(|(_, process)| Running {
            process: process.clone(),
            environment: String::new(),
        });
        Ok(runs.collect())
    };
    let asked = std::cell::RefCell::new(Vec::new());
    let works_there = async |ids: Vec<u32>| {
        let now = start.elapsed().as_secs();
        asked.borrow_mut().push((now, ids.clone()));
        let dirs = ids.into_iter().map(|id| (id, owner.worktree.clone()));
        Ok(dirs.collect())
    };

    let stopped = owner.stop(LIMITS, runs, works_there);
    let stopped = tokio::time::timeout(DEADLINE, stopped).await;

    let error = stopped.expect("it gives up").unwrap_err();
    assert_eq!(error.to_string(), "a process did not end");
    // Each is asked about when it is first seen, and then 5 s later, before it is killed.
    let expected = [
        (0, vec![first.pid]),
        (5, vec![first.pid]),
        (9, vec![late.pid]),
        (12, vec![too_late.pid]),
        (14, vec![late.pid]),
    ];
    assert_eq!(asked.into_inner(), expected);
    // The second one has 5 s to end after that.
    assert_eq!(start.elapsed(), Duration::from_secs(19));
}

/// Such as on a computer that is busy. Nothing has the ID of this one, as above.
#[tokio::test(start_paused = true)]
async fn a_process_has_all_its_time_also_if_it_took_long_to_find_it() {
    let process = LeftProcess {
        pid: 99_999_999,
        command: "server".to_owned(),
        started: Some("noon".to_owned()),
    };
    let owner = owner(vec![process.clone()]);
    let runs = async || {
        Ok(vec![Running {
            process: process.clone(),
            environment: String::new(),
        }])
    };
    let start = Instant::now();
    let asked = std::cell::RefCell::new(Vec::new());
    let works_there = async |ids: Vec<u32>| {
        let is_first = asked.borrow().is_empty();
        asked.borrow_mut().push(start.elapsed().as_secs());
        if is_first {
            sleep(LIMITS.grace + LIMITS.kill).await;
        }
        let dirs = ids.into_iter().map(|id| (id, owner.worktree.clone()));
        Ok(dirs.collect())
    };

    let stopped = owner.stop(LIMITS, runs, works_there);
    let stopped = tokio::time::timeout(DEADLINE, stopped).await;

    let error = stopped.expect("it gives up").unwrap_err();
    assert_eq!(error.to_string(), "a process did not end");
    // It was asked to end after 10 s. The second time is before it is killed.
    assert_eq!(asked.into_inner(), [0, 15]);
    assert_eq!(start.elapsed(), Duration::from_secs(20));
}

/// Such as those of a loop. Each is there in one look and gone in the next, so none gets a
/// signal. Every look takes a second here, and only the pauses count.
#[tokio::test(start_paused = true)]
async fn stopping_ends_also_if_each_process_has_ended_before_it_gets_a_signal() {
    let owner = owner(Vec::new());
    let environment = "NOOK_TASK_ID=7 NOOK_WORKTREE=/n/worktrees/app/login";
    let looks = std::cell::Cell::new(0);
    let runs = async || {
        sleep(Duration::from_secs(1)).await;
        looks.set(looks.get() + 1);
        let mut one = sample(Some("noon"), environment);
        one.process.pid = 99_000_000 + looks.get();
        Ok(vec![one])
    };
    let works_there = async |ids: Vec<u32>| {
        let dirs = ids.into_iter().map(|id| (id, owner.worktree.clone()));
        Ok(dirs.collect())
    };
    let start = Instant::now();

    let stopped = owner.stop(LIMITS, runs, works_there);
    let stopped = tokio::time::timeout(60 * DEADLINE, stopped).await;

    let error = stopped.expect("it gives up").unwrap_err();
    let says = "new processes started all the time, and each ended before it could be stopped";
    assert_eq!(error.to_string(), says);
    let looking = Duration::from_secs(looks.get().into());
    assert_eq!(start.elapsed(), looking + LIMITS.grace + LIMITS.kill);
}

/// The same for a while, and then one that goes on. Nothing has the ID of that one, so its
/// signals reach nobody, but it has all its time.
#[tokio::test(start_paused = true)]
async fn the_time_before_the_first_signal_does_not_count_for_a_later_process() {
    let owner = owner(Vec::new());
    let environment = "NOOK_TASK_ID=7 NOOK_WORKTREE=/n/worktrees/app/login";
    let start = Instant::now();
    let looks = std::cell::Cell::new(0);
    let runs = async || {
        looks.set(looks.get() + 1);
        let goes_on = start.elapsed() >= Duration::from_secs(9);
        let mut one = sample(Some("noon"), environment);
        one.process.pid = 99_000_000 + if goes_on { 0 } else { looks.get() };
        Ok(vec![one])
    };
    let works_there = async |ids: Vec<u32>| {
        let dirs = ids.into_iter().map(|id| (id, owner.worktree.clone()));
        Ok(dirs.collect())
    };

    let stopped = owner.stop(LIMITS, runs, works_there);
    let stopped = tokio::time::timeout(DEADLINE, stopped).await;

    let error = stopped.expect("it gives up").unwrap_err();
    assert_eq!(error.to_string(), "a process did not end");
    // SIGTERM after 9 s, SIGKILL 5 s later, and another 5 s to end.
    assert_eq!(start.elapsed(), Duration::from_secs(19));
}

/// Such as while too many files are open.
#[tokio::test]
async fn a_process_that_was_asked_to_end_is_killed_also_if_a_listing_fails() {
    let home = TempHome::new();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let mut left = Started::new(&ignores_sigterm(), &worktree);
    let owner = owner_in(&home, vec![named(&left.0).await]);
    let looks = std::cell::Cell::new(0);

    // The first two looks are before SIGTERM. The third is the next one, and the fifth is
    // right before SIGKILL.
    let runs = async || {
        looks.set(looks.get() + 1);
        if [3, 5].contains(&looks.get()) {
            return Err(io::Error::other("too many open files"));
        }
        running().await
    };
    let elsewhere = owner.stop(AT_ONCE, runs, working_dirs).await;

    assert_eq!(elsewhere.unwrap(), []);
    assert!(left.has_ended());
}

/// Nothing has the ID of this one, so the signal reaches nobody.
#[tokio::test(start_paused = true)]
async fn stopping_gives_up_if_the_processes_cannot_be_listed_any_more() {
    let process = LeftProcess {
        pid: 99_999_999,
        command: "server".to_owned(),
        started: Some("noon".to_owned()),
    };
    let owner = owner(vec![process.clone()]);
    let works_there = async |ids: Vec<u32>| {
        let dirs = ids.into_iter().map(|id| (id, owner.worktree.clone()));
        Ok(dirs.collect())
    };
    // With two looks, it was asked to end, and has 10 s in all.
    for (works, seconds) in [(0, 0), (1, 0), (2, 10)] {
        let looks = std::cell::Cell::new(0);
        let runs = async || {
            looks.set(looks.get() + 1);
            if looks.get() > works {
                return Err(io::Error::other("too many open files"));
            }
            Ok(vec![Running {
                process: process.clone(),
                environment: String::new(),
            }])
        };
        let start = Instant::now();

        let stopped = owner.stop(LIMITS, runs, works_there);
        let stopped = tokio::time::timeout(DEADLINE, stopped).await;

        let error = stopped.expect("it gives up").unwrap_err();
        assert_eq!(error.to_string(), "too many open files");
        let expected = Duration::from_secs(seconds);
        assert_eq!(start.elapsed(), expected, "after {works} looks");
    }
}

#[tokio::test]
async fn a_process_goes_on_and_is_told_if_the_system_does_not_say_where_it_works() {
    let home = TempHome::new();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let script = goes_on();
    let mut silent = Started::new(&script, &worktree);
    let mut left = Started::new(&script, &worktree);
    let both = vec![named(&silent.0).await, named(&left.0).await];

    let fails = async |_| Err(io::Error::other("lsof did not end in 20s"));
    let owner = owner_in(&home, both[..1].to_vec());
    let elsewhere = owner.stop(AT_ONCE, running, fails).await.unwrap();
    assert_eq!(elsewhere, both[..1]);

    // What it says about another process still counts.
    let says_nothing_about_one = async |ids| {
        let mut dirs = working_dirs(ids).await?;
        dirs.remove(&both[0].pid);
        Ok(dirs)
    };
    let owner = owner_in(&home, both.clone());
    let elsewhere = owner.stop(AT_ONCE, running, says_nothing_about_one).await;

    assert_eq!(elsewhere.unwrap(), both[..1]);
    assert!(!silent.has_ended());
    assert!(left.has_ended());
}

/// `running`, but `ids` have the environment of the task the first time, and later one that
/// cannot be read, as while a process starts another program or is ending.
fn with_environment_once(
    ids: &[u32],
    environment: &str,
) -> impl AsyncFn() -> io::Result<Vec<Running>> {
    let was_asked = std::cell::Cell::new(false);
    async move || {
        let mut runs = running().await?;
        let is_first = !was_asked.replace(true);
        for running in &mut runs {
            if ids.contains(&running.process.pid) {
                let environment = if is_first { environment } else { "" };
                environment.clone_into(&mut running.environment);
            }
        }
        Ok(runs)
    }
}

#[tokio::test]
async fn a_process_is_waited_for_also_if_its_environment_cannot_be_read_any_more() {
    let home = TempHome::new();
    let owner = owner_in(&home, Vec::new());
    let ignores = ignores_sigterm();
    let mut left = Started::new(&ignores, &owner.worktree);
    let mut shared = Started::new(&goes_on(), home.path());
    let ids = [left.0.id(), shared.0.id()];
    let worktree = owner.worktree.to_str().unwrap();
    let environment = format!("NOOK_TASK_ID=7{SEPARATOR}NOOK_WORKTREE={worktree}");

    let runs = with_environment_once(&ids, &environment);
    let elsewhere = owner.stop(AT_ONCE, runs, working_dirs).await;

    assert!(left.has_ended());
    let elsewhere = elsewhere.unwrap().into_iter();
    let elsewhere: Vec<_> = elsewhere.map(|process| process.pid).collect();
    assert_eq!(elsewhere, ids[1..], "the user still needs this one");
    assert!(!shared.has_ended());
}

#[tokio::test]
async fn a_process_is_stopped_also_if_the_system_says_only_later_where_it_works() {
    let home = TempHome::new();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let mut left = Started::new(&goes_on(), &worktree);
    let owner = owner_in(&home, vec![named(&left.0).await]);
    let asked = std::cell::Cell::new(0);

    let asks = async |ids| {
        asked.set(asked.get() + 1);
        if asked.get() < ASK_LIMIT {
            return Ok(HashMap::new());
        }
        working_dirs(ids).await
    };
    let elsewhere = owner.stop(AT_ONCE, running, asks).await.unwrap();

    assert_eq!(elsewhere, []);
    assert!(left.has_ended());
}

/// Nobody but the superuser can read the environment of the first process.
#[tokio::test]
async fn a_process_of_another_user_is_listed_and_never_of_the_task() {
    let mut running = running().await.unwrap().into_iter();
    let first = running.find(|running| running.process.pid == 1);
    let first = first.expect("it runs as long as the system");
    assert!(first.process.started.is_some());
    assert!(!owner(Vec::new()).owns(&first));
}

/// The worktree is gone before its last processes are looked for.
#[tokio::test]
async fn a_process_whose_directory_is_gone_still_works_there() {
    let home = TempHome::new();
    let script = goes_on();
    let [worktree, _] = owner_in(&home, Vec::new()).places;
    let mut left = Started::new(&script, &worktree.join("sub"));
    let owner = owner_in(&home, vec![named(&left.0).await]);
    std::fs::remove_dir_all(&worktree).unwrap();

    owner.stop(AT_ONCE, running, working_dirs).await.unwrap();

    assert!(left.has_ended());
}

#[tokio::test]
async fn the_environment_of_a_process_is_told_from_its_arguments() {
    // The programs of macOS hide their environment, and this one does not.
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "system::left::stop::tests::waits_for_its_input"]);
    command.args(["--ignored", "--skip", "ARGUMENT=1"]);
    command.env("NOOK_TEST_LEFT", "yes");
    command.stdin(Stdio::piped());
    let child = Started::with_output(command);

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
    let script = goes_on();
    let mut inside = Started::new(&script, &owner.worktree.join("sub"));
    let _outside = Started::new(&script, home.path());

    assert_eq!(working_in(&owner.worktree).await.unwrap(), [inside.0.id()]);
    owner.stop(AT_ONCE, running, working_dirs).await.unwrap();

    assert!(!inside.has_ended());
}
