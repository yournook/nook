use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nook_core::Error;
use nook_core::records::config::{self};
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::records::transition::Trigger;
use nook_core::repository::branch::{BranchName, default_branch};
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree::{self, Preparation};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_protocol::event::{Event, TaskCreated, WorktreePrepared};
use nook_test_support::{
    TempHome, TestRepo, git, kill_process_group, live_processes_in_group, run_until_stopped,
    system_path, waiter,
};

const MINIMAL: &str = r#"
[[agent]]
name = "fake"
command = "claude"

[[gate]]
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
    environment: Environment,
    task: Task,
    has_run: bool,
}

impl Fixture {
    fn new(worktree_config: &str) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("work/repo"));
        repo.write_nook_toml(&format!("{MINIMAL}\n[worktree]\n{worktree_config}"));
        repo.commit("add nook.toml");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let mut store = EventStore::create(&nook, &project).unwrap();
        let loaded =
            config::load(&nook, repo.path(), &default_branch(repo.path()).unwrap()).unwrap();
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
        let base = loaded.base_branch();
        worktree::create(&nook.project_lock(&project), repo.path(), &task, base).unwrap();
        Self {
            home,
            repo,
            nook,
            project,
            store,
            config: loaded.config.worktree,
            environment: [("PATH", system_path())].into_iter().collect(),
            task,
            has_run: false,
        }
    }

    fn logs(&self) -> PathBuf {
        self.nook.task_logs(&self.project, self.task.id)
    }

    fn prepare(&mut self) -> Result<(), Error> {
        self.prepare_until(std::future::pending())
    }

    fn prepare_until(&mut self, cancel: impl Future<Output = ()>) -> Result<(), Error> {
        let earlier = self.last_prepared();
        let supervisor = Supervisor::with_program(waiter());
        let logs = self.logs();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the runtime should start")
            .block_on(worktree::prepare(
                &supervisor,
                &mut self.store,
                Preparation {
                    nook: &self.nook,
                    task: &self.task,
                    project: &self.project,
                    repo: self.repo.path(),
                    config: &self.config,
                    earlier: earlier.as_ref(),
                    has_run: self.has_run,
                    environment: &self.environment,
                    logs: &logs,
                    place: None,
                },
                cancel,
            ))
    }

    fn stored_task(&self) -> Task {
        self.store.task(self.task.id).unwrap()
    }

    fn last_prepared(&self) -> Option<WorktreePrepared> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events.rev().find_map(|recorded| match recorded.event {
            Event::WorktreePrepared(prepared) => Some(prepared),
            _ => None,
        })
    }

    fn process_groups(&self) -> Vec<u32> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .collect()
    }

    fn assert_no_process_left(&self) {
        let groups = self.process_groups();
        assert_eq!(groups.len(), 1);
        let left = live_processes_in_group(groups[0]);
        kill_process_group(groups[0]);
        assert_eq!(left, Vec::<u32>::new());
    }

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

    assert_eq!(
        error.to_string(),
        "missing.env is listed in worktree.copy of nook.toml or ~/.nook/nook.toml but is missing \
         from the repository"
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
fn a_shared_link_that_the_config_no_longer_names_is_kept() {
    let mut fixture = Fixture::new("shared = [\"target\", \"a/b\"]");
    fixture.repo.write("target/debug/out", "x");
    fixture.repo.write("a/b/cache", "y");
    fixture.prepare().unwrap();
    fixture.config.shared = vec!["target".into()];

    fixture.prepare().unwrap();

    let shared = fixture.last_prepared().unwrap().shared;
    let mut paths: Vec<&Path> = shared.iter().map(|link| link.path.as_path()).collect();
    paths.sort_unstable();
    assert_eq!(paths, [Path::new("a/b"), Path::new("target")]);
}

#[test]
fn a_missing_shared_directory_stops_the_task() {
    let mut fixture = Fixture::new("shared = [\"node_modules\"]");

    let error = fixture.prepare().unwrap_err();

    assert_eq!(
        error.to_string(),
        "node_modules is listed in worktree.shared of nook.toml or ~/.nook/nook.toml but is not a \
         directory in the repository"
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
    assert_eq!(fixture.process_groups().len(), 1);
}

#[test]
fn a_failing_setup_writes_its_logs_and_stops_the_task() {
    let mut fixture = Fixture::new("");
    fixture.config.setup = Some("printf 'out\\n'; printf 'err\\n' >&2; exit 3".to_owned());

    let error = fixture.prepare().unwrap_err();

    assert_eq!(error.to_string(), "setup exited with code 3");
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

/// The test process stands for the daemon, and its environment has more variables.
#[test]
fn setup_has_the_environment_of_the_project_and_the_task_variables() {
    let mut fixture = Fixture::new("");
    fixture.environment = [("PATH", "/usr/bin:/bin"), ("FROM_CONFIG", "yes")]
        .into_iter()
        .collect();
    fixture.config.setup = Some("env".to_owned());

    fixture.prepare().unwrap();

    let output = fs::read_to_string(fixture.logs().join("setup.stdout")).unwrap();
    let mut variables: Vec<&str> = output
        .lines()
        // The shell sets these itself.
        .filter(|line| {
            !["PWD=", "SHLVL=", "_=", "OLDPWD="]
                .iter()
                .any(|own| line.starts_with(own))
        })
        .collect();
    variables.sort_unstable();
    let worktree = format!("NOOK_WORKTREE={}", fixture.task.worktree.display());
    assert_eq!(
        variables,
        [
            "FROM_CONFIG=yes",
            "NOOK_BRANCH=nook/1",
            "NOOK_PROJECT=app",
            "NOOK_TASK_ID=1",
            &worktree,
            "PATH=/usr/bin:/bin",
        ]
    );
}

#[test]
fn what_is_there_before_setup_is_recorded_as_made_only_if_nobody_can_have_worked_there() {
    let made = |fixture: &Fixture| {
        let made = fixture.last_prepared().unwrap().made.unwrap();
        let paths = made.files.into_iter().map(|file| file.path);
        paths.collect::<Vec<PathBuf>>()
    };
    let setup = "copy = [\".env\"]\nsetup = \"test -e made || echo x > made\"";
    for (has_run, expected) in [(false, vec!["half", "made"]), (true, vec!["made"])] {
        let mut fixture = Fixture::new(setup);
        fixture.repo.write(".env", "A=1\n");
        fs::write(fixture.task.worktree.join("half"), "x").unwrap();
        fixture.has_run = has_run;

        fixture.prepare().unwrap();

        let expected: Vec<PathBuf> = expected.into_iter().map(PathBuf::from).collect();
        assert_eq!(made(&fixture), expected, "{has_run}");
        if has_run {
            continue;
        }

        fs::write(fixture.task.worktree.join("half"), "edited").unwrap();
        fs::write(fixture.task.worktree.join("work"), "x").unwrap();
        fixture.prepare().unwrap();
        assert_eq!(made(&fixture), [PathBuf::from("made")]);
    }
}

/// A person can work there after the first setup, and an agent can have been there before it.
#[test]
fn only_what_a_setup_brings_into_a_new_submodule_before_any_agent_is_recorded() {
    let brought = |fixture: &Fixture| fixture.last_prepared().unwrap().in_submodules;
    for (has_run, then) in [(false, "true"), (false, "exit 1"), (true, "true")] {
        let mut fixture = Fixture::new("");
        let library = TestRepo::init(fixture.outside("library"));
        library.write("file", "x\n").commit("a library");
        let allow = ["-c", "protocol.file.allow=always"];
        let library = library.path().to_str().unwrap();
        let add = ["submodule", "--quiet", "add", library, "sub"];
        fixture.repo.git(&[&allow[..], &add].concat());
        fixture.repo.commit("add a submodule");
        let worktree = fixture.task.worktree.clone();
        git(&worktree, &["reset", "--quiet", "--hard", "main"]);
        // An agent of Nook that runs this test cannot push to `origin`, see `no_push`.
        let fill_in = "git -c protocol.file.allow=always submodule --quiet update --init && \
                       { ! git -C sub config remote.origin.url || \
                       git -C sub remote rename origin library; }";
        let make = "git -c user.name=a -c user.email=a@example.com -C sub commit-tree -p HEAD";
        fixture.config.setup = Some(format!(
            "{fill_in} && git -C sub branch first $({make} -m first 'HEAD^{{tree}}'); {then}"
        ));
        fixture.has_run = has_run;
        assert_eq!(fixture.prepare().is_ok(), then == "true");
        let sub = worktree.join("sub");
        let first = git(&sub, &["rev-parse", "first"]).trim().to_owned();
        if has_run {
            assert_eq!(brought(&fixture), Vec::<String>::new());
            continue;
        }
        assert_eq!(brought(&fixture), [&*first], "the remote has the others");

        let theirs = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "theirs"];
        let theirs = git(&sub, &theirs);
        git(&sub, &["branch", "theirs", theirs.trim()]);
        fixture.config.setup = Some(format!(
            "git -C sub branch second $({make} -p theirs -m second 'HEAD^{{tree}}')"
        ));
        fixture.prepare().unwrap();
        git(&sub, &["rev-parse", "second"]);
        assert_eq!(brought(&fixture), [&*first]);

        // Nobody can tell what is in there if something is staged, which the setup takes away.
        std::fs::write(sub.join("file"), "theirs\n").unwrap();
        git(&sub, &["add", "file"]);
        fixture.config.setup = Some("git -C sub reset --quiet --hard".to_owned());
        fixture.prepare().unwrap();
        assert_eq!(brought(&fixture), [first]);
    }
}

#[test]
fn a_setup_past_its_timeout_is_stopped_and_stops_the_task() {
    let mut fixture = Fixture::new("");
    fixture.config.setup = Some(format!("{0} & {0}", run_until_stopped()));
    fixture.config.setup_timeout = Duration::from_secs(1);

    let error = fixture.prepare().unwrap_err();

    assert_eq!(error.to_string(), "setup timed out after 1s");
    let task = fixture.stored_task();
    assert_eq!(task.state, TaskState::Error);
    assert_eq!(task.reason, "setup timed out after 1s");
    fixture.assert_no_process_left();
}

#[test]
fn a_process_that_setup_leaves_behind_is_stopped() {
    for (then, succeeds) in [("", true), ("exit 3", false)] {
        let setup = format!("{} & {then}", run_until_stopped());
        let mut fixture = Fixture::new("");
        fixture.config.setup = Some(setup.clone());

        assert_eq!(fixture.prepare().is_ok(), succeeds, "{setup}");

        fixture.assert_no_process_left();
    }
}

/// The reason is not that the entry is missing, and whoever reads that it is would look in vain.
#[test]
fn an_entry_below_a_file_stops_the_task_with_the_reason_of_the_system() {
    for is_shared in [false, true] {
        let mut fixture = Fixture::new("");
        fixture.repo.write("file", "x");
        let entry = vec!["file/below".into()];
        if is_shared {
            fixture.config.shared = entry;
        } else {
            fixture.config.copy = entry;
        }

        fixture.prepare().unwrap_err();

        let reason = fixture.stored_task().reason;
        assert!(reason.contains("file/below"), "{reason}");
        assert!(reason.contains("Not a directory"), "{reason}");
    }
}

#[test]
fn a_setup_that_was_interrupted_is_recorded_as_that_and_not_as_failed() {
    let mut fixture = Fixture::new("");
    fixture.config.setup = Some(run_until_stopped());

    let error = fixture.prepare_until(std::future::ready(())).unwrap_err();

    assert!(matches!(error, Error::Interrupted { .. }), "{error:?}");
    let events = fixture.store.events(fixture.task.id).unwrap();
    let ends = events.iter().filter_map(|recorded| match &recorded.event {
        Event::StateChanged(change) => Some(change.interrupted),
        _ => None,
    });
    assert_eq!(ends.collect::<Vec<_>>(), [true]);
}
