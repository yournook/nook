use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::time::Duration;

use nook_test_support::{
    TempHome, TestRepo, kill_process_group, live_processes_in_group, wait_until,
};
use tokio::task::spawn_blocking;

use super::{Members, Proof, look, take};
use crate::check::event::samples::sample_result;
use crate::event::{Event, LeftProcess, ProcessGroupStarted, ProcessesLeft};
use crate::left::remove::{NeededBy, stop_left};
use crate::left::{Trace, group};
use crate::paths::NookDir;
use crate::recovery::event::Leader;
use crate::recovery::{boot_id, recover_in};
use crate::store::EventStore;
use crate::store::fixture::{change, created};
use crate::task::TaskState::{
    Cleaned, Error as Errored, Failed, Passed, Preparing, Queued, Running, Verifying,
};
use crate::task::{TaskId, TaskState};
use crate::task_dir::{self, Whose};
use crate::task_log::Step;

/// A process that leads its own group, and ends with the test.
struct Group {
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
    fn in_dir(dir: &Path) -> Self {
        Self::of("", dir)
    }

    /// The group whose leader does what `first` says. Whoever comes through that stays.
    fn of(first: &str, dir: &Path) -> Self {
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
        let (mut leader, pipe) = crate::spawn::spawn_leader(command, its).unwrap();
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

    fn runs(&self) -> bool {
        { self.ids.iter() }.any(|id| !live_processes_in_group(*id).is_empty())
    }

    /// What is recorded of a step that is this group.
    async fn recorded(&self, boot: &str) -> ProcessGroupStarted {
        let leader_started = group::started(self.ids[0]).await;
        assert!(leader_started.is_some());
        self.started(boot, leader_started)
    }

    /// The same if its leader had `started` at another time than it did.
    fn started(&self, boot: &str, started: Option<String>) -> ProcessGroupStarted {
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
struct App {
    home: TempHome,
    nook: NookDir,
    store: EventStore,
    id: TaskId,
}

impl App {
    /// Its task is over.
    fn new() -> Self {
        let mut app = Self::preparing();
        app.goes(Preparing, Errored);
        app
    }

    fn preparing() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let repo = TestRepo::init(home.path().join("repo"));
        home.register_project("app", repo.path());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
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

    fn state(&self) -> TaskState {
        self.store.task(self.id).unwrap().state
    }

    fn worktree(&self) -> PathBuf {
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

    fn goes(&mut self, from: TaskState, to: TaskState) {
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
    fn left(&self) -> Vec<(String, Vec<u32>)> {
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
    let found = |proof| {
        let processes = Vec::new();
        Ok(vec![Members { processes, proof }])
    };
    // It can have been proven before, and its ID was given out again while it was stopped.
    for before in [Proof::Unknown, Proof::Proven] {
        let of = (app.id, Step::Teardown);
        let whose = Whose::Task(app.id);
        let group = super::Group::new(of, leader.clone(), whose, &app.worktree());
        let mut group = group.unwrap();
        take(&mut [&mut group], found(before));
        assert!(group.still_runs(app.id).is_some());

        let failed = Err(std::io::Error::other("too many open files"));
        for found in [found(Proof::Gone), found(Proof::Proven), failed] {
            take(&mut [&mut group], found);
            assert_eq!(group.still_runs(app.id), None, "{before:?}");
            assert_eq!(group.proof, Proof::Gone);
        }
    }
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

    let failed = std::io::Error::other("too many open files");
    take(&mut [&mut group, &mut gone], Err(failed));

    let says = format!("its process group {} may still run", running.stays);
    assert_eq!(group.still_runs(app.id), Some(says));
    let other = TaskId::new(app.id.get() + 1).unwrap();
    assert_eq!(group.still_runs(other), None);
    assert_eq!(gone.still_runs(app.id), None);
    for group in [group, gone] {
        assert_eq!(group.proof, Proof::Unknown);
        group.record(&mut app.store);
    }
    assert_eq!(app.left(), [("teardown".to_owned(), vec![])]);
    assert_eq!(app.stop_left().await, NeededBy::Unknown);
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
    look(&mut [&mut group]).await;
    assert_eq!(group.left.as_ref().unwrap().len(), 2);

    let id = rustix::process::Pid::from_raw(running.stays.cast_signed()).unwrap();
    rustix::process::kill_process(id, rustix::process::Signal::KILL).unwrap();
    while group.left.as_ref().unwrap().len() == 2 {
        look(&mut [&mut group]).await;
    }
    group.record(&mut app.store);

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
        let mut store = EventStore::open(&trial, &project).unwrap();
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
