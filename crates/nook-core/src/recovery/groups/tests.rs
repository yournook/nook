use std::cell::Cell;
use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nook_test_support::{
    TempHome, TestRepo, kill_process_group, live_processes_in_group, wait_until,
};
use tokio::task::spawn_blocking;
use tokio::time::Instant;

use super::{
    HOLDS, Members, Owner, Patience, Proof, Recorded, look, look_at_others, look_until,
    members_now, members_of, others_now, stop_with, take,
};
use crate::check::event::samples::sample_result;
use crate::daemon::START_TIMEOUT;
use crate::environment::LOGIN_SHELL_TIMEOUT;
use crate::event::{Event, LeftProcess, ProcessGroupStarted, ProcessesLeft};
use crate::left::remove::{NeededBy, stop_left};
use crate::left::stop::is_same;
use crate::left::{Trace, group};
use crate::paths::NookDir;
use crate::recovery::event::Leader;
use crate::recovery::{boot_id, recover_in};
use crate::start_time::{StartTime, ToStop};
use crate::store::EventStore;
use crate::store::fixture::{change, created};
use crate::task::TaskState::{
    Cleaned, Error as Errored, Failed, Passed, Preparing, Queued, Running, Verifying,
};
use crate::task::{TaskId, TaskState};
use crate::task_dir::{self, Whose};
use crate::task_log::Step;

/// Nobody says in time what runs of `groups`, which may all still run then.
pub(in crate::recovery) fn nobody_says(mut groups: Vec<&mut super::Group>) {
    let silent = |group: &&mut super::Group| Members {
        processes: vec![LeftProcess {
            pid: group.orphan.id(),
            command: String::new(),
            started: None,
        }],
        is_unsaid: true,
        ..Members::default()
    };
    let answers = groups.iter().map(silent).collect();
    assert!(groups.is_empty() || !take(&mut groups, Ok(answers)));
}

/// A process that leads its own group, and ends with the test.
pub(in crate::recovery) struct Group {
    /// The IDs of the groups that it can have.
    ids: Vec<u32>,
    /// The process that stays.
    stays: u32,
    /// It can wait for its input to end.
    _input: Option<ChildStdin>,
}

impl Drop for Group {
    fn drop(&mut self) {
        for id in &self.ids {
            kill_process_group(*id);
        }
    }
}

impl Group {
    /// Returns once the process works in `dir`.
    pub(in crate::recovery) fn in_dir(dir: &Path) -> Self {
        Self::of("", dir)
    }

    /// The group whose leader does what `first` says. Whoever comes through that stays.
    pub(in crate::recovery) fn of(first: &str, dir: &Path) -> Self {
        let test = std::process::id();
        let script = format!("{first} syswrite STDOUT, qq($$\\n); sleep 1 while kill 0, {test}");
        let mut command = Command::new("perl");
        command.args(["-e", &script]).current_dir(dir);
        Self::start(command)
    }

    /// Like [`of`](Self::of), but what stays shows its environment, which has `variables`. The
    /// programs of macOS hide it.
    fn with_environment(first: &str, dir: &Path, variables: &[(&str, &str)]) -> Self {
        let mut command = Command::new("perl");
        let script = format!("$| = 1; {first} print qq($$\\n); exec @ARGV");
        command.args(["-e", &script]);
        command.arg(std::env::current_exe().unwrap());
        command.args(["--exact", "left::stop::tests::waits_for_its_input"]);
        command.arg("--ignored").env("NOOK_TEST_LEFT", "yes");
        command.envs(variables.iter().copied()).current_dir(dir);
        Self::start(command)
    }

    fn start(mut command: Command) -> Self {
        let is_perl_alone = command.get_args().count() == 2;
        // Not for one that leads a session, which must not lead a group before.
        if !{ command.get_args() }.any(|arg| arg.to_string_lossy().contains("setsid")) {
            command.process_group(0);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
        let id = child.id();
        let input = child.stdin.take();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let stays = line.trim().parse().unwrap();
        if !is_perl_alone {
            // The program that it became says that its test runs.
            while !line.contains("running 1 test") {
                line.clear();
                assert_ne!(output.read_line(&mut line).unwrap(), 0);
            }
        }
        if stays == id {
            // As `init` does for a process whose daemon is gone.
            std::thread::spawn(move || child.wait());
        } else {
            child.wait().unwrap();
        }
        Self {
            ids: vec![id, stays],
            stays,
            _input: input,
        }
    }

    /// What a step leaves whose leader has ended, as after the hangup of its terminal if it was `on_a_terminal`.
    /// It shows no environment, and is in a group of its own then. Returns its mark too.
    async fn without_leader(on_a_terminal: bool, dir: &Path) -> (Self, String) {
        let own_group = if on_a_terminal { "setpgid 0, 0;" } else { "" };
        let test = std::process::id();
        let script = format!(
            "use POSIX; $SIG{{HUP}} = 'IGNORE'; exit if fork; {own_group} \
             open F, '>', 'new'; print F $$; close F; rename 'new', 'stays'; \
             sleep 1 while kill 0, {test}"
        );
        let mut command = tokio::process::Command::new("perl");
        command.args(["-e", &script]).current_dir(dir);
        command.stdout(Stdio::null());
        let size = crate::terminal::TerminalSize {
            rows: 24.try_into().unwrap(),
            cols: 80.try_into().unwrap(),
        };
        let terminal = on_a_terminal.then(|| crate::spawn::open_terminal(size).unwrap());
        let (_ours, its) = terminal.unzip();
        let name = dir.join("pipe");
        let (mut leader, pipe) = crate::spawn::spawn_leader(command, its, &name).unwrap();
        let id = leader.id().unwrap();
        leader.wait().await.unwrap();
        let stays = wait_until(LONG, || {
            let written = std::fs::read_to_string(dir.join("stays"));
            written.map_err(|error| error.to_string())
        });
        let stays = stays.parse().unwrap();
        // As in a daemon that is killed, the other end of the pipe is closed now.
        let mark = Trace::new(pipe).unwrap().mark().unwrap();
        let group = Self {
            ids: vec![id, stays],
            stays,
            _input: None,
        };
        (group, mark)
    }

    pub(in crate::recovery) fn runs(&self) -> bool {
        { self.ids.iter() }.any(|id| !live_processes_in_group(*id).is_empty())
    }

    /// What is recorded of a step that is this group.
    pub(in crate::recovery) async fn recorded(&self, boot: &str) -> ProcessGroupStarted {
        let leader_started = group::started(self.ids[0]).await;
        assert!(leader_started.is_some());
        self.started(boot, leader_started)
    }

    /// The same if its leader had `started` at another time than it did.
    pub(in crate::recovery) fn started(
        &self,
        boot: &str,
        started: Option<String>,
    ) -> ProcessGroupStarted {
        let leader = Leader {
            pgid: self.ids[0],
            started,
            mark: None,
        };
        ProcessGroupStarted::new(leader, boot.to_owned(), None)
    }
}

/// Long enough for every machine. A test that passes does not wait for it.
const LONG: Duration = Duration::from_secs(60);

/// When no process here started.
fn long_ago() -> String {
    "Fri Dec 5 09:01:02 1997".to_owned()
}

/// The registered project `app` with a task that has a worktree.
pub(in crate::recovery) struct App {
    pub(in crate::recovery) home: TempHome,
    pub(in crate::recovery) nook: NookDir,
    pub(in crate::recovery) store: EventStore,
    pub(in crate::recovery) id: TaskId,
}

impl App {
    /// Its task is over.
    pub(in crate::recovery) fn new() -> Self {
        let mut app = Self::preparing();
        app.goes(Preparing, Errored);
        app
    }

    pub(in crate::recovery) fn preparing() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let repo = TestRepo::init(home.path().join("repo"));
        home.register_project("app", repo.path());
        let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
        let mut created = created("nook/1");
        created.worktree = home.path().join("worktree");
        std::fs::create_dir(&created.worktree).unwrap();
        let id = store.create_task(|_| created).unwrap().id;
        Self {
            home,
            nook,
            store,
            id,
        }
    }

    pub(in crate::recovery) fn state(&self) -> TaskState {
        self.store.task(self.id).unwrap().state
    }

    pub(in crate::recovery) fn worktree(&self) -> PathBuf {
        self.home.path().join("worktree")
    }

