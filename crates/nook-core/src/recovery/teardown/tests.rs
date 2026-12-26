use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use nook_test_support::{TempHome, TestRepo, kill_process_group, live_processes_in_group};

use super::{has_leader, last_group};
use crate::event::{Event, LeftProcess, ProcessGroupStarted, ProcessesLeft};
use crate::left::group;
use crate::paths::NookDir;
use crate::recovery::recover_in;
use crate::store::EventStore;
use crate::store::fixture::{change, created};
use crate::task::TaskState::{Cleaned, Error as Errored, Passed, Preparing, Queued};
use crate::task::{TaskId, TaskState};

/// A process that leads its own group, and ends with the test.
struct Group(u32);

impl Drop for Group {
    fn drop(&mut self) {
        kill_process_group(self.0);
    }
}

impl Group {
    /// Returns once the process works in `dir`.
    fn in_dir(dir: &Path) -> Self {
        Self::of("", dir).0
    }

    /// The group whose leader does what `first` says and then stays, with the ID of the process that
    /// stays.
    fn of(first: &str, dir: &Path) -> (Self, u32) {
        let test = std::process::id();
        let script = format!("{first} syswrite STDOUT, qq($$\\n); sleep 1 while kill 0, {test}");
        let mut command = std::process::Command::new("perl");
        command.args(["-e", &script]).current_dir(dir);
        command.process_group(0);
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
        let group = Self(child.id());
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut stays = String::new();
        output.read_line(&mut stays).unwrap();
        let stays = stays.trim().parse().unwrap();
        if stays == group.0 {
            // As `init` does for a process whose daemon is gone.
            std::thread::spawn(move || child.wait());
        } else {
            child.wait().unwrap();
        }
        (group, stays)
    }

    fn runs(&self) -> bool {
        !live_processes_in_group(self.0).is_empty()
    }

    /// What is recorded of a teardown that is this group.
    async fn recorded(&self, boot: &str) -> ProcessGroupStarted {
        let leader_started = group::started(self.0).await;
        assert!(leader_started.is_some());
        started(self.0, boot, leader_started)
    }
}

fn started(pgid: u32, boot: &str, leader_started: Option<String>) -> ProcessGroupStarted {
    ProcessGroupStarted {
        pgid,
        boot_id: boot.to_owned(),
        beside: None,
        leader_started,
    }
}

/// The registered project `app` with a task that is over and has a worktree.
struct App {
    home: TempHome,
    nook: NookDir,
    store: EventStore,
    id: TaskId,
}

impl App {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let repo = TestRepo::init(home.path().join("repo"));
        home.register_project("app", repo.path());
        let mut store = EventStore::open(&nook, &"app".parse().unwrap()).unwrap();
        let mut created = created("nook/1");
        created.worktree = home.path().join("worktree");
        std::fs::create_dir(&created.worktree).unwrap();
        let id = store.create_task(|_| created).unwrap().id;
        let mut app = Self {
            home,
            nook,
            store,
            id,
        };
        app.goes(Preparing, Errored);
        app
    }

    fn worktree(&self) -> PathBuf {
        self.home.path().join("worktree")
    }

    fn goes(&mut self, from: TaskState, to: TaskState) {
        let change = change(from, to, "test");
        self.store.change_state(self.id, change).unwrap();
    }

    /// Records that `started` runs the teardown, and starts a daemon in `boot`.
    async fn recover(&mut self, started: ProcessGroupStarted, boot: Option<&str>) {
        self.store.record_process_group(self.id, started).unwrap();
        recover_in(&self.nook, boot).await.unwrap();
    }

    /// The steps that have left something according to the records, with the IDs.
    fn left(&self) -> Vec<(String, Vec<u32>)> {
        let events = self.store.events(self.id).unwrap().into_iter();
        let left = events.filter_map(|recorded| match recorded.event {
            Event::ProcessesLeft(left) => Some(left),
            _ => None,
        });
        let ids = |left: &ProcessesLeft| left.processes.iter().map(|it| it.pid).collect();
        left.map(|left| (left.step.clone(), ids(&left))).collect()
    }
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
    assert_eq!(app.store.task(app.id).unwrap().state, Errored);
}

