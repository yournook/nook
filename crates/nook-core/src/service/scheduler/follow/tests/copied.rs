//! What many tests begin with. Nook does it once for a test binary, and each test gets a copy of
//! the files, as if its own daemon had done it just now and was then started again. So nothing of it
//! is in the memory of that daemon. The tests that [`one_daemon`] names are about that memory, and
//! must not begin with a copy.

use std::panic::resume_unwind;

use nook_protocol::event::Event;
use nook_test_support::Original;
use tokio::runtime::Builder;

use super::*;
use crate::records::store::fixture::{EARLIER_BOOT, assert_closed, move_events};

impl Fixture {
    /// A copy of the fixture that `begin` makes. `begins` names it, with everything that
    /// it depends on.
    pub(super) async fn copied(
        begins: &[&str],
        begin: impl AsyncFnOnce() -> Self + Send + 'static,
    ) -> Self {
        let mut begins: Vec<String> = begins.iter().map(|&part| part.to_owned()).collect();
        // The events have the hash of the environment.
        begins.push(std::env::var("PATH").unwrap());
        let copied = spawn_blocking(move || {
            let begins: Vec<&str> = begins.iter().map(String::as_str).collect();
            let (home, original) = TempHome::copy_of(&begins, || files_of(begin));
            let fixture = Self::in_home(home);
            fixture.move_events(&original);
            fixture
        });
        let copied = copied.await;
        copied.unwrap_or_else(|error| resume_unwind(error.into_panic()))
    }

    /// Task 1, which passed.
    pub(super) async fn with_first() -> Self {
        Self::with_passed(&[(&[], "echo mine > code")]).await
    }

    /// Tasks 1 and 2, which passed and need nothing of each other.
    pub(super) async fn with_two() -> Self {
        Self::with_passed(&[(&[], "echo mine > code"), (&[], "echo two > two")]).await
    }

    /// Tasks 1 and 2, which passed. The second one has the changes of the first one.
    pub(super) async fn with_one_on_another() -> Self {
        Self::with_passed(&[(&[], "echo mine > code"), (&[1], "echo more > added")]).await
    }

    /// Tasks that passed one after the other: those that each one needs, and what its agent ran.
    async fn with_passed(tasks: &'static [(&'static [u64], &'static str)]) -> Self {
        let begin = async move || {
            let fixture = Self::new();
            for &(after, script) in tasks {
                fixture.pass_after(after, script).await;
            }
            fixture
        };
        Self::copied(&["with_passed", &format!("{tasks:?}")], begin).await
    }

    /// Lets the events be about this home, and as old as they were when the original was filled.
    fn move_events(&self, original: &Original) {
        let home = self.home.path();
        let [was, is] = [&*original.path, home].map(|home| environment(home).hash().to_string());
        move_events(&self.database(), original, home, &[(&was, &is)]);
    }
}

/// The home of the fixture that `begin` makes, once nothing uses it anymore.
fn files_of(begin: impl AsyncFnOnce() -> Fixture) -> TempHome {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let fixture = runtime.block_on(async {
        let fixture = begin().await;
        for task in fixture.store().tasks().unwrap() {
            let over = move |this: &Scheduler| this.wait_until_over(&project(), task.id);
            fixture.scheduler.blocking(over).await.unwrap();
        }
        fixture
    });
    // The copies would have a commit that names a home that is gone.
    let commits = fixture
        .repo
        .git(&["log", "--all", "-m", "-p", "--format=%B"]);
    let path = fixture.home.path().to_str().unwrap();
    assert!(
        !commits.contains(path),
        "a commit names the home: {commits}"
    );

    let Fixture {
        home, scheduler, ..
    } = fixture;
    drop(scheduler);
    // Waits for what still runs on a thread.
    drop(runtime);
    assert_closed(&NookDir::new(home.nook_dir()).database(&project()));
    home
}