    /// The environment of the steps of the task.
    fn variables(&self) -> [(&'static str, String); 2] {
        let worktree = self.worktree().to_str().unwrap().to_owned();
        [
            ("NOOK_TASK_ID", self.id.to_string()),
            ("NOOK_WORKTREE", worktree),
        ]
    }

    pub(in crate::recovery) fn goes(&mut self, from: TaskState, to: TaskState) {
        let change = change(from, to, "test");
        self.store.change_state(self.id, change).unwrap();
    }

    /// Records that `started` runs a step, and starts a daemon in `boot`.
    async fn recover(&mut self, started: ProcessGroupStarted, boot: Option<&str>) {
        self.store.record_process_group(self.id, started).unwrap();
        recover_in(&self.nook, boot).await.unwrap();
    }

    fn all_left(&self) -> Vec<ProcessesLeft> {
        let events = self.store.events(self.id).unwrap().into_iter();
        let left = events.filter_map(|recorded| match recorded.event {
            Event::ProcessesLeft(left) => Some(left),
            _ => None,
        });
        left.collect()
    }

    /// The steps that have left something according to the records, with the IDs.
    pub(in crate::recovery) fn left(&self) -> Vec<(String, Vec<u32>)> {
        let ids = |left: &ProcessesLeft| left.processes.iter().map(|it| it.pid).collect();
        let left = self.all_left().into_iter();
        left.map(|left| (left.step.clone(), ids(&left))).collect()
    }

    /// Stops what the task left, as before its worktree goes. Returns what needs its files.
    async fn stop_left(&self) -> NeededBy {
        let (nook, id) = (self.nook.clone(), self.id);
        let stop = move || {
            let project = "app".parse().unwrap();
            let store = EventStore::open(&nook, &project).unwrap();
            let task = store.task(id).unwrap();
            stop_left(&nook, &project, &store, &task)
        };
        spawn_blocking(stop).await.unwrap()
    }
}

fn borrowed<'a>(variables: &'a [(&'static str, String)]) -> Vec<(&'a str, &'a str)> {
    let variables = variables.iter();
    variables.map(|(name, it)| (*name, it.as_str())).collect()
}

#[tokio::test]
async fn a_teardown_is_stopped_wherever_it_works() {
    let mut app = App::new();
    for dir in [app.worktree(), app.home.path().to_owned()] {
        let group = Group::in_dir(&dir);

        app.recover(group.recorded("now").await, Some("now")).await;

        assert!(!group.runs(), "{}", dir.display());
        assert_eq!(app.left(), []);
    }
    assert_eq!(app.state(), Errored);
}

/// Such as the shell of a person that got the ID of the group after the step had ended. It works in
/// the worktree, and neither this daemon nor a later one stops it, also not when the worktree goes.
#[tokio::test]
async fn a_group_that_is_not_proven_goes_on_for_good_and_is_told() {
    let boot = boot_id().unwrap();
    for is_active in [true, false] {
        let mut app = App::preparing();
        app.goes(Preparing, if is_active { Running } else { Errored });
        let step = if is_active { "agent" } else { "teardown" };
        let group = Group::in_dir(&app.worktree());

        // Nobody knows when its leader started.
        app.recover(group.started(&boot, None), Some(&boot)).await;

        assert!(group.runs());
        let told = [(step.to_owned(), vec![group.stays])];
        assert_eq!(app.left(), told);
        assert_eq!(app.state(), Errored);
        recover_in(&app.nook, Some(&boot)).await.unwrap();
        assert_eq!(app.left(), told, "it is told once");

        // Nobody knows what it is, so it may need the temporary files.
        assert_eq!(app.stop_left().await, NeededBy::Unknown);
        assert!(group.runs());
    }
}

/// The system gives out the ID of a leader again only once nothing is left of its group. The process
/// that has it now can even have the environment of the task, such as a shell that somebody opened
/// from its agent.
#[tokio::test]
async fn a_group_whose_leader_is_another_process_now_is_gone_and_nothing_is_told() {
    let boot = boot_id().unwrap();
    for is_active in [true, false] {
        for has_environment in [true, false] {
            let mut app = App::preparing();
            app.goes(Preparing, if is_active { Running } else { Errored });
            let variables = app.variables();
            let group = if has_environment {
                Group::with_environment("", &app.worktree(), &borrowed(&variables))
            } else {
                Group::in_dir(&app.worktree())
            };

            let recorded = group.started(&boot, Some(long_ago()));
            app.recover(recorded, Some(&boot)).await;

            assert!(group.runs());
            assert_eq!(app.left(), []);
            assert_eq!(app.state(), Errored);
            let reason = app.store.task(app.id).unwrap().reason;
            assert!(!reason.contains("may still run"), "{reason}");
            if !has_environment {
                // Nothing of the task needs its temporary files.
                assert_eq!(app.stop_left().await, NeededBy::Nothing);
                assert!(group.runs());
            }
        }
    }
}

/// What is found of the process that has the ID now says nothing about the group, whatever it is.
#[tokio::test]
async fn a_group_that_is_gone_stays_so() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let leader = running.recorded("now").await.leader();
    let process = LeftProcess {
        pid: running.stays,
        command: "perl".to_owned(),
        started: leader.started.clone(),
    };
    let found = |proof| {
        let processes = vec![process.clone()];
        Ok(vec![Members {
            processes,
            proof,
            ..Members::default()
        }])
    };
    let nothing = || Ok(vec![Members::default()]);
    // It can have been proven before, and its ID was given out again while it was stopped.
    for before in [Proof::Unknown, Proof::Proven] {
        // A process can start after the list was made, but not after each of two.
        for looks in [vec![found(Proof::Gone)], vec![nothing(), nothing()]] {
            // Its step is one of which something may run whenever there is no list.
            let of = (app.id, Step::Agent);
            let whose = Whose::Task(app.id);
            let group = super::Group::new(of, leader.clone(), whose, &app.worktree());
            let mut group = group.unwrap();
            assert!(take(&mut [&mut group], found(before)));
            assert!(group.still_runs(app.id).is_some());

            for found in looks {
                take(&mut [&mut group], found);
            }
            for found in [found(Proof::Proven), nothing(), Err(failed())] {
                assert_eq!(group.still_runs(app.id), None, "{before:?}");
                assert!(take(&mut [&mut group], found) || group.proof == Proof::Gone);
                assert_eq!(group.still_runs(app.id), None, "{before:?}");
                assert_eq!(group.proof, Proof::Gone);
            }
        }
    }
}

/// Only then the daemon looks again later. Each row is what the looks at one group have found.
#[tokio::test]
async fn a_group_is_open_until_everything_was_said_that_can_prove_it() {
    use Proof::{Gone, Proven, Unknown};
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let all = |proof| Members {
        is_all_said: true,
        ..there(&running, proof)
    };
    let list = |proof| there(&running, proof);
    for (looks, is_open) in [
        (vec![Err(failed())], true),
        (vec![Ok(unsaid(&running))], true),
        (vec![Ok(all(Unknown))], false),
        // It has to end, however much is said of it.
        (vec![Ok(all(Proven))], true),
        (vec![Ok(all(Proven)), Err(failed())], true),
        // A list says less, so it changes nothing.
        (vec![Ok(all(Unknown)), Ok(list(Unknown))], false),
        (vec![Ok(all(Unknown)), Err(failed())], false),
        (vec![Ok(unsaid(&running)), Ok(list(Unknown))], true),
        // What was proven was replaced, and nothing proves the others.
        (vec![Ok(all(Proven)), Ok(list(Unknown))], true),
        (vec![Ok(all(Proven)), Ok(all(Unknown))], false),
        // Its ID was given out again before the second look.
        (vec![Err(failed()), Ok(all(Gone))], false),
    ] {
        let mut group = made_up(&app, &running);
        assert!(!group.is_open(), "nobody has looked");
        let case = format!("{looks:?}");
        for found in looks {
            take(&mut [&mut group], found.map(|found| vec![found]));
        }
        assert_eq!(group.is_open(), is_open, "{case}");
    }
}

/// Its processes are short, and each starts the next one. Each list has one that ended before anybody
/// looked at it, so no number of them says that nothing is left.
#[tokio::test]
async fn a_group_whose_processes_end_before_the_look_is_not_gone() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let ended = || Members {
        is_unsaid: true,
        ..Members::default()
    };
    // The job of an agent can be in another group than the one that is gone.
    let nobody = Leader {
        pgid: i32::MAX.unsigned_abs(),
        started: Some(long_ago()),
        mark: None,
    };
    let of = (app.id, Step::Agent);
    let job = super::Group::new(of, nobody, Whose::Task(app.id), &app.worktree()).unwrap();
    for mut group in [made_up(&app, &running), job] {
        for found in [ended(), ended(), Members::default(), ended()] {
            assert!(!take(&mut [&mut group], Ok(vec![found])));
            assert!(group.is_open());
        }
        // One empty list is no proof either, for the job can have ended before anybody asked for its session.
        for is_last in [false, true] {
            let is_known = take(&mut [&mut group], Ok(vec![Members::default()]));
            assert_eq!((is_known, group.may_run()), (is_last, !is_last));
        }
    }
}

/// Right before SIGKILL, `ps` can fail for the only process whose start still proves the group.
#[tokio::test]
async fn a_group_stays_proven_if_the_system_says_nothing_of_the_process_that_proves_it() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let silent = |pid| {
        let mut found = there(&running, Proof::Unknown);
        found.processes[0].pid = pid;
        found.processes[0].started = None;
        found
    };
    let other = running.stays + 1;
    for (before, found, proof, is_known) in [
        (Proof::Proven, silent(running.stays), Proof::Proven, false),
        // Nobody knew that one, so what proved the group is gone.
        (Proof::Proven, silent(other), Proof::Unknown, true),
        (Proof::Unknown, silent(running.stays), Proof::Unknown, true),
        // Its start is another one, or something else proves the group.
        (
            Proof::Proven,
            there(&running, Proof::Unknown),
            Proof::Unknown,
            true,
        ),
        (
            Proof::Proven,
            there(&running, Proof::Proven),
            Proof::Proven,
            true,
        ),
    ] {
        let mut group = made_up(&app, &running);
        assert!(take(&mut [&mut group], Ok(vec![there(&running, before)])));
        let case = format!("{before:?} {found:?}");

        assert_eq!(take(&mut [&mut group], Ok(vec![found])), is_known, "{case}");

        assert_eq!(group.proof, proof, "{case}");
        if !is_known {
            let left = group.left.unwrap();
            assert_eq!(left[0].started, Some(long_ago()), "{case}");
        }
    }
}

/// Another process proves the group now, and can be the first one to end.
#[tokio::test]
async fn the_start_that_is_known_of_a_process_stays_if_the_system_says_nothing_of_it() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let mut group = made_up(&app, &running);
    let with_leader = |started| {
        let mut found = there(&running, Proof::Proven);
        found.processes.push(LeftProcess {
            pid: running.stays + 1,
            command: "job".to_owned(),
            started,
        });
        found
    };
    take(
        &mut [&mut group],
        Ok(vec![with_leader(Some("then".to_owned()))]),
    );

    assert!(take(&mut [&mut group], Ok(vec![with_leader(None)])));

    let job = &group.left.unwrap()[1];
    assert_eq!(job.started.as_deref(), Some("then"));
}

/// The group has ended, and a job of a person has its ID by now. `ps` says nothing of its leader, which has
/// the ID of the one that proved the group, and everything of another process of it (#665).
#[tokio::test]
async fn an_answer_that_proves_nothing_adds_nothing_to_what_does() {
    let mut app = App::new();
    let running = Group::in_dir(&app.worktree());
    let mut group = made_up(&app, &running);
    let leader = there(&running, Proof::Proven).processes.remove(0);
    let other = LeftProcess {
        pid: leader.pid + 1,
        command: "job of a person".to_owned(),
        started: Some("now".to_owned()),
    };
    let silent = LeftProcess {
        command: String::new(),
        started: None,
        ..leader.clone()
    };
    let unproven = |processes: &[&LeftProcess]| Members {
        processes: processes.iter().copied().cloned().collect(),
        ..Members::default()
    };
    // What a look says of the group, and what it was given that can prove it.
    let mut looks = async |found: Members, expected: &[&LeftProcess]| {
        let found = Cell::new(Some(found));
        let ask = async |groups: &[Recorded<'_>], _: &Patience| {
            assert!(groups[0].proven.iter().eq(expected.iter().copied()));
            Ok(found.take().into_iter().collect())
        };
        let patience = Patience::until(Instant::now() + LONG);
        look(ask, &mut [&mut group], &patience).await;
        (group.proof, group.now, group.clone())
    };

    looks(there(&running, Proof::Proven), &[]).await;
    let (proof, now, waits) = looks(unproven(&[&silent, &other]), &[&leader]).await;
    assert_eq!((proof, now), (Proof::Proven, Proof::Unknown));
    // If the time ends here, only the one that was proven is recorded as one of the task.
    waits.record(&mut app.store).unwrap();
    let unknown = LeftProcess {
        started: None,
        ..other.clone()
    };
    assert_eq!(app.all_left()[0].processes, [leader.clone(), unknown]);

    // Its leader has ended, so nothing is left that was proven.
    let (proof, now, lost) = looks(unproven(&[&other]), &[&leader]).await;
    assert_eq!((proof, now), (Proof::Unknown, Proof::Unknown));
    lost.record(&mut app.store).unwrap();
    assert_eq!(app.all_left()[1].processes[0].started, None);
    let (proof, ..) = looks(unproven(&[&silent, &other]), &[]).await;
    assert_eq!(proof, Proof::Unknown, "its start was only known before");
}

/// So that the next look can begin with the others, if there was not enough time for all.
#[tokio::test]
async fn it_is_known_how_often_somebody_has_looked_at_each_process() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let mut group = made_up(&app, &running);
    let patience = Patience::until(Instant::now() + LONG);
    for (known, asked) in [
        (vec![], vec![7, 8]),
        (vec![(7, 1), (8, 1)], vec![8]),
        (vec![(7, 1), (8, 2)], vec![]),
    ] {
        let ask = async |groups: &[Recorded<'_>], _: &Patience| {
            assert_eq!(*groups[0].asked, known.iter().copied().collect());
            Ok(vec![Members {
                asked: asked.clone(),
                ..there(&running, Proof::Unknown)
            }])
        };
        assert!(look(ask, &mut [&mut group], &patience).await);
    }
}

/// Before a signal, nobody looks at most of the processes. A person still has to see later what they are.
#[tokio::test]
async fn what_a_process_is_stays_known_if_nobody_looks_at_it_again() {
    let mut app = App::new();
    let running = Group::in_dir(&app.worktree());
    for (proof, started) in [(Proof::Proven, Some(long_ago())), (Proof::Unknown, None)] {
        let mut group = made_up(&app, &running);
        take(&mut [&mut group], Ok(vec![there(&running, proof)]));
        let mut silent = there(&running, proof);
        silent.processes[0].command.clear();
        silent.processes[0].started = None;

        take(&mut [&mut group], Ok(vec![silent]));

        group.record(&mut app.store).unwrap();
        let recorded = app.all_left().pop().unwrap().processes.remove(0);
        assert_eq!((&*recorded.command, recorded.started), ("perl", started));
    }
}

