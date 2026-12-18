//! Preparing the worktree of a task, against real repositories and real shells.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use nook_core::Error;
use nook_core::config::{self, default_branch};
use nook_core::daemon::Supervisor;
use nook_core::event::{Event, TaskCreated};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::transition::Trigger;
use nook_core::worktree::{self, BranchName};
use nook_test_support::{TempHome, TestRepo};

const MINIMAL: &str = r#"
[agent]
command = "claude"

[[gate.check]]
name = "test"
command = "cargo test"
"#;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    nook: NookDir,
    project: ProjectName,
    store: EventStore,
    config: config::Worktree,
    task: Task,
}

impl Fixture {
    /// A repository whose `main` has a valid `nook.toml` plus `worktree_config`
    /// as its `[worktree]` section, and a Preparing task whose worktree exists.
    fn new(worktree_config: &str) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("work/repo"));
        repo.write_nook_toml(&format!("{MINIMAL}\n[worktree]\n{worktree_config}"));
        repo.commit("add nook.toml");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let mut store = EventStore::open(&nook, &project).unwrap();
        let loaded = config::load(repo.path(), &default_branch(repo.path()).unwrap()).unwrap();
        // The first task of a new store has ID 1.
        let branch = BranchName::for_task(TaskId::new(1).unwrap());
        let worktree = nook.task_worktree(&project, &branch);
        let task = store
            .create_task(|_| {
                TaskCreated::new(
                    Trigger::Run,
                    branch.as_str().to_owned(),
                    worktree,
                    "run".to_owned(),
                )
                .unwrap()
            })
            .unwrap();
        let base = worktree::base_branch(repo.path(), &loaded.config).unwrap();
        worktree::create(repo.path(), &task, &base).unwrap();
        Self {
            home,
            repo,
            nook,
            project,
            store,
            config: loaded.config.worktree,
            task,
        }
    }

    fn logs(&self) -> PathBuf {
        self.nook.task_logs(&self.project, self.task.id)
    }

    fn prepare(&mut self) -> Result<(), Error> {
        let supervisor = Supervisor::new();
        let logs = self.logs();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the runtime should start")
            .block_on(worktree::prepare(
                &supervisor,
                &mut self.store,
                self.repo.path(),
                &self.task,
                &self.config,
                &logs,
                std::future::pending(),
            ))
    }

    /// The task as the store has it now.
    fn stored_task(&self) -> Task {
        self.store.task(self.task.id).unwrap()
    }

    /// A path outside the worktree and the repository.
    fn outside(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }
}

#[test]
fn a_copied_file_has_the_same_bytes() {
    let mut fixture = Fixture::new("copy = [\"config/local.toml\"]");
    let bytes = [0xff, 0xfe, 0x00, b'a', 0x80, b'\n'];
    // Written after the commit, so the repository does not track it.
    fixture.repo.write("config/local.toml", bytes);

    fixture.prepare().unwrap();

    assert_eq!(
        fs::read(fixture.task.worktree.join("config/local.toml")).unwrap(),
        bytes
    );
    assert_eq!(fixture.stored_task().state, TaskState::Preparing);
}

#[test]
fn a_missing_copy_file_stops_the_task_before_setup() {
    let mut fixture = Fixture::new("");
    let marker = fixture.outside("marker");
    fixture.config.copy = vec!["missing.env".into()];
    fixture.config.setup = Some(format!("touch {}", marker.display()));

    let error = fixture.prepare().unwrap_err();

    assert!(
        matches!(&error, Error::CopyFileMissing { path } if path == Path::new("missing.env")),
        "{error:?}"
    );
    let task = fixture.stored_task();
    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("missing.env"), "{}", task.reason);
    assert!(!marker.exists());
}

#[test]
fn each_shared_entry_is_a_symlink_to_the_original_directory() {
    let mut fixture = Fixture::new("shared = [\"target\", \"a/b\"]");
    fixture.repo.write("target/debug/out", "x");
    fixture.repo.write("a/b/cache", "y");

    fixture.prepare().unwrap();

    for entry in ["target", "a/b"] {
        let link = fixture.task.worktree.join(entry);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let target = fs::read_link(&link).unwrap();
        assert!(target.is_absolute());
        assert_eq!(target, fixture.repo.path().join(entry));
    }
    assert_eq!(
        fs::read(fixture.task.worktree.join("a/b/cache")).unwrap(),
        b"y"
    );
}

#[test]
fn a_missing_shared_directory_stops_the_task() {
    let mut fixture = Fixture::new("shared = [\"node_modules\"]");

    let error = fixture.prepare().unwrap_err();

    assert!(
        matches!(&error, Error::SharedDirMissing { path } if path == Path::new("node_modules")),
        "{error:?}"
    );
    let task = fixture.stored_task();
    assert_eq!(task.state, TaskState::Error);
    assert!(task.reason.contains("node_modules"), "{}", task.reason);
    assert!(!fixture.task.worktree.join("node_modules").exists());
}

#[test]
fn setup_runs_in_the_worktree_after_the_copy() {
    let mut fixture = Fixture::new("copy = [\".env\"]");
    fixture.repo.write(".env", "SECRET=1\n");
    let cwd = fixture.outside("cwd");
    let copied = fixture.outside("copied");
    fixture.config.setup = Some(format!(
        "pwd -P > {}; test -f .env && echo yes > {}",
        cwd.display(),
        copied.display()
    ));

    fixture.prepare().unwrap();

    assert_eq!(
        PathBuf::from(fs::read_to_string(cwd).unwrap().trim()),
        fixture.task.worktree.canonicalize().unwrap()
    );
    assert!(copied.exists());
    assert_eq!(fixture.stored_task().state, TaskState::Preparing);
    // Crash recovery finds the setup process through this event.
    let groups = fixture
        .store
        .events(fixture.task.id)
        .unwrap()
        .into_iter()
        .filter(|recorded| matches!(recorded.event, Event::ProcessGroupStarted(_)))
        .count();
    assert_eq!(groups, 1);
}

#[test]
fn a_failing_setup_writes_its_logs_and_stops_the_task() {
    let mut fixture = Fixture::new("");
    fixture.config.setup = Some("printf 'out\\n'; printf 'err\\n' >&2; exit 3".to_owned());

    let error = fixture.prepare().unwrap_err();

    assert!(matches!(&error, Error::SetupFailed { .. }), "{error:?}");
    let task = fixture.stored_task();
    assert_eq!(task.state, TaskState::Error);
    assert!(
        task.reason.contains("exited with code 3"),
        "{}",
        task.reason
    );
    let logs = fixture.logs();
    assert_eq!(fs::read(logs.join("setup.stdout")).unwrap(), b"out\n");
    assert_eq!(fs::read(logs.join("setup.stderr")).unwrap(), b"err\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&logs), 0o700);
    assert_eq!(mode(&logs.join("setup.stdout")), 0o600);
    assert_eq!(mode(&logs.join("setup.stderr")), 0o600);
}
