//! The daemon is killed at each step of a merge, and another one goes on. The `gh` that it runs
//! kills it, so each step is the same one each time. Each test counts the merges that GitHub got.

use std::os::unix::process::ExitStatusExt as _;
use std::process::Command;

use nook_test_support::end_with_the_parent;

use super::merge_by_itself::{is_failed, is_started};
use super::*;
use crate::system::spawn;

const HOME_VAR: &str = "NOOK_TEST_KILLED_WHILE_MERGING";

/// How many merges GitHub got when the daemon is killed there.
const STEPS: [(&str, usize); 6] = [
    // About all pull requests.
    ("question-1", 0),
    // About the one that is merged next.
    ("question-2", 0),
    ("methods", 0),
    // What Nook is about to ask is recorded.
    ("before-merge", 0),
    ("after-merge", 1),
    // The answer was there. Nook asks what became of it.
    ("question-3", 1),
];

/// The daemon side of the tests. It is ignored because only they start it.
#[test]
#[ignore = "runs only as the daemon that is killed"]
fn rounds_until_killed() {
    let Some(home) = std::env::var_os(HOME_VAR) else {
        return;
    };
    end_with_the_parent();
    let home = PathBuf::from(home);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let nook = NookDir::new(home.join(".nook"));
        let scheduler = Scheduler::new(nook, Arc::new(Supervisor::new()), environment(&home));
        let mut memory = Memory::default();
        loop {
            let scheduler = scheduler.clone();
            let round = spawn_blocking(move || {
                scheduler.ask_about_project(&project(), &mut memory);
                memory
            });
            memory = round.await.unwrap();
        }
    });
}

impl Fixture {
    /// Returns what the next daemon finds.
    async fn killed_at(self, step: &str) -> Self {
        self.github.kill_at(step);
        let (module, name) = (module_path!(), "rounds_until_killed");
        let module = module.split_once("::").expect("it has the crate").1;
        let mut daemon = Command::new(std::env::current_exe().unwrap());
        daemon
            .args(["--exact", "--ignored", &format!("{module}::{name}")])
            .env(HOME_VAR, self.home.path());
        let ended = spawn_blocking(move || spawn::output(&mut daemon).unwrap());
        let ended = ended.await.unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(ended.status.signal(), Some(9), "{step}: {said}");
        let Self { home, .. } = self;
        Self::in_home(home)
    }
}

#[tokio::test]
async fn a_daemon_killed_at_any_step_leaves_exactly_one_merge_to_github() {
    for (step, merged) in STEPS {
        let mut fixture = Fixture::about_to_merge().await.killed_at(step).await;
        assert_eq!(fixture.github.merges().len(), merged, "{step}");
        assert!(!fixture.task().state.is_closed(), "{step}");

        fixture.round().await;
        fixture.assert_merged_once(step);
        fixture.round().await;
        assert_eq!(fixture.github.merge_tries(), 1, "{step}");
        assert_eq!(fixture.count(is_started), 1, "{step}");
        assert_eq!(fixture.count(is_failed), 0, "{step}");
    }
}

#[tokio::test]
async fn a_daemon_killed_at_any_step_puts_it_into_the_merge_queue_once() {
    for (step, queued) in STEPS {
        let fixture = Fixture::about_to_merge().await;
        fixture.github.have_merge_queue();
        let mut fixture = fixture.killed_at(step).await;
        assert_eq!(fixture.github.queuings().len(), queued, "{step}");

        fixture.round().await;
        fixture.round().await;
        assert_eq!(fixture.github.queuings().len(), 1, "{step}");
        assert_eq!(fixture.readiness(), "▸ in the merge queue", "{step}");
        assert_eq!(fixture.count(is_started), 1, "{step}");

        fixture.github.merge_queued(1);
        fixture.round().await;
        let task = fixture.task();
        assert_eq!(task.state, TaskState::Merged, "{step}");
        assert!(task.was_merged_by_nook(), "{step}");
        assert_eq!(fixture.github.queuings().len(), 1, "{step}");
    }
}

/// The next daemon never saw it in the queue.
#[tokio::test]
async fn what_a_person_takes_out_while_no_daemon_runs_stays_out_of_the_queue() {
    for step in ["after-merge", "question-3"] {
        let fixture = Fixture::about_to_merge().await;
        fixture.github.have_merge_queue();
        let mut fixture = fixture.killed_at(step).await;
        fixture.github.take_out(1, "manual");
        fixture.round().await;
        fixture.round().await;
        assert_eq!(fixture.github.queuings().len(), 1, "{step}");
        assert!(!fixture.task().state.is_closed(), "{step}");
    }
}

/// A person holds it back, or the files turn it off, while no daemon runs. What GitHub did before
/// stays done.
#[tokio::test]
async fn what_changes_while_no_daemon_runs_counts_for_the_next_one() {
    for (step, merged) in STEPS {
        let mut fixture = Fixture::about_to_merge().await.killed_at(step).await;
        fs::write(fixture.home.nook_dir().join("nook.toml"), "").unwrap();
        fixture.round().await;
        fixture.round().await;
        assert_eq!(fixture.github.merges().len(), merged, "{step}");
        let is_closed = fixture.task().state.is_closed();
        assert_eq!(is_closed, merged == 1, "{step}");
    }
}