/// Of the process that proves the second one, `ps` says nothing in any list.
#[tokio::test(start_paused = true)]
async fn a_group_of_which_nobody_can_say_anything_does_not_hold_up_another_one() {
    let app = App::new();
    let [first, second] = [(); 2].map(|()| Group::of(IGNORES, &app.worktree()));
    let mut groups = [&first, &second].map(|running| made_up(&app, running));
    let found = |second_says: bool| {
        let first = if first.runs() {
            there(&first, Proof::Proven)
        } else {
            Members::default()
        };
        let mut second = there(&second, Proof::Proven);
        if !second_says {
            second.proof = Proof::Unknown;
            second.processes[0].started = None;
        }
        Ok(vec![first, second])
    };
    let ask = async |_: &[Recorded<'_>], _: &Patience| found(true);
    let time = four_five_eight();
    let is_early = |now: Instant| time.ask < now && now < time.kill;
    let listed_early = Cell::new(0);
    let list = async |_: &[Recorded<'_>], _: &Patience| {
        listed_early.set(listed_early.get() + usize::from(is_early(Instant::now())));
        found(false)
    };

    stop_with(ask, list, no_others, groups.each_mut().into(), true, time).await;

    wait_until_ended(&first);
    // It has all of the time between them to end after its SIGTERM.
    assert!(listed_early.get() <= 1, "{}", listed_early.get());
    assert!(second.runs(), "no list has proved it");
    assert_eq!(groups[1].proof, Proof::Proven);
    assert!(groups[1].is_open());
}

#[tokio::test]
async fn a_group_without_the_start_of_its_leader_can_be_mistaken_for_a_later_one() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    for started in [Some(long_ago()), None] {
        let is_known = started.is_some();
        let leader = running.started("now", started).leader();
        let of = (app.id, Step::Teardown);
        let group = super::Group::new(of, leader, Whose::Task(app.id), &app.worktree());
        assert_eq!(group.unwrap().is_unmistakable(), is_known);
    }
}

/// What the system says if it cannot list the processes.
pub(in crate::recovery) fn failed() -> std::io::Error {
    std::io::Error::other("too many open files")
}

/// The job of an agent on a terminal has a group of its own. That of the agent is gone, so only a list
/// can say whether there is a job.
#[tokio::test]
async fn without_a_list_only_what_has_ended_for_certain_is_forgotten() {
    let mut app = App::new();
    let (running, _) = Group::without_leader(true, &app.worktree()).await;
    let ended = i32::MAX.unsigned_abs();
    let started = |pid| LeftProcess {
        pid,
        command: "job".to_owned(),
        started: Some("then".to_owned()),
    };
    let (id, worktree) = (app.id, app.worktree());
    let new = |step| {
        let leader = running.started("now", Some(long_ago())).leader();
        super::Group::new((id, step), leader, Whose::Task(id), &worktree).unwrap()
    };

    // Nobody has looked yet.
    for (step, may_run) in [(Step::Agent, true), (Step::Teardown, false)] {
        let mut group = new(step);
        assert!(!take(&mut [&mut group], Err(failed())));
        assert_eq!(group.still_runs(app.id).is_some(), may_run);
    }

    // A look has worked before.
    let mut group = new(Step::Teardown);
    let members = |ids: &[u32]| Members {
        processes: ids.iter().copied().map(started).collect(),
        proof: Proof::Proven,
        ..Members::default()
    };
    let found = members(&[running.stays, ended]);
    assert!(take(&mut [&mut group], Ok(vec![found])));
    assert!(!take(&mut [&mut group], Err(failed())));
    assert_eq!(group.proof, Proof::Proven);
    group.record(&mut app.store).unwrap();
    assert_eq!(app.all_left()[0].processes, [started(running.stays)]);

    let mut group = new(Step::Teardown);
    assert!(take(&mut [&mut group], Ok(vec![members(&[ended])])));
    assert!(!take(&mut [&mut group], Err(failed())));
    assert_eq!(group.still_runs(app.id), None);
}

/// An agent on a terminal gets a hangup when the daemon dies, and what it left can ignore that. The
/// programs of macOS hide their environment, so only the file that they inherited proves them.
#[tokio::test]
async fn a_rest_of_a_step_is_stopped_if_it_has_the_file_of_the_step_open() {
    for on_a_terminal in [true, false] {
        for is_of_the_step in [true, false] {
            let mut app = App::new();
            let (group, mark) = Group::without_leader(on_a_terminal, &app.worktree()).await;
            assert_ne!(group.stays, group.ids[0]);
            let leader = Leader {
                mark: Some(if is_of_the_step {
                    mark
                } else {
                    format!("{mark}0")
                }),
                ..group.started("now", Some(long_ago())).leader()
            };

            let started = ProcessGroupStarted::new(leader, "now".to_owned(), None);
            app.recover(started, Some("now")).await;

            assert_eq!(group.runs(), !is_of_the_step, "{on_a_terminal}");
            let told = [("teardown".to_owned(), vec![group.stays])];
            let told = if is_of_the_step { &[][..] } else { &told };
            assert_eq!(app.left(), told, "{on_a_terminal}");
        }
    }
}

/// The agent has ended, and the next one in a new conversation can wait for days until its project
/// goes on. Another program can get the ID of the group meanwhile.
#[tokio::test]
async fn the_group_of_an_agent_that_left_its_conversation_is_over() {
    let mut app = App::preparing();
    app.goes(Preparing, Running);
    let group = Group::in_dir(&app.worktree());
    let started = group.started("now", None);
    app.store.record_process_group(app.id, started).unwrap();
    let reason = "the conversation is gone".to_owned();
    app.store.record_conversation_left(app.id, reason).unwrap();

    recover_in(&app.nook, Some("now")).await.unwrap();

    assert!(group.runs());
    assert_eq!(app.left(), []);
    let task = app.store.task(app.id).unwrap();
    assert_eq!(task.state, Errored);
    assert!(!task.reason.contains("may still run"), "{}", task.reason);
}

/// Another process of the group can have started at the same time as the leader.
#[tokio::test]
async fn a_group_whose_leader_has_ended_goes_on_and_is_told() {
    let mut app = App::new();
    let group = Group::of("exit if fork;", &app.worktree());
    assert_ne!(group.stays, group.ids[0]);

    let recorded = group.started("now", group::started(group.stays).await);
    app.recover(recorded, Some("now")).await;

    assert!(group.runs());
    assert_eq!(app.left(), [("teardown".to_owned(), vec![group.stays])]);
}

/// What ran in the group of the step, or on the terminal that its leader had, after that has ended.
#[tokio::test]
async fn a_rest_of_a_step_is_stopped_if_its_environment_is_that_of_the_task() {
    let on_a_terminal = "use POSIX; setsid; exit if fork; setpgid 0, 0;";
    for first in ["exit if fork;", on_a_terminal] {
        for is_of_the_task in [true, false] {
            let mut app = App::new();
            let mut variables = app.variables();
            if !is_of_the_task {
                variables[0].1 = "4242".to_owned();
            }
            let group = Group::with_environment(first, &app.worktree(), &borrowed(&variables));
            assert_ne!(group.stays, group.ids[0]);

            app.recover(group.started("now", Some(long_ago())), Some("now"))
                .await;

            assert_eq!(group.runs(), !is_of_the_task, "{first}");
            let told = [("teardown".to_owned(), vec![group.stays])];
            let told = if is_of_the_task { &[][..] } else { &told };
            assert_eq!(app.left(), told, "{first}");
        }
    }
}

/// Nothing is stopped then, and it is not taken for a step that has ended.
#[tokio::test]
async fn a_step_may_still_run_if_the_processes_cannot_be_listed() {
    let mut app = App::new();
    let running = Group::in_dir(&app.worktree());
    let leader = running.recorded("now").await.leader();
    let gone = Leader {
        pgid: i32::MAX.unsigned_abs(),
        started: Some(long_ago()),
        mark: None,
    };
    let [mut group, mut gone] = [leader, gone].map(|leader| {
        let of = (app.id, Step::Teardown);
        super::Group::new(of, leader, Whose::Task(app.id), &app.worktree()).unwrap()
    });

    take(&mut [&mut group, &mut gone], Err(failed()));

    let says = format!("its process group {} may still run", running.stays);
    assert_eq!(group.still_runs(app.id), Some(says));
    let other = TaskId::new(app.id.get() + 1).unwrap();
    assert_eq!(group.still_runs(other), None);
    assert_eq!(gone.still_runs(app.id), None);
    for group in [group, gone] {
        assert_eq!(group.proof, Proof::Unknown);
        group.record(&mut app.store).unwrap();
    }
    assert_eq!(app.left(), [("teardown".to_owned(), vec![])]);
    assert_eq!(app.stop_left().await, NeededBy::Unknown);
}

/// What a leader does that gives its group to a process that nothing proves, once it is told to
/// [hand it over](hand_over). It is as if the group had ended, and a shell of a person had got its ID.
fn hands_over(first: &str) -> String {
    let test = std::process::id();
    // Whoever takes over says its ID too, when nobody reads it anymore.
    format!(
        "{first} $SIG{{PIPE}} = 'IGNORE'; syswrite STDOUT, qq($$\\n); \
         until (-e 'go') {{ select undef, undef, undef, 0.01; exit if !kill 0, {test} }} \
         exit if fork;"
    )
}

/// Lets the leader of `group`, which [`hands_over`] in `dir`, do so. Returns who is there then.
fn hand_over(group: &Group, dir: &Path) -> u32 {
    std::fs::write(dir.join("go"), "").unwrap();
    wait_until(LONG, || match live_processes_in_group(group.ids[0])[..] {
        [other] if other != group.ids[0] => Ok(other),
        _ => Err("the leader is still there"),
    })
}

/// The recorded `groups` of the teardown of the task of `app`.
async fn recorded<const N: usize>(app: &App, groups: [&Group; N]) -> [super::Group; N] {
    let mut leaders = Vec::new();
    for group in groups {
        leaders.push(group.recorded("now").await.leader());
    }
    let of = (app.id, Step::Teardown);
    let new = |leader| super::Group::new(of, leader, Whose::Task(app.id), &app.worktree()).unwrap();
    let groups: Vec<_> = leaders.into_iter().map(new).collect();
    groups.try_into().ok().unwrap()
}

/// The time to stop groups that get `grace` between the two signals.
fn with_grace(grace: Duration) -> ToStop {
    let now = Instant::now();
    ToStop {
        ask: now + LONG,
        kill: now + grace,
        end: now + LONG,
    }
}

