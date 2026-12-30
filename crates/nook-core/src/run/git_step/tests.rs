use std::future::{pending, ready};
use std::os::unix::process::CommandExt as _;
use std::process::Child;

use nook_protocol::event::Event;
use nook_test_support::{TempHome, TestRepo, is_live_process, run_until_stopped};
use tokio::time::{Instant, sleep, timeout};

use super::*;
use crate::records::store::fixture::{Fixture, created};
use crate::system::error::describe;

/// Longer than any test takes.
const LIMIT: Duration = Duration::from_mins(5);

/// A task for which Nook works with Git.
struct Working {
    fixture: Fixture,
    home: TempHome,
    repo: TestRepo,
    id: TaskId,
    supervisor: Supervisor,
}

impl Working {
    fn new() -> Self {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let repo = TestRepo::init(home.path().join("repo"));
        std::fs::create_dir(home.path().join("printed")).unwrap();
        let id = fixture
            .open()
            .create_task(|_| created("nook/1"))
            .unwrap()
            .id;
        Self {
            fixture,
            home,
            repo,
            id,
            supervisor: Supervisor::new(),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        over: impl Future<Output = ()>,
        work: impl FnOnce() -> Result<T, Error> + Send + 'static,
    ) -> Worked<T> {
        let (step, printed) = ((self.id, "merge"), self.home.path().join("printed"));
        let mut store = self.fixture.open();
        let worked = run(
            &self.supervisor,
            &mut store,
            step,
            LIMIT,
            over,
            printed,
            work,
        );
        worked.await.unwrap()
    }

    /// Runs `script` as a command of git.
    fn git(&self, script: &str) -> impl FnOnce() -> Result<(), Error> + Send + use<> {
        let mut git =
            crate::repository::git::git(self.repo.path(), ["-c", &format!("alias.do=!{script}")]);
        git = git.args(["do"]);
        move || git.run()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    async fn wait_for(&self, name: &str) {
        while !self.file(name).exists() {
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Whether the process runs whose ID is in the file `name`.
    fn runs(&self, name: &str) -> bool {
        let pid = std::fs::read_to_string(self.file(name)).unwrap();
        is_live_process(pid.trim().parse().unwrap())
    }

    /// The last process group that is recorded.
    fn group(&self) -> u32 {
        let events = self.fixture.open().events(self.id).unwrap();
        let mut groups = events.into_iter().rev().filter_map(|it| match it.event {
            Event::ProcessGroupStarted(group) => Some(group.pgid),
            _ => None,
        });
        groups.next().unwrap()
    }
}

/// Ends it also if the test panics.
struct Leader(Child);

impl Drop for Leader {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Leader {
    fn has_ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }

    /// Whether it has become the program that only stays.
    fn stays(&self) -> bool {
        let mut ps = std::process::Command::new("ps");
        ps.args(["-o", "args=", "-p", &self.0.id().to_string()]);
        let shown = spawn::output(&mut ps).unwrap().stdout;
        let shown = String::from_utf8(shown).unwrap();
        LEADER.contains(&format!("exec {};", shown.trim()))
    }
}

/// Git can go on without the daemon, and only the leader proves to the next one that the group is
/// that of git.
#[tokio::test]
async fn the_leader_ends_with_the_work_and_stays_if_the_daemon_is_gone() {
    for is_done in [true, false] {
        let (read, mut open) = spawn::pipe().unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", LEADER]);
        command.stdin(Stdio::null()).stdout(read);
        let mut leader = Leader(spawn::spawn_blocking(&mut command).unwrap());

        if is_done {
            open.write_all(b"\n").unwrap();
        }
        drop(open);

        let settled = async {
            while !leader.has_ended() && !leader.stays() {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_mins(1), settled).await.unwrap();
        assert_eq!(leader.has_ended(), is_done);
        if !is_done {
            // The next daemon does not have to kill it.
            let id = rustix::process::Pid::from_child(&leader.0);
            rustix::process::kill_process(id, rustix::process::Signal::TERM).unwrap();
            let ended = async {
                while !leader.has_ended() {
                    sleep(Duration::from_millis(10)).await;
                }
            };
            timeout(Duration::from_mins(1), ended).await.unwrap();
        }
    }
}

#[tokio::test]
async fn work_with_git_that_is_over_before_it_starts_is_not_done() {
    let working = Working::new();
    let begins = working.file("begins");
    let work = move || std::fs::write(begins, "").map_err(|error| Error::failed("x", error));

    let Worked::Done(Err(error)) = working.run(ready(()), work).await else {
        panic!("it should have failed");
    };

    assert_eq!(error.to_string(), "git was stopped before it started");
    assert!(!working.file("begins").exists());
}

/// The leader of the group outlives the signal, so a git that joined it afterwards would run until
/// the group is killed, or until it has done all of its work.
#[tokio::test]
async fn no_git_starts_once_the_work_is_over() {
    for is_shutdown in [false, true] {
        let working = Working::new();
        let runs = run_until_stopped();
        let [first, second] = ["first", "second"].map(|name| {
            working.git(&format!(
                "touch '{}'; exec {runs}",
                working.file(name).display()
            ))
        });
        let (over, is_over) = oneshot::channel::<()>();
        let is_over = async { is_over.await.expect("it is told") };
        let worked = working.run(is_over, move || {
            // Only the signal ends the first one, so the second one comes after that.
            first().unwrap_err();
            second()
        });
        let end = async {
            working.wait_for("first").await;
            if is_shutdown {
                working.supervisor.shutdown().await.unwrap();
            }
            let _ = over.send(());
        };

        let (worked, ()) = tokio::join!(worked, end);

        let Worked::Done(Err(error)) = worked else {
            panic!("it should have failed");
        };
        let why = "the step that it belongs to is over";
        assert!(describe(&error).contains(why), "{error}");
        assert!(!working.file("second").exists(), "{is_shutdown}");
    }
}

/// Such as a filter of git that starts a helper.
#[tokio::test]
async fn what_git_leaves_does_not_hold_up_the_task_for_as_long_as_a_stop() {
    let working = Working::new();
    let runs = run_until_stopped();
    let helper = working.file("helper");
    let leaves = format!(
        "sh -c 'exec {runs}' > /dev/null 2>&1 & echo $! > '{}'",
        helper.display()
    );
    let begin = Instant::now();

    let worked = working.run(pending(), working.git(&leaves)).await;

    assert!(matches!(worked, Worked::Done(Ok(()))));
    // To stop it takes no time, and a stop would be waited for 35 s.
    assert!(begin.elapsed() < Duration::from_secs(15));
    assert!(!working.runs("helper"));
}

/// The shutdown stops the filter some seconds after git. If the daemon is killed in between, the
/// next one has to find it.
#[tokio::test]
async fn a_filter_that_ignores_the_end_of_the_daemon_is_waited_for() {
    let working = Working::new();
    let (new, hangs) = (working.file("new"), working.file("hangs"));
    let (new, hangs) = (new.display(), hangs.display());
    let stubborn = format!(
        "trap '' TERM; echo $$ > '{new}'; mv '{new}' '{hangs}'; exec {}",
        run_until_stopped()
    );
    let stop = async {
        working.wait_for("hangs").await;
        assert!(working.runs("hangs"));
        working.supervisor.shutdown().await.unwrap();
    };

    let (worked, ()) = tokio::join!(working.run(pending(), working.git(&stubborn)), stop);

    assert!(matches!(worked, Worked::Done(Err(_))));
    assert!(!working.runs("hangs"));
}

#[tokio::test]
async fn git_that_cannot_be_stopped_is_given_up() {
    let working = Working::new();
    let marker = working.file("works");
    let hangs = format!("touch '{}'; exec {}", marker.display(), run_until_stopped());
    let stay = async {
        working.wait_for("works").await;
        let mut command = std::process::Command::new("true");
        command.process_group(working.group().cast_signed());
        // Nobody waits for it, so it never leaves the group.
        let stays = spawn::spawn_blocking(&mut command).unwrap();
        // Neither has anybody to wait for the time that a group gets to end.
        tokio::time::pause();
        tokio::time::advance(LIMIT).await;
        stays
    };

    let (worked, mut stays) = tokio::join!(working.run(pending(), working.git(&hangs)), stay);

    tokio::time::resume();
    stays.wait().unwrap();
    assert!(matches!(worked, Worked::GoesOn(_)));
}
