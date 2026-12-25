//! What the tests of the scheduler with one project share.

use std::sync::Arc;

use nook_test_support::{TempHome, TestRepo};

use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::scheduler::{NewTask, Scheduler, Work};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::TaskId;

/// A `nook.toml` whose agent and gate do nothing and succeed.
pub(super) const DO_NOTHING: &str = "[[agent]]\nname = \"fake\"\ncommand = \"true\"\n\
                                     args = [\"{prompt}\"]\n\
                                     [[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// The project `app` and a scheduler that runs its tasks.
pub(super) struct App {
    pub(super) scheduler: Scheduler,
    pub(super) project: ProjectName,
    pub(super) nook: NookDir,
    pub(super) repo: TestRepo,
    // The last one, because it removes the files of all others.
    pub(super) home: TempHome,
}

impl App {
    pub(super) fn new(nook_toml: &str) -> Self {
        Self::in_home(TempHome::new(), nook_toml)
    }

    /// Like [`new`](Self::new), in a `home` that already has what `nook_toml` names.
    pub(super) fn in_home(home: TempHome, nook_toml: &str) -> Self {
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(nook_toml);
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let nook = NookDir::new(home.nook_dir());
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        Self {
            scheduler: Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment),
            project: "app".parse().unwrap(),
            nook,
            repo,
            home,
        }
    }

    pub(super) fn open_store(&self) -> EventStore {
        EventStore::open(&self.nook, &self.project).unwrap()
    }

    /// A task for the agent, which nobody has asked for yet.
    pub(super) fn new_task(&self) -> NewTask {
        NewTask::new(self.project.clone(), Work::Prompt("a prompt".to_owned()))
    }

    /// Asks for a task, which starts if a slot is free.
    pub(super) async fn request(&self) -> TaskId {
        self.scheduler.request(self.new_task()).await.unwrap().id
    }
}