/// Lists the processes, however little time there is.
async fn list(groups: &[Recorded<'_>], _: &Patience) -> std::io::Result<Vec<Members>> {
    members_now(groups, &Patience::until(Instant::now() + LONG)).await
}

/// Like [`list`], with every proof.
async fn ask(groups: &[Recorded<'_>], _: &Patience) -> std::io::Result<Vec<Members>> {
    members_of(groups, &Patience::until(Instant::now() + LONG)).await
}

/// Like [`list`], with the start of what did not prove its group before.
async fn others(groups: &[Recorded<'_>], _: &Patience) -> std::io::Result<Vec<Members>> {
    others_now(groups, &Patience::until(Instant::now() + LONG)).await
}

/// Nobody can say what else is in the groups that got a signal.
pub(in crate::recovery) async fn no_others(
    _: &[Recorded<'_>],
    _: &Patience,
) -> std::io::Result<Vec<Members>> {
    Err(failed())
}

/// Lets so much time pass that an ID can be given out again, without waiting for it.
async fn let_an_id_be_given_out_again() {
    tokio::time::pause();
    tokio::time::advance(HOLDS).await;
    tokio::time::resume();
}

/// Does what `list` does, but the first list after SIGTERM comes late and proves nothing.
fn unproven_after_sigterm(
    list: impl AsyncFn(&[Recorded<'_>], &Patience) -> std::io::Result<Vec<Members>>,
) -> impl AsyncFn(&[Recorded<'_>], &Patience) -> std::io::Result<Vec<Members>> {
    let listed = Cell::new(0);
    async move |groups: &[Recorded<'_>], patience: &Patience| {
        listed.set(listed.get() + 1);
        if listed.get() == 2 {
            let_an_id_be_given_out_again().await;
        }
        let mut found = list(groups, patience).await?;
        if listed.get() == 2 {
            for it in &mut found {
                it.proof = Proof::Unknown;
            }
        }
        Ok(found)
    }
}

/// The group of the teardown that `running` is. Nothing is looked up, for a clock that does not run.
pub(in crate::recovery) fn made_up(app: &App, running: &Group) -> super::Group {
    let leader = Leader {
        pgid: running.ids[0],
        started: Some(long_ago()),
        mark: None,
    };
    let of = (app.id, Step::Teardown);
    super::Group::new(of, leader, Whose::Task(app.id), &app.worktree()).unwrap()
}

/// The answer that `running` is there, with this `proof`.
pub(in crate::recovery) fn there(running: &Group, proof: Proof) -> Members {
    let process = LeftProcess {
        pid: running.stays,
        command: "perl".to_owned(),
        started: Some(long_ago()),
    };
    Members {
        processes: vec![process],
        proof,
        ..Members::default()
    }
}

/// The answer that `running` is there, and that nobody can say whether it has the file of the step.
fn unsaid(running: &Group) -> Members {
    Members {
        is_unsaid: true,
        ..there(running, Proof::Unknown)
    }
}

/// Fails if `running` does not end, which it does a moment after the signal.
pub(in crate::recovery) fn wait_until_ended(running: &Group) {
    wait_until(LONG, || (!running.runs()).then_some(()).ok_or("it runs"));
}

pub(in crate::recovery) const IGNORES: &str = "$SIG{TERM} = 'IGNORE';";

/// The time to stop groups of a daemon whose login shell was quick.
fn four_five_eight() -> ToStop {
    let start = Instant::now();
    let [ask, kill, end] = [4, 5, 8].map(|it| start + Duration::from_secs(it));
    ToStop { ask, kill, end }
}

/// To ask for the open files is slow, and no time may be left after that.
#[tokio::test(start_paused = true)]
async fn a_group_that_a_list_proves_is_killed_right_after_it_and_nothing_is_asked() {
    for is_last_moment in [true, false] {
        let app = App::new();
        let running = Group::of(IGNORES, &app.worktree());
        let mut group = made_up(&app, &running);
        let time = four_five_eight();
        let (asked, listed) = (Cell::new(0), Cell::new(0));
        let ask = async |_: &[Recorded<'_>], _: &Patience| {
            asked.set(asked.get() + 1);
            Ok(vec![there(&running, Proof::Proven)])
        };
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            listed.set(listed.get() + 1);
            if listed.get() == 2 && is_last_moment {
                tokio::time::sleep_until(time.end).await;
            }
            Ok(vec![there(&running, Proof::Proven)])
        };

        stop_with(ask, list, no_others, vec![&mut group], true, time).await;

        wait_until_ended(&running);
        assert_eq!(asked.get(), 1);
        assert_eq!(listed.get() == 2, is_last_moment, "else it is tried again");
    }
}

#[tokio::test(start_paused = true)]
async fn sigterm_can_come_late_but_not_in_the_time_that_sigkill_needs() {
    // The time for SIGTERM is over after 5 seconds, and half of the rest after 6.5.
    for (works_after, is_stopped) in [(5_100, true), (6_400, true), (6_600, false)] {
        let app = App::new();
        let running = Group::of(IGNORES, &app.worktree());
        let mut group = made_up(&app, &running);
        let (start, time) = (Instant::now(), four_five_eight());
        let listed_at = Cell::new(start);
        let ask = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![there(&running, Proof::Proven)]);
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            listed_at.set(Instant::now());
            if start.elapsed() < Duration::from_millis(works_after) {
                return Err(failed());
            }
            Ok(vec![there(&running, Proof::Proven)])
        };

        stop_with(ask, list, no_others, vec![&mut group], true, time).await;

        if is_stopped {
            wait_until_ended(&running);
        } else {
            assert!(running.runs());
            assert!(listed_at.get() < start + Duration::from_millis(works_after));
        }
    }
}

/// What is proven waits for its SIGTERM meanwhile, but not for longer than half of the time.
#[tokio::test(start_paused = true)]
async fn what_nobody_could_say_is_asked_again_and_for_longer_if_nothing_is_proven() {
    let app = App::new();
    let [first, second] = [(); 2].map(|()| Group::in_dir(&app.worktree()));
    // What is known of the first one, when the second one is proven, and when the signals can begin.
    for (proof, proven_after, begins) in [
        (Proof::Proven, 1_500, Some(1_500..1_600)),
        (Proof::Proven, 3_500, Some(2_000..2_100)),
        (Proof::Unknown, 3_500, Some(3_500..3_600)),
        (Proof::Unknown, 4_500, None),
    ] {
        let mut groups = [&first, &second].map(|running| made_up(&app, running));
        let (start, time) = (Instant::now(), four_five_eight());
        let asked_at = Cell::new(start);
        let listed_at = Cell::new(None);
        let ask = async |_: &[Recorded<'_>], _: &Patience| {
            asked_at.set(Instant::now());
            let is_said = start.elapsed() >= Duration::from_millis(proven_after);
            let second = if is_said {
                there(&second, Proof::Proven)
            } else {
                unsaid(&second)
            };
            Ok(vec![there(&first, proof), second])
        };
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            listed_at.set(listed_at.get().or(Some(start.elapsed().as_millis())));
            Err(failed())
        };

        stop_with(ask, list, no_others, groups.each_mut().into(), true, time).await;

        if let Some(begins) = begins {
            assert!(begins.contains(&listed_at.get().unwrap()));
        } else {
            assert_eq!(listed_at.get(), None);
            assert!(asked_at.get() >= time.ask - Duration::from_millis(100));
        }
        assert!(groups[1].still_runs(app.id).is_some());
    }
}

/// What proved it was replaced, again and again. On macOS, no list knows the others of the step.
#[tokio::test(start_paused = true)]
async fn a_group_is_asked_for_again_each_time_that_a_list_has_lost_its_proof() {
    // Whether another group is proven all the time, which lists lose the proof, and how often it is asked
    // until the group is stopped, if it is.
    for (is_beside_another, loses, stopped_after) in [
        (false, vec![1, 2], Some(3)),
        (true, vec![1, 2], Some(3)),
        // The first of these comes 5 seconds after SIGTERM. The question after it makes the group certain,
        // so the next lists need no proof of their own.
        (false, vec![2, 3, 4], Some(2)),
        (false, (1..=10_000).collect(), None),
        (true, (1..=10_000).collect(), None),
    ] {
        let is_stopped = stopped_after.is_some();
        let app = App::new();
        let [running, another] = [(); 2].map(|()| Group::of(IGNORES, &app.worktree()));
        let mut groups = [&running, &another].map(|running| made_up(&app, running));
        let (start, time) = (Instant::now(), four_five_eight());
        let (asked, listed) = (Cell::new(0), Cell::new(0));
        let asked_at = Cell::new(Duration::ZERO);
        let found = |proof| {
            let mut found = vec![there(&running, proof)];
            if is_beside_another {
                found.push(there(&another, Proof::Proven));
            }
            Ok(found)
        };
        let ask = async |_: &[Recorded<'_>], _: &Patience| {
            asked.set(asked.get() + 1);
            asked_at.set(start.elapsed());
            found(Proof::Proven)
        };
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            listed.set(listed.get() + 1);
            // Each takes some time, so that they are not without number.
            tokio::time::sleep(Duration::from_millis(20)).await;
            found(if loses.contains(&listed.get()) {
                Proof::Unknown
            } else {
                Proof::Proven
            })
        };

        let known = if is_beside_another { 2 } else { 1 };
        let groups = groups.iter_mut().take(known).collect();
        stop_with(ask, list, no_others, groups, true, time).await;

        if let Some(stopped_after) = stopped_after {
            wait_until_ended(&running);
            assert_eq!(asked.get(), stopped_after);
        } else {
            assert!(running.runs());
        }
        if is_beside_another {
            wait_until_ended(&another);
            // It got its SIGTERM in time.
            assert!(start + asked_at.get() <= time.ask, "{asked_at:?}");
        } else if !is_stopped {
            // The time that SIGKILL needs is left, though nothing got SIGTERM.
            let waited = start.elapsed();
            assert!(waited >= Duration::from_millis(6_500), "{waited:?}");
            assert!(waited < Duration::from_secs(7), "{waited:?}");
        }
    }
}

/// Nothing else would stop it then.
#[tokio::test(start_paused = true)]
async fn a_group_that_got_sigterm_is_asked_for_until_somebody_can_say_what_it_is() {
    for fails in [|_: &Group| Err(failed()), |it: &Group| Ok(vec![unsaid(it)])] {
        let app = App::new();
        let running = Group::of(IGNORES, &app.worktree());
        let mut group = made_up(&app, &running);
        let (asked, listed) = (Cell::new(0), Cell::new(0));
        let ask = async |_: &[Recorded<'_>], _: &Patience| {
            asked.set(asked.get() + 1);
            if [2, 3].contains(&asked.get()) {
                return fails(&running);
            }
            Ok(vec![there(&running, Proof::Proven)])
        };
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            listed.set(listed.get() + 1);
            let is_proven = listed.get() == 1 || asked.get() >= 4;
            let proof = if is_proven {
                Proof::Proven
            } else {
                Proof::Unknown
            };
            Ok(vec![there(&running, proof)])
        };

        let time = four_five_eight();
        stop_with(ask, list, no_others, vec![&mut group], true, time).await;

        wait_until_ended(&running);
        assert_eq!(asked.get(), 4);
    }
}

/// What is written to the log can wait for a slow disk, and the group can become another one then.
#[tokio::test(start_paused = true)]
async fn sigkill_is_sent_before_the_log_says_so() {
    struct Log(u32, Arc<Mutex<Vec<bool>>>);
    impl std::io::Write for Log {
        fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
            if String::from_utf8_lossy(line).contains("SIGKILL") {
                let killed = || live_processes_in_group(self.0).is_empty();
                let until = std::time::Instant::now() + Duration::from_secs(10);
                while !killed() && std::time::Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                self.1.lock().unwrap().push(killed());
            }
            Ok(line.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let app = App::new();
    let running = Group::of(IGNORES, &app.worktree());
    let mut group = made_up(&app, &running);
    let was_killed = Arc::new(Mutex::new(Vec::new()));
    let (id, killed) = (running.ids[0], was_killed.clone());
    crate::logging::let_each_thread_log();
    let log = tracing_subscriber::fmt().with_writer(move || Log(id, killed.clone()));
    let _log = tracing::subscriber::set_default(log.finish());
    let time = four_five_eight();
    let answer = async |_: &[Recorded<'_>], _: &Patience| {
        // The only list after SIGTERM, so it is written once.
        if Instant::now() >= time.kill {
            tokio::time::sleep_until(time.end).await;
        }
        Ok(vec![there(&running, Proof::Proven)])
    };

    stop_with(answer, answer, no_others, vec![&mut group], true, time).await;

    assert_eq!(*was_killed.lock().unwrap(), [true]);
}

/// It would go on for good if one look that failed were taken for an answer.
#[tokio::test]
async fn a_proven_group_is_stopped_although_some_looks_fail() {
    let app = App::new();
    let (ends, ignores) = ("", "$SIG{TERM} = 'IGNORE';");
    // Of the looks from this one on, so many fail. The first two come before SIGTERM.
    for (first, from, failures) in [
        (ends, 1, 1),
        (ends, 2, 1),
        (ends, 1, 7),
        (ignores, 3, 1),
        (ignores, 3, 2),
        (ignores, 3, 7),
    ] {
        let running = Group::of(first, &app.worktree());
        let [mut group] = recorded(&app, [&running]).await;
        let looks = Cell::new(0);
        let fails = || {
            looks.set(looks.get() + 1);
            let fails = (from..from + failures).contains(&looks.get());
            if fails {
                assert!(running.runs(), "nothing is killed without a list");
            }
            fails
        };
        let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
            if fails() {
                return Err(failed());
            }
            ask(groups, patience).await
        };
        let list = async |groups: &[Recorded<'_>], patience: &Patience| {
            if fails() {
                return Err(failed());
            }
            list(groups, patience).await
        };
        let grace = if first == ends { LONG } else { Duration::ZERO };

        stop_with(ask, list, others, vec![&mut group], true, with_grace(grace)).await;

        assert!(!running.runs(), "{failures} from {from}");
        assert_eq!(group.still_runs(app.id), None);
    }
}

/// It gets no signal that nothing proves, and it is known as one of the task all the same. So it is
/// stopped before the worktree goes.
#[tokio::test]
async fn a_proven_group_that_cannot_be_looked_at_again_goes_on_and_is_known() {
    // Before SIGTERM, and after it, before SIGKILL.
    for lists in [0, 1] {
        let mut app = App::new();
        let says_so = "$SIG{TERM} = sub { open F, '>', 'told'; close F };";
        let running = Group::of(says_so, &app.worktree());
        let [mut group] = recorded(&app, [&running]).await;
        let (asked, listed) = (Cell::new(0), Cell::new(0));
        let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
            asked.set(asked.get() + 1);
            if asked.get() > 1 {
                return Err(failed());
            }
            ask(groups, patience).await
        };
        let list = async |groups: &[Recorded<'_>], patience: &Patience| {
            listed.set(listed.get() + 1);
            if listed.get() > lists {
                return Err(failed());
            }
            list(groups, patience).await
        };
        let now = Instant::now();
        let time = ToStop {
            ask: now,
            kill: now,
            // So that it is looked again after SIGTERM.
            end: now + Duration::from_millis(500),
        };

        stop_with(ask, list, others, vec![&mut group], true, time).await;

        assert!(running.runs());
        let told = app.worktree().join("told");
        if lists == 0 {
            assert!(!told.exists());
        } else {
            wait_until(LONG, || told.exists().then_some(()).ok_or("no SIGTERM yet"));
        }
        group.record(&mut app.store).unwrap();
        assert_eq!(app.left(), [("teardown".to_owned(), vec![running.stays])]);
        assert!(app.all_left()[0].processes[0].started.is_some());
    }
}

/// The one that a list misses was started after the list was made, by one that has ended since.
#[tokio::test]
async fn a_group_that_is_there_without_a_listed_process_is_looked_at_once_more() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let mut command = Command::new("true");
    let mut exited = crate::spawn::spawn_blocking(command.process_group(0)).unwrap();
    wait_until(LONG, || match live_processes_in_group(exited.id())[..] {
        [] => Ok(()),
        _ => Err("it still runs"),
    });
    let of = |pgid| {
        let (started, mark) = (None, None);
        let leader = Leader {
            pgid,
            started,
            mark,
        };
        let of = (app.id, Step::Teardown);
        super::Group::new(of, leader, Whose::Task(app.id), &app.worktree()).unwrap()
    };
    for (pgid, looks, may_run) in [
        (running.ids[0], 2, true),
        // Nobody has asked for its end.
        (exited.id(), 2, false),
        // No process has an ID as high as this.
        (i32::MAX.unsigned_abs(), 1, false),
    ] {
        let mut group = of(pgid);
        let asked = Cell::new(0);
        let misses = async |groups: &[Recorded<'_>], patience: &Patience| {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                return Ok(vec![Members::default()]);
            }
            list(groups, patience).await
        };

        assert!(
            look_until(
                Instant::now() + LONG,
                Instant::now(),
                misses,
                &mut [&mut group]
            )
            .await
        );

        assert_eq!(asked.get(), looks);
        assert_eq!(group.still_runs(app.id).is_some(), may_run);
        if may_run {
            // It was listed since, so this is the first list again that misses it. The other one was
            // never listed.
            for mut group in [group, of(pgid)] {
                assert!(!take(&mut [&mut group], Ok(vec![Members::default()])));
                assert!(group.still_runs(app.id).is_some());
            }
        }
    }
    exited.wait().unwrap();
}

