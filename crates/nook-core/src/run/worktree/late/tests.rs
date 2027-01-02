use std::fs;
use std::path::PathBuf;

use nook_test_support::{TempHome, TestRepo};
use tokio::task::spawn_blocking;

use super::*;
use crate::records::store::fixture::created;
use crate::repository::project::ProjectName;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    store: EventStore,
    task: Task,
    git: Arc<TaskGit>,
    ignored: Arc<Ignored>,
    nook: NookDir,
    project: ProjectName,
    supervisor: Supervisor,
}

impl Fixture {
    /// As right before the worktree of the task goes.
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user().write("code", "x\n");
        repo.commit("initial commit");
        let worktree = home.path().join("worktree");
        let add = ["worktree", "add", "-q", "-b", "nook/1"];
        repo.git(&[&add[..], &[worktree.to_str().unwrap()]].concat());
        let nook = NookDir::new(home.nook_dir());
        let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let git = TaskGit::open(&worktree, home.path().join("index")).unwrap();
        Self {
            task: Task { worktree, ..task },
            home,
            repo,
            store,
            git: Arc::new(git),
            ignored: Arc::default(),
            nook,
            project: "app".parse().unwrap(),
            supervisor: Supervisor::new(),
        }
    }

    /// Must be called where it may block, as [`keep`].
    fn keep(&mut self, earlier: Option<&ChangesKept>) -> Result<Option<ChangesKept>, Error> {
        let id = self.task.id;
        let history = Arc::new(self.store.history(id).unwrap());
        let before = Before {
            history: &history,
            ignored: &self.ignored,
        };
        let keeper = Keeper {
            nook: &self.nook,
            project: &self.project,
            id,
            runs: 1,
            supervisor: &self.supervisor,
        };
        keep(&mut self.store, id, &self.git, before, keeper, earlier)
    }

    /// Must be called where it may block, as [`remove`].
    fn remove(&mut self, earlier: Option<&ChangesKept>) -> Result<Option<ChangesKept>, Error> {
        let history = Arc::new(self.store.history(self.task.id).unwrap());
        let before = Before {
            history: &history,
            ignored: &self.ignored,
        };
        let keeper = Keeper {
            nook: &self.nook,
            project: &self.project,
            id: self.task.id,
            runs: 1,
            supervisor: &self.supervisor,
        };
        let (repo, task) = (self.repo.path(), &self.task);
        let removed = remove(
            &mut self.store,
            repo,
            task,
            &self.git,
            before,
            keeper,
            earlier,
        )?;
        assert_eq!(removed.0, None);
        Ok(removed.1)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.task.worktree.join(name)
    }
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[tokio::test]
async fn what_changes_right_before_the_worktree_goes_is_kept_too() {
    let remove = || {
        let mut fixture = Fixture::new();
        fs::write(fixture.file("code"), "mine\n").unwrap();

        let kept = fixture.remove(None).unwrap().unwrap();

        assert!(!fixture.task.worktree.exists());
        let code = format!("{}:code", kept.reference);
        assert_eq!(fixture.repo.git(&["show", &code]), "mine");

        for (meanwhile, expected) in [("mine", None), ("more", Some("more"))] {
            let mut fixture = Fixture::new();
            fs::write(fixture.file("new"), "mine").unwrap();
            let first = fixture.keep(None).unwrap();
            fs::write(fixture.file("new"), meanwhile).unwrap();

            let last = fixture.remove(first.as_ref()).unwrap();

            let new = last.map(|kept| {
                let new = format!("{}:new", kept.reference);
                fixture.repo.git(&["show", &new])
            });
            assert_eq!(new.as_deref(), expected);
            assert!(!fixture.task.worktree.exists());
        }
    };
    spawn_blocking(remove).await.unwrap();
}

#[tokio::test]
async fn a_worktree_stays_where_it_is_if_its_last_change_cannot_be_kept() {
    let remove = || {
        let mut fixture = Fixture::new();
        let own = TestRepo::init(fixture.file("own"));
        own.write("file", "x");
        own.commit("work");

        let error = fixture.remove(None).unwrap_err().to_string();

        assert!(error.contains("own is a git repository"), "{error}");
        assert!(fixture.file("own/file").exists());
        let listed = fixture.repo.git(&["worktree", "list"]);
        assert_eq!(listed.lines().count(), 2, "{listed}");
        // Moving it away would have made the directory of the task.
        let temporary = fixture.nook.task_tmp(&fixture.project, fixture.task.id);
        assert!(!temporary.exists());

        let mut fixture = Fixture::new();
        fixture.git.read("HEAD").unwrap();
        fs::write(fixture.file("new"), "x").unwrap();
        fixture.git.git(["add", "new"]).run().unwrap();
        fixture.git.publish_index().unwrap();
        fs::remove_file(fixture.file("new")).unwrap();
        let error = fixture.remove(None).unwrap_err().to_string();
        let says = format!("the worktree {} was not", fixture.task.worktree.display());
        assert!(error.starts_with(&says), "{error}");
    };
    spawn_blocking(remove).await.unwrap();
}

impl Fixture {
    fn add_submodule(&self, path: &str) {
        let library = TestRepo::init(self.home.path().join("library"));
        library.write("file", "x\n").commit("one");
        let url = library.path().to_str().unwrap();
        let worktree = TestRepo::at(&self.task.worktree);
        let allow = ["-c", "protocol.file.allow=always"];
        let add = ["submodule", "--quiet", "add", "--force", url, path];
        worktree.git(&[&allow[..], &add].concat());
        worktree.git(&["commit", "--quiet", "--message", "add a submodule"]);
    }
}

#[tokio::test]
async fn a_worktree_with_a_submodule_is_looked_at_right_before_it_goes_too() {
    let remove = || {
        let mut fixture = Fixture::new();
        fixture.add_submodule("library");
        fs::write(fixture.file("code"), "mine\n").unwrap();

        let kept = fixture.remove(None).unwrap().unwrap();

        let code = format!("{}:code", kept.reference);
        assert_eq!(fixture.repo.git(&["show", &code]), "mine");
        assert!(!fixture.task.worktree.exists());
    };
    spawn_blocking(remove).await.unwrap();
}

/// The rules around a submodule do not count in it.
#[tokio::test]
async fn a_change_in_a_submodule_in_an_ignored_directory_keeps_the_worktree() {
    let remove = || {
        let mut fixture = Fixture::new();
        fs::write(fixture.file(".gitignore"), "vendor/\n").unwrap();
        TestRepo::at(&fixture.task.worktree).git(&["add", ".gitignore"]);
        fixture.add_submodule("vendor/library");
        fixture.ignored = Arc::new(fixture.git.ignored().unwrap());
        fs::write(fixture.file("vendor/library/file"), "mine\n").unwrap();

        let error = fixture.remove(None).unwrap_err().to_string();

        assert!(error.contains("vendor/library/file"), "{error}");
        assert!(fixture.task.worktree.exists());
    };
    spawn_blocking(remove).await.unwrap();
}