/// Such as the shell of a person that got the ID of the group after the teardown had ended.
#[tokio::test]
async fn a_group_that_is_not_proven_to_be_the_teardown_goes_on_and_is_told_once() {
    let other_start = Some("Fri Dec 5 09:01:02 1997".to_owned());
    for leader_started in [other_start, None] {
        let mut app = App::new();
        let group = Group::in_dir(&app.worktree());

        let recorded = started(group.0, "now", leader_started);
        app.recover(recorded, Some("now")).await;

        let told = [("teardown".to_owned(), vec![group.0])];
        assert!(group.runs());
        assert_eq!(app.left(), told);
        recover_in(&app.nook, Some("now")).await.unwrap();
        assert!(group.runs());
        assert_eq!(app.left(), told);
    }
}

/// Nothing tells whose the rest of the group is.
#[tokio::test]
async fn a_group_whose_leader_has_ended_goes_on_and_is_told() {
    let mut app = App::new();
    let (group, stays) = Group::of("exit if fork;", &app.worktree());
    assert_ne!(stays, group.0);

    // Another process of the group can have started at the same time as the leader.
    let recorded = started(group.0, "now", group::started(stays).await);
    app.recover(recorded, Some("now")).await;

    assert!(group.runs());
    assert_eq!(app.left(), [("teardown".to_owned(), vec![stays])]);
}

#[tokio::test]
async fn a_teardown_goes_on_and_is_told_if_the_boot_is_not_known() {
    let mut app = App::new();
    let group = Group::in_dir(&app.worktree());

    app.recover(group.recorded("now").await, None).await;

    assert!(group.runs());
    assert_eq!(app.left(), [("teardown".to_owned(), vec![group.0])]);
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
async fn nothing_is_told_of_a_teardown_that_has_ended() {
    let mut app = App::new();
    // No process has an ID as high as this.
    let gone = started(i32::MAX.unsigned_abs(), "now", Some("then".to_owned()));

    app.recover(gone, Some("now")).await;

    assert_eq!(app.left(), []);
}

#[test]
fn only_the_process_with_the_same_id_and_the_same_start_is_the_leader() {
    let is_led = |pid, started_at: Option<&str>, recorded: Option<&str>| {
        let process = LeftProcess {
            pid,
            command: "sh".to_owned(),
            started: started_at.map(str::to_owned),
        };
        has_leader(&[process], &started(7, "now", recorded.map(str::to_owned)))
    };
    assert!(is_led(7, Some("then"), Some("then")));
    assert!(!is_led(8, Some("then"), Some("then")));
    assert!(!is_led(7, Some("later"), Some("then")));
    assert!(!is_led(7, None, Some("then")));
    assert!(!is_led(7, Some("then"), None));
    // That nobody knows it of either proves nothing.
    assert!(!is_led(7, None, None));
}

#[test]
fn the_last_group_is_that_of_a_teardown_only_if_no_run_ended_after_it() {
    let group = |pgid| Event::ProcessGroupStarted(started(pgid, "now", None));
    let goes = |from, to| Event::StateChanged(change(from, to, "test"));
    let ends = || goes(Preparing, Errored);
    let left = || {
        Event::ProcessesLeft(ProcessesLeft {
            step: "teardown".to_owned(),
            processes: Vec::new(),
        })
    };
    for (events, expected) in [
        (vec![], None),
        (vec![group(7), ends()], None),
        (vec![group(7), ends(), group(8)], Some(8)),
        (vec![ends(), group(8), group(9)], Some(9)),
        // The state of a task that is over can change while its teardown runs.
        (vec![ends(), group(8), goes(Errored, Passed)], Some(8)),
        (vec![ends(), group(8), goes(Errored, Queued)], Some(8)),
        // What it left was told.
        (vec![ends(), group(8), left()], None),
        (vec![left(), group(8)], Some(8)),
    ] {
        let shown = format!("{events:?}");
        let last = last_group(events.into_iter());
        assert_eq!(last.map(|group| group.pgid), expected, "{shown}");
    }
}