/// To look again for the one that was missed must not cost the other one its proof, which a second
/// answer can lack.
#[tokio::test]
async fn a_group_stays_proven_if_another_one_has_to_be_looked_at_again() {
    let app = App::new();
    let [running, missed] = [(); 2].map(|()| Group::in_dir(&app.worktree()));
    let [mut first, mut second] = recorded(&app, [&running, &missed]).await;
    // Only the file of the step proves it, and only the first answer says who has that open.
    first.owner = Owner::new(Whose::Trial, &app.worktree(), &app.worktree(), Vec::new());
    let asked = Cell::new(0);
    let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
        asked.set(asked.get() + 1);
        let mut found = list(groups, patience).await?;
        if asked.get() == 1 {
            found[0].proof = Proof::Proven;
            found[1] = Members::default();
        }
        Ok(found)
    };

    let time = with_grace(LONG);
    stop_with(ask, list, others, vec![&mut first, &mut second], true, time).await;

    assert_eq!(asked.get(), 2);
    assert!(!running.runs());
    assert!(!missed.runs());
}

/// The login shell takes as long as it may, the first questions too, the group ignores SIGTERM, and
/// then the system says nothing anymore.
#[tokio::test(start_paused = true)]
async fn a_daemon_answers_before_the_client_gives_up_whatever_hangs() {
    let app = App::new();
    let running = Group::of("$SIG{TERM} = 'IGNORE';", &app.worktree());
    let pid = running.stays;
    let leader = Leader {
        pgid: pid,
        started: Some(long_ago()),
        mark: None,
    };
    let of = (app.id, Step::Teardown);
    let group = super::Group::new(of, leader, Whose::Task(app.id), &app.worktree());
    let mut group = group.unwrap();
    let start = Instant::now();

    let time = StartTime::begin();
    let killed = LOGIN_SHELL_TIMEOUT + time.left_after(LOGIN_SHELL_TIMEOUT);
    tokio::time::advance(LOGIN_SHELL_TIMEOUT).await;
    let time = time.to_stop();
    let looks = Cell::new(0);
    let slow = async |_: &[Recorded<'_>], patience: &Patience| {
        looks.set(looks.get() + 1);
        // The last moment for the first two, and never after that.
        let at = [time.ask, time.kill].get(looks.get() - 1).copied();
        let Some(at) = at else {
            return patience.wait(std::future::pending).await;
        };
        tokio::time::sleep_until(at - Duration::from_millis(5)).await;
        let process = LeftProcess {
            pid,
            command: "perl".to_owned(),
            started: Some(long_ago()),
        };
        Ok(vec![Members {
            processes: vec![process],
            proof: Proof::Proven,
            ..Members::default()
        }])
    };
    stop_with(&slow, &slow, &slow, vec![&mut group], true, time).await;

    assert!(looks.get() > 2, "SIGTERM was sent, and it was looked again");
    assert!(group.still_runs(app.id).is_some());
    // What is done besides needs some time too, and the client has begun to wait before.
    let room = Duration::from_secs(1);
    for took in [start.elapsed(), killed] {
        assert!(took + room < START_TIMEOUT, "{took:?}");
    }
}

/// To ask for the open files takes long, and the group ends meanwhile.
#[tokio::test]
async fn a_group_that_became_another_one_since_it_was_proven_gets_no_signal() {
    let ignores = "$SIG{TERM} = 'IGNORE';";
    // Before SIGTERM, and after it, before SIGKILL.
    for (first, changes_after) in [("", 1), (ignores, 2)] {
        let mut app = App::new();
        let dir = app.worktree();
        let running = Group::of(&hands_over(first), &dir);
        let [mut group] = recorded(&app, [&running]).await;
        let (asked, other) = (Cell::new(0), Cell::new(0));
        let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
            let found = members_of(groups, patience).await;
            asked.set(asked.get() + 1);
            let is_proven = found.as_ref().unwrap()[0].proof == Proof::Proven;
            assert_eq!(is_proven, asked.get() <= changes_after);
            if asked.get() == changes_after {
                other.set(hand_over(&running, &dir));
                // Without a signal, it is never certain, however soon the next list comes.
                if changes_after == 2 {
                    let_an_id_be_given_out_again().await;
                }
            }
            found
        };
        let list = unproven_after_sigterm(&list);

        let time = with_grace(Duration::ZERO);
        stop_with(ask, list, others, vec![&mut group], true, time).await;

        // Once more, because a list alone does not say that nothing proves it.
        assert_eq!(asked.get(), changes_after + 1);
        assert_eq!(live_processes_in_group(running.ids[0]), [other.get()]);
        // It is told, and no later daemon takes it for one of the task.
        group.record(&mut app.store).unwrap();
        assert_eq!(app.left(), [("teardown".to_owned(), vec![other.get()])]);
        assert_eq!(app.all_left()[0].processes[0].started, None);
    }
}

/// Nothing that was known of the group is left long after SIGTERM, but what it started since can be proven
/// by the file of the step.
#[tokio::test]
async fn what_a_group_started_while_it_was_stopped_is_killed_if_it_is_proven() {
    let app = App::new();
    let dir = app.worktree();
    let running = Group::of(&hands_over("$SIG{TERM} = 'IGNORE';"), &dir);
    let [mut group] = recorded(&app, [&running]).await;
    let asked = Cell::new(0);
    let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
        asked.set(asked.get() + 1);
        let mut found = members_of(groups, patience).await?;
        found[0].proof = Proof::Proven;
        Ok(found)
    };
    let listed = Cell::new(0);
    let list = async |groups: &[Recorded<'_>], patience: &Patience| {
        listed.set(listed.get() + 1);
        if listed.get() == 2 {
            hand_over(&running, &dir);
            let_an_id_be_given_out_again().await;
        }
        list(groups, patience).await
    };

    let time = with_grace(Duration::ZERO);
    stop_with(ask, list, others, vec![&mut group], true, time).await;

    assert_eq!(asked.get(), 2, "no list proves what took over");
    assert!(!running.runs());
    assert_eq!(group.still_runs(app.id), None);
}

/// What a step does that starts a process which ignores SIGTERM, once it is told to [start it](start_it).
/// macOS hides the environment of that one, so nothing but its group proves it.
fn starts_a_stubborn_one() -> String {
    let test = std::process::id();
    format!(
        "if (!fork) {{ \
         until (-e 'go') {{ select undef, undef, undef, 0.01; exit if !kill 0, {test} }} \
         if (!fork) {{ {IGNORES} open F, '>', 'new'; print F $$; close F; rename 'new', 'started' }} \
         sleep 1 while kill 0, {test}; exit }}"
    )
}