/// The mode and the name of everything in the home, except for the objects of Git, whose names
/// have the time of the commits in them, and the files that an open database has.
fn files(fixture: &Fixture) -> Vec<String> {
    let home = fixture.home.path();
    let mut files = Vec::new();
    let mut dirs = vec![home.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            let name = path.strip_prefix(home).unwrap().display().to_string();
            if name.contains("nook.db-") {
                continue;
            }
            files.push(format!("{:o} {name}", metadata.permissions().mode()));
            if metadata.is_dir() && !name.ends_with("objects") {
                dirs.push(path);
            }
        }
    }
    files.sort();
    files
}

#[tokio::test]
async fn a_copy_is_as_if_nook_had_done_it_in_this_home() {
    let script = "echo mine > code";
    let made = Fixture::new();
    let task = made.run(script).await;
    made.push(task.id).await;
    made.until_over(1).await;

    // At least the second one is a copy of what another test may have begun.
    for _ in 0..2 {
        let copy = Fixture::with_pull_request(script).await;

        assert_eq!(files(&copy), files(&made));
        let kinds = |fixture: &Fixture| -> Vec<_> {
            let events = fixture.store().events(id(1)).unwrap().into_iter();
            let event = events.map(|event| serde_json::to_value(&event.event).unwrap());
            event.map(|event| event["kind"].clone()).collect()
        };
        assert_eq!(kinds(&copy), kinds(&made));
        let task = copy.task();
        assert!(task.worktree.starts_with(copy.home.path()));
        // Nothing is a change, also for a command that does not refresh the index.
        for dir in [copy.repo.path(), &task.worktree] {
            assert_eq!(nook_test_support::git(dir, &["diff-files"]), "");
        }
        for repository in [copy.repo.path(), &copy.github.repository()] {
            nook_test_support::git(repository, &["fsck", "--strict"]);
        }
        let events = copy.store().events(id(1)).unwrap();
        let check = events.iter().find_map(|event| match &event.event {
            Event::CheckResult(result) => Some(result.env_hash.clone()),
            _ => None,
        });
        let own = environment(copy.home.path()).hash().to_string();
        assert_eq!(check, Some(own), "a check here would have the same");
    }
}

#[tokio::test]
async fn the_events_of_a_copy_are_as_old_as_when_the_original_was_filled() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let times = || -> Vec<_> {
        let events = fixture.store().events(id(1)).unwrap().into_iter();
        events.map(|event| event.recorded_at).collect()
    };
    let before = times();
    let day = Duration::from_hours(24);

    fixture.move_events(&Original {
        path: fixture.home.path().to_owned(),
        age: day,
    });

    let expected: Vec<_> = before.into_iter().map(|time| time + day).collect();
    assert_eq!(times(), expected);
}

/// Another program can have the ID of such a group by now, and Nook would wait for that.
#[tokio::test]
async fn nook_does_not_look_for_the_processes_of_the_original_in_a_copy() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;

    let events = fixture.store().events(id(1)).unwrap().into_iter();
    let boots: Vec<_> = events
        .filter_map(|event| match event.event {
            Event::ProcessGroupStarted(group) => Some(group.boot_id),
            _ => None,
        })
        .collect();

    assert_ne!(boots, Vec::<String>::new());
    assert!(boots.iter().all(|boot| boot == EARLIER_BOOT), "{boots:?}");
}

/// What one test does is in no other copy.
#[tokio::test]
async fn a_change_of_one_copy_is_in_no_other() {
    let script = "echo mine > code";
    let first = Fixture::with_pull_request(script).await;
    let commit = first.task().commit;
    first.change_the_first("echo ours > code").await;
    first.push(id(1)).await;
    assert_ne!(first.github.branch("nook/1"), commit);

    let second = Fixture::with_pull_request(script).await;

    assert_eq!(second.task().commit, commit);
    assert_eq!(second.github.branch("nook/1"), commit);
    let code = fs::read_to_string(second.task().worktree.join("code")).unwrap();
    assert_eq!(code, "mine\n");
}
