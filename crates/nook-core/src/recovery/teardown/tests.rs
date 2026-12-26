use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Stdio;

use nook_test_support::{TempHome, TestRepo, kill_process_group, live_processes_in_group};

use super::last_group;
use crate::event::{Event, ProcessGroupStarted, ProcessesLeft};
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
        let test = std::process::id();
        let script = format!("syswrite STDOUT, qq(\\n); sleep 1 while kill 0, {test}");
        let mut command = std::process::Command::new("perl");
        command.args(["-e", &script]).current_dir(dir);
        command.process_group(0);
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
        let group = Self(child.id());
        let mut output = BufReader::new(child.stdout.take().unwrap());
        output.read_line(&mut String::new()).unwrap();
        // As `init` does for a process whose daemon is gone.
        std::thread::spawn(move || child.wait());
        group
    }

    fn runs(&self) -> bool {
        !live_processes_in_group(self.0).is_empty()
    }

    fn started(&self, boot: &str) -> ProcessGroupStarted {
        ProcessGroupStarted {
            pgid: self.0,
            boot_id: boot.to_owned(),
            beside: None,
        }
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
async fn a_teardown_that_works_for_its_task_is_stopped() {
    let mut app = App::new();
    let temporary = app.nook.task_tmp(&"app".parse().unwrap(), app.id);
    std::fs::create_dir_all(&temporary).unwrap();
    for dir in [app.home.path().join("worktree"), temporary] {
        let group = Group::in_dir(&dir);

        app.recover(group.started("now"), Some("now")).await;

        assert!(!group.runs(), "{}", dir.display());
        assert_eq!(app.left(), []);
    }
    assert_eq!(app.store.task(app.id).unwrap().state, Errored);
}

/// It can be the teardown or another process that got the ID.
#[tokio::test]
async fn a_group_that_works_elsewhere_goes_on_and_is_told_once() {
    let mut app = App::new();
    let group = Group::in_dir(app.home.path());

    app.recover(group.started("now"), Some("now")).await;

    let told = [("teardown".to_owned(), vec![group.0])];
    assert!(group.runs());
    assert_eq!(app.left(), told);
    recover_in(&app.nook, Some("now")).await.unwrap();
    assert!(group.runs());
    assert_eq!(app.left(), told);
}

#[tokio::test]
async fn a_teardown_goes_on_and_is_told_if_the_boot_is_not_known() {
    let mut app = App::new();
    let group = Group::in_dir(&app.home.path().join("worktree"));

    app.recover(group.started("now"), None).await;

    assert!(group.runs());
    assert_eq!(app.left(), [("teardown".to_owned(), vec![group.0])]);
}

#[tokio::test]
async fn a_group_of_another_boot_or_of_a_closed_task_is_left_alone() {
    for (boot, is_closed) in [("before", false), ("now", true)] {
        let mut app = App::new();
        // As a person's shell can.
        let group = Group::in_dir(&app.home.path().join("worktree"));
        let started = group.started(boot);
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
    let gone = ProcessGroupStarted {
        // No process has an ID as high as this.
        pgid: i32::MAX.unsigned_abs(),
        boot_id: "now".to_owned(),
        beside: None,
    };

    app.recover(gone, Some("now")).await;

    assert_eq!(app.left(), []);
}

#[test]
fn the_last_group_is_that_of_a_teardown_only_if_no_run_ended_after_it() {
    let group = |pgid| {
        Event::ProcessGroupStarted(ProcessGroupStarted {
            pgid,
            boot_id: "now".to_owned(),
            beside: None,
        })
    };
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