/// Lets the step that [`starts_a_stubborn_one`] in `dir` do so. Returns the ID of that one.
fn start_it(dir: &Path) -> u32 {
    std::fs::write(dir.join("go"), "").unwrap();
    let id = wait_until(LONG, || {
        let written = std::fs::read_to_string(dir.join("started"));
        written.map_err(|error| error.to_string())
    });
    id.parse().unwrap()
}

/// Who else is in the group is asked for with their starts, and what is known already is only there.
#[tokio::test]
async fn the_start_of_what_joined_a_group_after_it_was_proven_is_found() {
    let app = App::new();
    let dir = app.worktree();
    let running = Group::of(&starts_a_stubborn_one(), &dir);
    let [mut group] = recorded(&app, [&running]).await;
    let patience = Patience::until(Instant::now() + LONG);
    assert!(look(members_of, &mut [&mut group], &patience).await);
    let new = start_it(&dir);
    let found = Cell::new(Vec::new());
    let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
        let mut members = others_now(groups, patience).await?;
        found.set(std::mem::take(&mut members[0].processes));
        Ok(members)
    };

    look(ask, &mut [&mut group], &patience).await;

    let found = found.take();
    assert_eq!(found.len(), 3);
    for it in found {
        let expected = (it.pid == new).then(|| group::started_now(new).unwrap());
        assert_eq!(it.started, expected, "{}", it.pid);
    }
}

/// What the system says of the group that `leader` led, for a clock that does not run. The start of a process
/// is there if it is `looked_at`, which gets whether something of it was proven before.
fn found_in(
    group: &Recorded<'_>,
    leader: &LeftProcess,
    looked_at: impl Fn(bool) -> bool,
) -> Vec<Members> {
    let known = || group.proven.iter().chain([leader]);
    let there = live_processes_in_group(leader.pid).into_iter().map(|pid| {
        let is_looked_at = looked_at(known().any(|it| it.pid == pid));
        LeftProcess {
            pid,
            command: String::new(),
            started: is_looked_at.then(|| group::started_now(pid)).flatten(),
        }
    });
    let processes: Vec<_> = there.collect();
    let is_proven = { processes.iter() }.any(|it| known().any(|known| is_same(known, it)));
    vec![Members {
        processes,
        proof: if is_proven {
            Proof::Proven
        } else {
            Proof::Unknown
        },
        ..Members::default()
    }]
}

/// SIGTERM ends the leader and what it started, which were all that proved the group (#665).
#[tokio::test(start_paused = true)]
async fn what_ignores_sigterm_is_killed_although_all_that_proved_its_group_have_ended() {
    // Whether it starts before the list that SIGTERM follows, or right after it, and how much time there is
    // before SIGKILL. If that is long, only its start proves the group then, and it is said only once.
    for (is_listed, grace) in [
        (true, Duration::ZERO),
        (false, Duration::ZERO),
        (true, HOLDS * 2),
        (false, HOLDS * 2),
    ] {
        let app = App::new();
        let dir = app.worktree();
        let running = Group::of(&starts_a_stubborn_one(), &dir);
        let id = running.ids[0];
        let leader = LeftProcess {
            pid: id,
            command: String::new(),
            started: Some(group::started_now(id).unwrap()),
        };
        let recorded = running.started("now", leader.started.clone()).leader();
        let of = (app.id, Step::Teardown);
        let group = super::Group::new(of, recorded, Whose::Task(app.id), &dir);
        let mut group = group.unwrap();
        let stubborn = Cell::new(0);
        let until_it_is_alone = || {
            wait_until(LONG, || {
                let there = live_processes_in_group(id);
                (there == [stubborn.get()]).then_some(()).ok_or(there)
            });
        };
        let ask = async |groups: &[Recorded<'_>], _: &Patience| {
            let found = found_in(&groups[0], &leader, |_| true);
            if is_listed && stubborn.get() == 0 {
                stubborn.set(start_it(&dir));
            }
            Ok(found)
        };
        let listed = Cell::new(0);
        let list = async |groups: &[Recorded<'_>], _: &Patience| {
            listed.set(listed.get() + 1);
            if listed.get() == 2 {
                until_it_is_alone();
            }
            let found = found_in(&groups[0], &leader, |is_known| is_known);
            if stubborn.get() == 0 {
                stubborn.set(start_it(&dir));
            }
            Ok(found)
        };
        let looked = Cell::new(0);
        let others = async |groups: &[Recorded<'_>], _: &Patience| {
            looked.set(looked.get() + 1);
            // One that fails is tried again.
            if looked.get() != 2 {
                return Err(failed());
            }
            until_it_is_alone();
            Ok(found_in(&groups[0], &leader, |is_known| !is_known))
        };

        stop_with(ask, list, others, vec![&mut group], true, with_grace(grace)).await;

        let case = format!("{is_listed} {grace:?}");
        assert!(!running.runs(), "{case}");
        assert_eq!(group.still_runs(app.id), None, "{case}");
    }
}

/// The answer that a job of `running` is there, which `started` then, and nothing else.
pub(in crate::recovery) fn job(running: &Group, started: Option<&str>) -> Members {
    let mut found = there(running, Proof::Unknown);
    found.processes[0].started = started.map(str::to_owned);
    found
}

/// The group of `running` after SIGTERM. Another process than the one that stays proved it.
fn after_sigterm(app: &App, running: &Group) -> super::Group {
    let mut group = made_up(app, running);
    let mut found = job(running, None);
    found.proof = Proof::Proven;
    found.processes.push(LeftProcess {
        pid: running.stays + 1,
        command: "ended".to_owned(),
        started: Some(long_ago()),
    });
    assert!(take(&mut [&mut group], Ok(vec![found])));
    group.is_told = true;
    group.certain = Some(Instant::now());
    group
}

/// On a busy Mac, each list takes long, and SIGTERM has to wait for two of them. The signal ends all that
/// proved the group, but not a job that ignores it (#665).
#[tokio::test(start_paused = true)]
async fn what_ignores_sigterm_is_killed_however_late_that_came_and_however_slow_the_lists_are() {
    // Until when it is asked, when SIGKILL is due, and the end, in seconds. Then when the list comes that
    // SIGTERM follows, how long each answer takes after it, and when SIGKILL comes, in milliseconds.
    let (start_of_daemon, next_look) = ([4, 5, 8], [10, 15, 20]);
    for (times, told_at, takes, killed_at) in [
        (start_of_daemon, 400, 100, 5_100),
        (start_of_daemon, 2_400, 1_200, 6_200),
        (start_of_daemon, 4_900, 1_200, 6_200),
        (start_of_daemon, 6_200, 100, 6_300),
        (start_of_daemon, 6_200, 1_200, 7_400),
        (next_look, 400, 100, 15_100),
        (next_look, 4_400, 2_200, 17_200),
        (next_look, 17_000, 2_200, 19_200),
    ] {
        let app = App::new();
        let running = Group::of(IGNORES, &app.worktree());
        let mut group = made_up(&app, &running);
        let start = Instant::now();
        let [ask_until, kill, end] = times.map(|it| start + Duration::from_secs(it));
        let time = ToStop {
            ask: ask_until,
            kill,
            end,
        };
        let ask = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![leader_of(&running)]);
        let is_job_there = || async {
            tokio::time::sleep(Duration::from_millis(takes)).await;
            Ok(vec![job(&running, None)])
        };
        let listed = Cell::new(0);
        let listed_at = Cell::new(None);
        let list = async |_: &[Recorded<'_>], patience: &Patience| {
            listed.set(listed.get() + 1);
            match listed.get() {
                1 => {
                    tokio::time::sleep_until(start + Duration::from_millis(told_at)).await;
                    Ok(vec![leader_of(&running)])
                }
                2 => {
                    let found = patience.wait(is_job_there).await;
                    listed_at.set(Some(start.elapsed()));
                    found
                }
                _ => {
                    wait_until_ended(&running);
                    Ok(vec![Members::default()])
                }
            }
        };
        let others =
            async |_: &[Recorded<'_>], patience: &Patience| patience.wait(is_job_there).await;

        stop_with(ask, list, others, vec![&mut group], true, time).await;

        let case = format!("{told_at} {takes}");
        assert!(!running.runs(), "{case}");
        assert_eq!(group.still_runs(app.id), None, "{case}");
        let off = { listed_at.get().unwrap() }.abs_diff(Duration::from_millis(killed_at));
        assert!(off < Duration::from_millis(50), "{case} {listed_at:?}");
    }
}

/// SIGTERM came late, and nothing was said after it until the time was over. The same daemon looks again at
/// once, and what it finds is still certain (#665).
#[tokio::test(start_paused = true)]
async fn what_ignores_sigterm_is_killed_after_the_next_look_if_nobody_said_anything_in_time() {
    // The start that is said of the job then, how long after that the whole answer comes, such as for who has
    // a file open, and whether it was seen soon enough.
    let long = HOLDS * 2;
    for (started, seen_after, answered_after, is_killed) in [
        (
            Some("then"),
            Duration::from_millis(1_500),
            Duration::ZERO,
            true,
        ),
        (None, Duration::from_millis(1_500), Duration::ZERO, true),
        (Some("then"), Duration::from_millis(1_500), long, true),
        (Some("then"), Duration::from_secs(4), Duration::ZERO, false),
    ] {
        let app = App::new();
        let running = Group::of(IGNORES, &app.worktree());
        let mut group = made_up(&app, &running);
        let (start, time) = (Instant::now(), four_five_eight());
        let ask = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![leader_of(&running)]);
        let listed = Cell::new(0);
        let list = async |_: &[Recorded<'_>], patience: &Patience| {
            listed.set(listed.get() + 1);
            if listed.get() == 1 {
                tokio::time::sleep_until(start + Duration::from_millis(6_200)).await;
                return Ok(vec![leader_of(&running)]);
            }
            patience.wait(std::future::pending).await
        };
        stop_with(ask, list, no_others, vec![&mut group], true, time).await;
        assert!(running.runs());
        assert!(group.is_told && group.is_open());

        let ask = async |_: &[Recorded<'_>], _: &Patience| {
            tokio::time::sleep(seen_after).await;
            let found = Members {
                is_all_said: true,
                ..job(&running, started)
            };
            tokio::time::sleep(answered_after).await;
            Ok(vec![found])
        };
        let killed = Cell::new(false);
        let is_term_sent = Cell::new(false);
        let list = async |groups: &[Recorded<'_>], _: &Patience| {
            if killed.get() {
                wait_until_ended(&running);
                return Ok(vec![Members::default()]);
            }
            killed.set(is_term_sent.replace(true));
            let mut found = job(&running, started);
            let mut proven = groups[0].proven.iter();
            if proven.any(|it| is_same(it, &found.processes[0])) {
                found.proof = Proof::Proven;
            }
            Ok(vec![found])
        };
        let others = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![job(&running, None)]);
        let now = Instant::now();
        let [ask_until, kill, end] = [15, 16, 20].map(|it| now + Duration::from_secs(it));
        let time = ToStop {
            ask: ask_until,
            kill,
            end,
        };
        stop_with(ask, list, others, vec![&mut group], true, time).await;

        let case = format!("{started:?} {seen_after:?} {answered_after:?}");
        assert_eq!(running.runs(), !is_killed, "{case}");
        // What nobody can prove anymore is told, and nobody asks for it again.
        assert_eq!(group.may_run(), !is_killed, "{case}");
        assert!(!group.is_open(), "{case}");
    }
}

/// The answer that proves the group of `running` right before SIGTERM. Its leader ends with that.
pub(in crate::recovery) fn leader_of(running: &Group) -> Members {
    let mut found = there(running, Proof::Proven);
    found.processes[0].started = None;
    found.processes.push(LeftProcess {
        // No process has an ID as high as this.
        pid: i32::MAX.unsigned_abs(),
        command: "ended".to_owned(),
        started: Some(long_ago()),
    });
    found
}

/// Nobody can have got the ID of the group so soon after the signal, whatever that has ended. Later, the
/// same answer can be about the job of a person.
#[tokio::test(start_paused = true)]
async fn what_is_in_a_group_right_after_a_signal_proves_it_from_then_on() {
    use Proof::{Gone, Proven, Unknown};
    let mut app = App::new();
    let running = Group::in_dir(&app.worktree());
    let almost = HOLDS.saturating_sub(Duration::from_millis(1));
    let none = Duration::ZERO;
    // How long after the signal it is asked, how long it takes to see what is there, and then to answer, what
    // that proves, how often it is asked in two looks, what is known of the group then, and whether what is
    // there proves it.
    for (after, sees, answers, proof, asked, expected, is_learned) in [
        (none, none, none, Unknown, 2, Proven, true),
        (almost, none, none, Unknown, 2, Proven, true),
        // Nothing would follow from the answer.
        (HOLDS, none, none, Unknown, 0, Proven, false),
        (none, HOLDS, none, Unknown, 1, Unknown, false),
        // It counts when it was seen, and that is also how long it is certain from then on.
        (none, none, HOLDS, Unknown, 1, Proven, true),
        (none, almost, none, Unknown, 2, Proven, true),
        (none, none, none, Gone, 1, Gone, false),
    ] {
        let mut group = after_sigterm(&app, &running);
        let looks = Cell::new(0);
        let others = async |_: &[Recorded<'_>], _: &Patience| {
            looks.set(looks.get() + 1);
            tokio::time::sleep(sees).await;
            let found = job(&running, Some("then"));
            tokio::time::sleep(answers).await;
            Ok(vec![Members { proof, ..found }])
        };
        tokio::time::sleep(after).await;

        for _ in 0..2 {
            let end = Instant::now() + LONG;
            look_at_others(&others, &mut [&mut group], end).await;
        }

        let case = format!("{after:?} {sees:?} {answers:?} {proof:?}");
        assert_eq!(looks.get(), asked, "{case}");
        assert_eq!(group.proof, expected, "{case}");
        let learned = group.proven.iter().map(|it| it.pid);
        assert_eq!(learned.eq([running.stays]), is_learned, "{case}");
        if expected != Gone {
            // By its start, a later daemon takes it for the task.
            group.record(&mut app.store).unwrap();
            let recorded = app.all_left().pop().unwrap().processes.remove(0);
            assert_eq!(recorded.started.is_some(), is_learned, "{case}");
        }
    }
}

/// One that got no signal had no time to end, and to look at it would only take time.
#[tokio::test(start_paused = true)]
async fn nobody_looks_for_others_in_a_group_that_got_no_signal() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let mut group = made_up(&app, &running);
    take(&mut [&mut group], Ok(vec![there(&running, Proof::Proven)]));
    let others = async |_: &[Recorded<'_>], _: &Patience| -> std::io::Result<Vec<Members>> {
        panic!("it got no signal")
    };

    // It was the group of the step a moment ago, which does not count without a signal.
    group.certain = Some(Instant::now());
    look_at_others(others, &mut [&mut group], Instant::now() + LONG).await;

    assert_eq!(group.proof, Proof::Proven);
}

/// To know more of a process must not prove less than to know nothing of it, and it does not matter whether
/// anybody saw it before the signal.
#[tokio::test(start_paused = true)]
async fn whatever_is_in_a_group_soon_after_a_signal_proves_it_whether_its_start_is_known_or_not() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let almost = HOLDS.saturating_sub(Duration::from_millis(1));
    for (after, expected) in [
        (Duration::ZERO, Proof::Proven),
        (almost, Proof::Proven),
        (HOLDS, Proof::Unknown),
    ] {
        for started in [None, Some("then")] {
            for new in [0, 2] {
                let mut group = after_sigterm(&app, &running);
                let case = format!("{after:?} {started:?} {new}");
                tokio::time::sleep(after).await;
                let mut found = job(&running, started);
                found.processes[0].pid += new;

                take(&mut [&mut group], Ok(vec![found]));

                assert_eq!(group.now, expected, "{case}");
                let is_kept = expected == Proof::Proven && started.is_some();
                assert_eq!(!group.proven.is_empty(), is_kept, "{case}");
            }
        }
    }
}

/// If nothing was seen in the group right after the list, nobody knows whether the ID was given out again
/// before the looks were over.
#[tokio::test(start_paused = true)]
async fn what_got_into_a_group_after_the_list_does_not_prove_it_and_changes_nothing() {
    let app = App::new();
    let running = Group::in_dir(&app.worktree());
    let mut group = after_sigterm(&app, &running);
    for (proof, seen_at, expected) in [
        (Proof::Unknown, None, Proof::Unknown),
        // Its start is enough by itself, and the signal still counts for the next answer.
        (Proof::Proven, None, Proof::Proven),
        (Proof::Unknown, Some(Instant::now()), Proof::Proven),
    ] {
        let found = Members {
            seen_at,
            proof,
            ..job(&running, None)
        };

        take(&mut [&mut group], Ok(vec![found]));

        assert_eq!(group.now, expected, "{proof:?} {seen_at:?}");
    }
}

/// It takes all of the time that it has to end, which is longer than an answer holds. So Nook looks at it
/// again and again meanwhile, but not without a pause.
#[tokio::test(start_paused = true)]
async fn a_group_of_which_nobody_can_say_anything_after_sigterm_is_killed_when_its_time_is_over() {
    let app = App::new();
    let running = Group::of(IGNORES, &app.worktree());
    let mut group = made_up(&app, &running);
    let start = Instant::now();
    let [ask_until, kill, end] = [10, 15, 20].map(|it| start + Duration::from_secs(it));
    let time = ToStop {
        ask: ask_until,
        kill,
        end,
    };
    let ask = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![there(&running, Proof::Proven)]);
    let listed_at = Cell::new(None);
    let listed = Cell::new(0);
    let list = async |_: &[Recorded<'_>], _: &Patience| {
        listed.set(listed.get() + 1);
        match listed.get() {
            1 => return Ok(vec![there(&running, Proof::Proven)]),
            2 => listed_at.set(Some(Instant::now())),
            _ => wait_until_ended(&running),
        }
        Ok(vec![if running.runs() {
            job(&running, None)
        } else {
            Members::default()
        }])
    };
    let looked = Cell::new(0);
    let others = async |_: &[Recorded<'_>], _: &Patience| {
        looked.set(looked.get() + 1);
        Ok(vec![job(&running, None)])
    };

    stop_with(ask, list, others, vec![&mut group], true, time).await;

    assert!(!running.runs());
    let killed_at = listed_at.get().unwrap();
    let moment = Duration::from_millis(100);
    assert!((kill..kill + moment).contains(&killed_at), "{killed_at:?}");
    assert!((15..40).contains(&looked.get()), "{}", looked.get());
}

/// To look at the others takes time, which no group may lose before its SIGTERM, nor one that has ended.
#[tokio::test(start_paused = true)]
async fn all_groups_get_sigterm_before_anybody_looks_at_the_others_and_nobody_waits_for_what_ended()
{
    let app = App::new();
    let running = [(); 2].map(|()| Group::in_dir(&app.worktree()));
    let mut groups = running.each_ref().map(|running| made_up(&app, running));
    let found = || {
        let found = running.iter().map(|running| {
            if running.runs() {
                there(running, Proof::Proven)
            } else {
                Members::default()
            }
        });
        Ok(found.collect())
    };
    let answer = async |_: &[Recorded<'_>], _: &Patience| found();
    let others = async |groups: &[Recorded<'_>], _: &Patience| {
        assert_eq!(groups.len(), 2);
        for it in groups {
            wait_until(LONG, || {
                it.group.is_gone().then_some(()).ok_or("it is there")
            });
        }
        found()
    };
    let (start, time) = (Instant::now(), four_five_eight());

    stop_with(answer, answer, others, groups.each_mut().into(), true, time).await;

    assert!(
        groups
            .iter()
            .all(|group| group.still_runs(app.id).is_none())
    );
    let took = start.elapsed();
    assert!(took < Duration::from_secs(1), "{took:?}");
}

/// The question who else is there hangs. SIGKILL comes when it is due, or at once if SIGTERM came late.
#[tokio::test(start_paused = true)]
async fn sigkill_does_not_wait_until_somebody_says_what_else_is_there() {
    // When SIGTERM can be sent, how often somebody says it before, and when SIGKILL can be sent.
    for (works_after, says, killed_after) in [(0, 0, 5_000), (3_900, 1, 5_000), (6_400, 0, 6_400)] {
        let app = App::new();
        let running = Group::of(IGNORES, &app.worktree());
        let mut group = made_up(&app, &running);
        let (start, time) = (Instant::now(), four_five_eight());
        let ask = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![there(&running, Proof::Proven)]);
        let (looked, listed) = (Cell::new(0), Cell::new(0));
        let listed_at = Cell::new(None);
        let list = async |_: &[Recorded<'_>], _: &Patience| {
            if start.elapsed() < Duration::from_millis(works_after) {
                return Err(failed());
            }
            // SIGTERM follows the first one, and SIGKILL the second one.
            listed.set(listed.get() + 1);
            if listed.get() == 2 {
                listed_at.set(Some(start.elapsed()));
            }
            Ok(vec![there(&running, Proof::Proven)])
        };
        let others = async |_: &[Recorded<'_>], patience: &Patience| {
            looked.set(looked.get() + 1);
            if looked.get() <= says {
                return Ok(vec![there(&running, Proof::Proven)]);
            }
            patience
                .wait(std::future::pending::<std::io::Result<_>>)
                .await
        };

        stop_with(ask, list, others, vec![&mut group], true, time).await;

        wait_until_ended(&running);
        let off = { listed_at.get().unwrap() }.abs_diff(Duration::from_millis(killed_after));
        assert!(off < Duration::from_millis(100), "{listed_at:?}");
    }
}

/// On macOS, SIGKILL can miss a process that is being forked, and has ended what started it.
#[tokio::test(start_paused = true)]
async fn what_sigkill_has_missed_gets_the_next_one() {
    let app = App::new();
    let running = Group::of(IGNORES, &app.worktree());
    let mut group = made_up(&app, &running);
    // No process has this ID, so its SIGKILL reaches nobody.
    let parent = || {
        let mut found = there(&running, Proof::Proven);
        found.processes[0].pid = i32::MAX.unsigned_abs();
        found
    };
    let ask = async |_: &[Recorded<'_>], _: &Patience| Ok(vec![parent()]);
    let listed = Cell::new(0);
    // The looks before SIGKILL take long, and so does the next list. The time counts from the signal on.
    let list = async |_: &[Recorded<'_>], _: &Patience| {
        listed.set(listed.get() + 1);
        Ok(vec![match listed.get() {
            1 => parent(),
            2 => {
                let found = parent();
                tokio::time::sleep(HOLDS * 3 / 4).await;
                found
            }
            3 => {
                tokio::time::sleep(HOLDS / 2).await;
                job(&running, None)
            }
            _ => {
                wait_until_ended(&running);
                Members::default()
            }
        }])
    };

    // The first SIGKILL comes so late that SIGTERM says nothing anymore.
    let time = with_grace(HOLDS * 2);
    stop_with(ask, list, no_others, vec![&mut group], true, time).await;

    assert!(!running.runs());
    assert_eq!(group.still_runs(app.id), None);
}

/// A list can miss the start of what proves the second group. The next one has it, and there is time for
/// that, so the signals wait for it.
#[tokio::test(start_paused = true)]
async fn a_group_that_only_the_next_list_proves_gets_its_signal_too() {
    let app = App::new();
    let [first, second] = [(); 2].map(|()| Group::in_dir(&app.worktree()));
    let mut groups = [&first, &second].map(|running| made_up(&app, running));
    let found = |second_is_said: bool| {
        let one = |running: &Group, is_said: bool| match (running.runs(), is_said) {
            (false, _) => Members::default(),
            (true, true) => there(running, Proof::Proven),
            (true, false) => job(running, None),
        };
        Ok(vec![one(&first, true), one(&second, second_is_said)])
    };
    let ask = async |_: &[Recorded<'_>], _: &Patience| found(true);
    let listed = Cell::new(0);
    let list = async |_: &[Recorded<'_>], _: &Patience| {
        listed.set(listed.get() + 1);
        if listed.get() > 2 {
            wait_until_ended(&first);
        }
        found(listed.get() > 1)
    };
    let time = four_five_eight();

    stop_with(ask, list, no_others, groups.each_mut().into(), true, time).await;

    wait_until_ended(&second);
}

/// It had no time to end by itself.
#[tokio::test]
async fn a_group_that_got_no_sigterm_is_not_killed_with_another_one() {
    let app = App::new();
    let ignores = "$SIG{TERM} = 'IGNORE';";
    let [stubborn, late] = [(); 2].map(|()| Group::of(ignores, &app.worktree()));
    let [mut first, mut second] = recorded(&app, [&stubborn, &late]).await;
    // Nothing proves it at first.
    second.owner = Owner::new(Whose::Trial, &app.worktree(), &app.worktree(), Vec::new());
    let asked = Cell::new(0);
    let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
        asked.set(asked.get() + 1);
        let mut found = members_of(groups, patience).await?;
        if asked.get() > 1 {
            found[1].proof = Proof::Proven;
        }
        Ok(found)
    };
    let list = unproven_after_sigterm(&list);

    let time = with_grace(Duration::ZERO);
    stop_with(ask, list, others, vec![&mut first, &mut second], true, time).await;

    assert!(asked.get() > 1);
    assert!(!stubborn.runs());
    assert!(late.runs());
}

#[tokio::test]
async fn a_group_can_end_by_itself_before_it_is_killed_and_nothing_is_asked_then() {
    let app = App::new();
    let says_so = "$SIG{TERM} = sub { open F, '>', 'ended'; close F; exit };";
    let running = Group::of(says_so, &app.worktree());
    let [mut group] = recorded(&app, [&running]).await;
    let asked = Cell::new(0);
    let ask = async |groups: &[Recorded<'_>], patience: &Patience| {
        asked.set(asked.get() + 1);
        members_of(groups, patience).await
    };

    stop_with(ask, list, others, vec![&mut group], true, with_grace(LONG)).await;

    assert!(!running.runs());
    assert!(app.worktree().join("ended").exists());
    assert_eq!(asked.get(), 1);
    assert_eq!(group.still_runs(app.id), None);
}

/// The leader has ended when somebody looks what is left after the group was to be stopped.
#[tokio::test]
async fn a_group_that_was_proven_stays_so_when_its_leader_has_ended() {
    let mut app = App::new();
    let test = std::process::id();
    let rest = format!("if (!fork) {{ sleep 1 while kill 0, {test}; exit }}");
    let running = Group::of(&rest, &app.worktree());
    let leader = running.recorded("now").await.leader();
    let of = (app.id, Step::Teardown);
    let mut group = super::Group::new(of, leader, Whose::Task(app.id), &app.worktree()).unwrap();
    let patience = Patience::until(Instant::now() + LONG);
    look(members_of, &mut [&mut group], &patience).await;
    assert_eq!(group.left.as_ref().unwrap().len(), 2);

    let id = rustix::process::Pid::from_raw(running.stays.cast_signed()).unwrap();
    rustix::process::kill_process(id, rustix::process::Signal::KILL).unwrap();
    while group.left.as_ref().unwrap().len() == 2 {
        look(members_now, &mut [&mut group], &patience).await;
    }
    group.record(&mut app.store).unwrap();

    let left = app.all_left();
    let [process] = &left[0].processes[..] else {
        panic!("{left:?}");
    };
    assert_ne!(process.pid, running.stays);
    assert!(process.started.is_some(), "it is known as one of the task");
}

/// It is proven all the same, so it is stopped before the worktree goes.
#[tokio::test]
async fn a_step_goes_on_and_is_told_if_the_boot_is_not_known() {
    let mut app = App::new();
    let group = Group::in_dir(&app.worktree());
    let recorded = group.recorded(&boot_id().unwrap()).await;
    let started = recorded.leader_started.clone();

    app.recover(recorded, None).await;

    assert!(group.runs());
    let left = app.all_left();
    let [
        LeftProcess {
            pid, started: at, ..
        },
    ] = &left[0].processes[..]
    else {
        panic!("{left:?}");
    };
    assert_eq!((*pid, at), (group.stays, &started));
    assert_eq!(app.stop_left().await, NeededBy::Nothing);
    assert!(!group.runs());
}

#[tokio::test]
async fn a_group_of_another_boot_or_of_a_closed_task_is_left_alone() {
    for (boot, is_closed) in [("before", false), ("now", true)] {
        let mut app = App::new();
        let group = Group::in_dir(&app.worktree());
        let started = group.recorded(boot).await;
        app.store.record_process_group(app.id, started).unwrap();
        if is_closed {
            app.goes(Errored, Cleaned);
        }

        recover_in(&app.nook, Some("now")).await.unwrap();

        assert!(group.runs(), "{boot}");
        assert_eq!(app.left(), [], "{boot}");
    }
}

#[tokio::test]
async fn nothing_is_told_of_a_step_that_has_ended() {
    let mut app = App::new();
    // No process has an ID as high as this.
    let leader = Leader {
        pgid: i32::MAX.unsigned_abs(),
        started: Some(long_ago()),
        mark: None,
    };
    let gone = ProcessGroupStarted::new(leader, "now".to_owned(), None);

    app.recover(gone, Some("now")).await;

    assert_eq!(app.left(), []);
}

/// One of the two groups of a task that is not proven does not keep the other one going.
#[tokio::test]
async fn only_the_proven_one_of_two_groups_is_stopped_and_only_the_other_one_is_told() {
    for is_agent_proven in [true, false] {
        let mut app = App::preparing();
        app.goes(Preparing, Running);
        let [agent, gate] = [(); 2].map(|()| Group::in_dir(&app.worktree()));
        let leader = async |group: &Group, is_proven: bool| {
            if is_proven {
                group.recorded("now").await.leader()
            } else {
                group.started("now", None).leader()
            }
        };
        let beside = leader(&agent, is_agent_proven).await;
        let leader = leader(&gate, !is_agent_proven).await;
        let started = ProcessGroupStarted::new(leader, "now".to_owned(), Some(beside));

        app.recover(started, Some("now")).await;

        assert_eq!(agent.runs(), !is_agent_proven);
        assert_eq!(gate.runs(), is_agent_proven);
        let goes_on = if is_agent_proven { &gate } else { &agent };
        assert_eq!(app.left(), [("agent".to_owned(), vec![goes_on.stays])]);
        let reason = app.store.task(app.id).unwrap().reason;
        assert_eq!(app.state(), Errored, "{reason}");
    }
}

#[tokio::test]
async fn what_may_still_run_is_told_of_the_step_that_the_task_was_at() {
    let first = [Preparing, Running, Verifying];
    let second = [Failed, Queued, Preparing, Running, Verifying];
    for (states, ended, step) in [
        (first[..1].to_vec(), 0, "setup"),
        (first[..2].to_vec(), 0, "agent"),
        (first.to_vec(), 0, "check-1"),
        (first.to_vec(), 1, "check-2"),
        // Those of an earlier run do not count.
        ([&first[..], &second].concat(), 1, "check-2"),
    ] {
        let mut app = App::preparing();
        for change in states.windows(2) {
            app.goes(change[0], change[1]);
            if change[1] == Verifying {
                for _ in 0..ended {
                    app.store.record_check(app.id, sample_result()).unwrap();
                }
            }
        }
        let group = Group::in_dir(&app.worktree());

        app.recover(group.started("now", None), Some("now")).await;

        assert_eq!(app.left(), [(step.to_owned(), vec![group.stays])]);
    }
}

/// The step after the setup, or the setup of a task that is retried after a teardown, has not recorded
/// its group yet. The step before it has ended, and the ID of its group can be that of another one.
#[tokio::test]
async fn the_group_of_a_step_that_has_ended_is_not_that_of_the_next_one() {
    for (mut app, goes) in [
        (App::preparing(), &[Preparing, Running][..]),
        (App::new(), &[Errored, Queued, Preparing]),
    ] {
        let group = Group::in_dir(&app.worktree());
        let started = group.started("now", None);
        app.store.record_process_group(app.id, started).unwrap();
        for change in goes.windows(2) {
            app.goes(change[0], change[1]);
        }

        recover_in(&app.nook, Some("now")).await.unwrap();

        assert_eq!(app.left(), [], "{goes:?}");
        assert!(group.runs());
    }
}

/// The daemon was killed after it had recorded what goes on, and before the task ended.
#[tokio::test]
async fn a_daemon_that_was_killed_while_it_started_lets_the_next_one_do_all_of_it() {
    let mut app = App::preparing();
    app.goes(Preparing, Running);
    let group = Group::in_dir(&app.worktree());
    let started = group.recorded("now").await;
    app.store.record_process_group(app.id, started).unwrap();
    let left = ProcessesLeft {
        step: "agent".to_owned(),
        processes: Vec::new(),
    };
    app.store.record_processes_left(app.id, left).unwrap();

    recover_in(&app.nook, Some("now")).await.unwrap();

    assert!(!group.runs());
    assert_eq!(app.state(), Errored);
}

/// The records of a trial go, but what still needs its files is kept.
#[tokio::test]
async fn a_group_of_a_trial_is_stopped_if_it_is_proven_and_else_its_files_stay() {
    let boot = boot_id().unwrap();
    for is_proven in [true, false] {
        let app = App::new();
        let project = "app".parse().unwrap();
        let trial = app.nook.trial(&project);
        let worktree = app.home.path().join("trial");
        std::fs::create_dir(&worktree).unwrap();
        task_dir::create(&app.nook, &project, Whose::Trial).unwrap();
        let mut store = EventStore::create(&trial, &project).unwrap();
        let mut created = created("HEAD");
        created.worktree.clone_from(&worktree);
        let of_trial = store.create_task(|_| created).unwrap();
        // The processes of a trial have no number of a task.
        let number = if is_proven { "0" } else { "1" };
        let variables = [
            ("NOOK_TASK_ID", number),
            ("NOOK_WORKTREE", worktree.to_str().unwrap()),
        ];
        let group = Group::with_environment("", &worktree, &variables);
        let started = group.started(&boot, None);
        store.record_process_group(of_trial.id, started).unwrap();
        drop(store);

        recover_in(&app.nook, Some(&boot)).await.unwrap();

        assert_eq!(group.runs(), !is_proven);
        assert!(!trial.root().exists());
        assert_eq!(app.nook.trial_left(&project).exists(), !is_proven);
    }
}

#[tokio::test]
async fn a_task_that_passed_has_a_teardown_too() {
    let mut app = App::preparing();
    for (from, to) in [
        (Preparing, Running),
        (Running, Verifying),
        (Verifying, Passed),
    ] {
        app.goes(from, to);
    }
    let group = Group::in_dir(&app.worktree());

    app.recover(group.recorded("now").await, Some("now")).await;

    assert!(!group.runs());
    assert_eq!(app.state(), Passed);
}
