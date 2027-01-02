use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_core::Error;
use nook_core::records::activity::Watch;
use nook_core::records::config;
use nook_core::records::store::{EventStore, Stores};
use nook_core::records::task::{Task, TaskState};
use nook_core::records::transition::Trigger;
use nook_core::repository::branch::BranchName;
use nook_core::repository::project::ProjectName;
use nook_core::repository::task_git::TaskGit;
use nook_core::run::account::Accounts;
use nook_core::run::agent::{self, AgentRun, Ran, Ready};
use nook_core::run::commit;
use nook_core::run::operation::{Hooks, RefWatch};
use nook_core::run::worktree::{self, Preparation};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_protocol::event::{
    CommitRecorded, DiffSummary, Event, FileChange, RefsChanged, TaskCreated,
};
use nook_test_support::{
    APPLE_DOUBLE, DS_STORE, FakeAgent, Step, TempHome, TestRepo, git, waiter, write_executable,
};
use tokio::time::timeout;

const LONG: Duration = Duration::from_secs(60);

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    nook: NookDir,
    project: ProjectName,
    store: EventStore,
    task: Task,
    base: String,
    config: config::Worktree,
}

impl Fixture {
    fn new(files: &[(&str, &[u8])]) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("README", "readme\n");
        for (path, contents) in files {
            repo.write(path, contents);
        }
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let mut store = EventStore::create(&nook, &project).unwrap();
        let task = store
            .create_task(|id| {
                let branch = BranchName::for_task(id);
                let worktree = nook.task_worktree(&project, &branch);
                TaskCreated::new(
                    Trigger::Run,
                    branch.as_str().to_owned(),
                    worktree,
                    "run".to_owned(),
                )
                .unwrap()
            })
            .unwrap();
        let base =
            worktree::create(&nook.project_lock(&project), repo.path(), &task, "main").unwrap();
        Self {
            home,
            repo,
            nook,
            project,
            store,
            task,
            base,
            config: config::Worktree {
                base: None,
                setup: None,
                setup_timeout: LONG,
                copy: Vec::new(),
                shared: Vec::new(),
            },
        }
    }

    async fn run(&mut self, agent: FakeAgent) -> Result<CommitRecorded, Error> {
        let (task, git) = self.run_agent(agent).await;
        self.commit(&task, &git).await
    }

    async fn commit(&mut self, task: &Task, git: &Arc<TaskGit>) -> Result<CommitRecorded, Error> {
        let diff = self.diff_path();
        let (store, base, config) = (&mut self.store, &self.base, &self.config);
        let (recorded, _) = commit::run(store, task, base, config, git, &diff, None).await?;
        Ok(recorded)
    }

    async fn run_agent(&mut self, agent: FakeAgent) -> (Task, Arc<TaskGit>) {
        let supervisor = Supervisor::with_program(waiter());
        let logs = self.nook.task_logs(&self.project, self.task.id);
        let path = std::env::var("PATH").unwrap();
        let environment: Environment = [("PATH", path)].into_iter().collect();
        let preparation = Preparation {
            nook: &self.nook,
            task: &self.task,
            project: &self.project,
            repo: self.repo.path(),
            config: &self.config,
            earlier: None,
            has_run: false,
            environment: &environment,
            logs: &logs,
            place: None,
        };
        let cancel = std::future::pending();
        worktree::prepare(&supervisor, &mut self.store, preparation, cancel)
            .await
            .unwrap();
        let index = self.nook.task_index(&self.project, self.task.id);
        let git = Arc::new(TaskGit::open(self.worktree(), index).unwrap());
        let script = agent.write_to(self.home.path());
        let agent = config::Agent {
            name: "fake".to_owned(),
            kind: None,
            prompt: "{task}".to_owned(),
            command: script.path().to_str().unwrap().to_owned(),
            args: Vec::new(),
            interactive_args: None,
            sandbox: None,
            timeout: LONG,
            file: config::ConfigFile::Project,
        };
        let mut run = AgentRun {
            task: &self.task,
            project: &self.project,
            place: None,
            repo: &self.task.worktree,
            agent: &agent,
            prompt: Some("a prompt"),
            conversation: None,
            if_gone: None,
            anew_because: None,
            environment: &environment,
            logs: &logs,
            hooks: &Hooks::new(&self.nook, Stores::new(self.nook.clone())),
            refs: &RefWatch::default(),
            watch: &Watch::default(),
            accounts: &Accounts::new(self.nook.clone(), Environment::default()),
            look: agent::LOOK,
        };
        let (store, never, look) = (&mut self.store, std::future::pending(), || {
            std::future::ready(Ok(()))
        });
        let ready = agent::get_ready(&supervisor, store, &mut run, false, never, look);
        let ready = timeout(LONG, ready).await.expect("it gets ready");
        let (given, ()) = ready.unwrap().unwrap();
        let ran = agent::run(
            &supervisor,
            store,
            Ready { run, given },
            std::future::pending(),
            std::future::ready(true),
            std::future::ready(None),
            std::future::ready(Ok(RefsChanged::default())),
        );
        let ran = timeout(LONG * 2, ran).await.expect("it ends");
        let Ran::Over { task, is_compared } = ran.unwrap() else {
            panic!("it has no conversation to leave");
        };
        assert!(!is_compared, "the caller does that before it commits");
        assert_eq!(task.state, TaskState::Verifying, "{}", task.reason);
        (*task, git)
    }

    fn diff_path(&self) -> PathBuf {
        self.nook.task_diff(&self.project, self.task.id)
    }

    fn diff(&self) -> String {
        std::fs::read_to_string(self.diff_path()).unwrap()
    }

    fn worktree(&self) -> &Path {
        &self.task.worktree
    }

    fn branch_head(&self) -> String {
        self.repo
            .git(&["rev-parse", &format!("refs/heads/{}", self.task.branch)])
    }

    fn commits_on_top(&self) -> String {
        let range = format!("{}..{}", self.base, self.branch_head());
        self.repo.git(&["rev-list", "--count", &range])
    }

    fn status(&self) -> String {
        git(self.worktree(), &["status", "--porcelain"])
    }

    fn changes_of_last_commit(&self) -> String {
        git(
            self.worktree(),
            &["show", "--format=", "--name-status", "--no-renames", "HEAD"],
        )
    }

    fn recorded_commits(&self) -> Vec<CommitRecorded> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::CommitRecorded(commit) => Some(commit),
                _ => None,
            })
            .collect()
    }

    fn recorded_summaries(&self) -> Vec<DiffSummary> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        events
            .filter_map(|recorded| match recorded.event {
                Event::DiffSummaryRecorded(summary) => Some(summary),
                _ => None,
            })
            .collect()
    }
}

#[tokio::test]
async fn an_added_an_edited_and_a_deleted_file_go_into_one_commit() {
    let mut fixture = Fixture::new(&[("edited", b"old\n"), ("deleted", b"gone\n")]);
    let agent = FakeAgent::new()
        .write("dir/added", "new\n")
        .write("edited", "new\n")
        .step(Step::delete("deleted"));

    let recorded = fixture.run(agent).await.unwrap();

    assert_eq!(
        fixture.changes_of_last_commit(),
        "D\tdeleted\nA\tdir/added\nM\tedited"
    );
    assert_eq!(fixture.commits_on_top(), "1");
    assert_eq!(fixture.status(), "");
    let commit = fixture.branch_head();
    let expected = CommitRecorded {
        commit,
        created: true,
    };
    assert_eq!(recorded, expected);
    assert_eq!(fixture.recorded_commits(), [expected]);
    let task = fixture.store.task(fixture.task.id).unwrap();
    assert_eq!(task.state, TaskState::Verifying);
}

/// The Finder writes one of them, and macOS the others on a disk that cannot keep what a file has
/// besides its text.
#[tokio::test]
async fn files_that_macos_writes_by_itself_are_committed_only_if_git_tracks_them() {
    let files: [(&str, &[u8]); 2] = [("tracked/.DS_Store", b"old"), (".gitignore", b"ignored\n")];
    let mut fixture = Fixture::new(&files);
    let (task, git) = fixture.run_agent(FakeAgent::new()).await;
    let worktree = TestRepo::at(fixture.worktree());
    for (name, text) in [
        ("tracked/.DS_Store", DS_STORE),
        (".DS_Store", DS_STORE),
        ("ignored/.DS_Store", DS_STORE),
        ("dir/._added", APPLE_DOUBLE),
        ("dir/added", "new\n"),
        ("._dir/file", "new\n"),
        // Somebody else gave it the name.
        ("dir/._needed", "new\n"),
        ("other/.DS_Store", "new\n"),
        ("ignored/._needed", "new\n"),
    ] {
        worktree.write(name, text);
    }

    fixture.commit(&task, &git).await.unwrap();

    assert_eq!(
        fixture.changes_of_last_commit(),
        "A\t._dir/file\nA\tdir/._needed\nA\tdir/added\nA\tother/.DS_Store\n\
         M\ttracked/.DS_Store"
    );
    assert_eq!(fixture.status(), "?? .DS_Store\n?? dir/._added");
}

#[tokio::test]
async fn a_change_left_after_the_agents_own_commit_goes_into_one_commit_on_top() {
    let mut fixture = Fixture::new(&[]);
    let agent = FakeAgent::new()
        .write("first", "1\n")
        .commit("by the agent")
        .write("second", "2\n");

    fixture.run(agent).await.unwrap();

    assert_eq!(fixture.commits_on_top(), "2");
    assert_eq!(fixture.changes_of_last_commit(), "A\tsecond");
    let parent = git(fixture.worktree(), &["log", "-1", "--format=%s", "HEAD^"]);
    assert_eq!(parent, "by the agent");
    let commit = fixture.branch_head();
    assert_eq!(
        fixture.recorded_commits(),
        [CommitRecorded {
            commit,
            created: true,
        }]
    );
}

#[tokio::test]
async fn the_agents_own_commit_is_recorded_when_nothing_is_left() {
    let mut fixture = Fixture::new(&[]);
    let agent = FakeAgent::new()
        .write("first", "1\n")
        .commit("by the agent");

    fixture.run(agent).await.unwrap();

    assert_eq!(fixture.commits_on_top(), "1");
    let subject = git(fixture.worktree(), &["log", "-1", "--format=%s"]);
    assert_eq!(subject, "by the agent");
    let commit = fixture.branch_head();
    assert_eq!(
        fixture.recorded_commits(),
        [CommitRecorded {
            commit,
            created: false,
        }]
    );
}

#[tokio::test]
async fn a_message_that_keeps_github_from_checking_is_noticed_in_every_commit() {
    let mut fixture = Fixture::new(&[]);
    let agent = FakeAgent::new()
        .write("first", "1\n")
        .commit("Add it [skip ci]")
        .write("second", "2\n")
        .commit("Add the other one");
    fixture.run(agent).await.unwrap();
    assert_eq!(fixture.commits_on_top(), "2");
    assert_eq!(fixture.recorded_summaries()[0].skips_ci, Some(true));

    let mut fixture = Fixture::new(&[]);
    let agent = FakeAgent::new().write("first", "1\n").commit("Add it");
    fixture.run(agent).await.unwrap();
    assert_eq!(fixture.recorded_summaries()[0].skips_ci, Some(false));
}

#[tokio::test]
async fn the_base_commit_is_recorded_when_the_agent_changes_nothing() {
    let mut fixture = Fixture::new(&[]);

    fixture.run(FakeAgent::new()).await.unwrap();

    let base_commit = fixture.base.clone();
    assert_eq!(fixture.branch_head(), base_commit);
    assert_eq!(
        fixture.recorded_commits(),
        [CommitRecorded {
            commit: base_commit.clone(),
            created: false,
        }]
    );
    assert_eq!(
        fixture.recorded_summaries(),
        [DiffSummary {
            base_commit,
            files: Vec::new(),
            skips_ci: Some(false),
        }]
    );
}

#[tokio::test]
async fn an_ignored_file_is_not_committed() {
    let mut fixture = Fixture::new(&[(".gitignore", b"*.log\n")]);
    let agent = FakeAgent::new().write("debug.log", "x").write("kept", "x");

    fixture.run(agent).await.unwrap();

    assert_eq!(fixture.changes_of_last_commit(), "A\tkept");
    assert!(fixture.worktree().join("debug.log").exists());
}

#[tokio::test]
async fn the_diff_summary_counts_the_lines_of_every_file_against_the_base() {
    let mut fixture = Fixture::new(&[
        ("edited", b"1\n2\n3\n"),
        ("deleted", b"1\n2\n"),
        ("image", b"\x00\x01\x02"),
    ]);
    let agent = FakeAgent::new()
        .write("committed", "1\n2\n3\n")
        .commit("by the agent")
        .write("edited", "1\ntwo\n3\n4\n")
        .write("with space \u{e9}", "1\n")
        .write(":new", "1\n")
        .step(Step::delete("deleted"))
        .step(Step::delete("image"));

    fixture.run(agent).await.unwrap();

    let file = |path: &str, is_new, added, deleted| FileChange {
        path: path.to_owned(),
        is_new,
        added,
        deleted,
    };
    assert_eq!(
        fixture.recorded_summaries(),
        [DiffSummary {
            base_commit: fixture.base.clone(),
            files: vec![
                file(":new", true, Some(1), Some(0)),
                file("committed", true, Some(3), Some(0)),
                file("deleted", false, Some(0), Some(2)),
                file("edited", false, Some(2), Some(1)),
                file("image", false, None, None),
                file("with space \u{e9}", true, Some(1), Some(0)),
            ],
            skips_ci: Some(false),
        }]
    );
}

#[tokio::test]
async fn copied_files_and_shared_links_are_left_out_even_if_the_agent_staged_them() {
    let mut fixture = Fixture::new(&[(".gitignore", b"target/\nignored.env\n")]);
    fixture.repo.write(".env", "SECRET=1\n");
    fixture.repo.write("ignored.env", "SECRET=2\n");
    fixture.repo.write("target/output", "x");
    fixture.config.copy = vec!["./.env".into(), "ignored.env".into()];
    fixture.config.shared = vec!["target".into()];
    let agent = FakeAgent::new()
        .write("added", "x\n")
        .step(Step::git(&["add", "--all"]));

    fixture.run(agent).await.unwrap();

    assert_eq!(fixture.changes_of_last_commit(), "A\tadded");
    assert_eq!(fixture.status(), "?? .env\n?? target");
}

#[tokio::test]
async fn a_worktree_with_only_prepared_files_has_nothing_to_commit() {
    let mut fixture = Fixture::new(&[]);
    fixture.repo.write(".env", "SECRET=1\n");
    fixture.config.copy = vec![".env".into()];

    let recorded = fixture.run(FakeAgent::new()).await.unwrap();

    assert!(!recorded.created);
    assert_eq!(recorded.commit, fixture.base);
}

#[tokio::test]
async fn a_change_to_a_copied_file_that_is_tracked_is_committed() {
    let mut fixture = Fixture::new(&[("settings", b"old\n")]);
    fixture.config.copy = vec!["settings".into()];

    fixture
        .run(FakeAgent::new().write("settings", "new\n"))
        .await
        .unwrap();

    assert_eq!(fixture.changes_of_last_commit(), "M\tsettings");
    assert_eq!(fixture.status(), "");
}

#[tokio::test]
async fn the_commit_has_the_configured_author_and_runs_no_hook_and_no_signing() {
    let mut fixture = Fixture::new(&[]);
    for hook in ["pre-commit", "commit-msg", "prepare-commit-msg"] {
        let path = fixture.repo.path().join(".git/hooks").join(hook);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_executable(&path, "#!/bin/sh\nexit 1\n");
    }
    fixture.repo.git(&["config", "commit.gpgSign", "true"]);
    fixture.repo.git(&["config", "gpg.program", "false"]);

    fixture
        .run(FakeAgent::new().write("added", "x\n"))
        .await
        .unwrap();

    assert_eq!(
        git(fixture.worktree(), &["log", "-1", "--format=%an <%ae>%n%B"]),
        "Dev <dev@example.com>\nnook/1\n\nNook-Task: 1"
    );
}

#[tokio::test]
async fn a_title_that_looks_like_a_comment_of_git_is_the_subject() {
    let mut fixture = Fixture::new(&[]);
    fixture.repo.git(&["config", "commit.cleanup", "strip"]);
    let agent = FakeAgent::new().write("added", "x\n");
    let (mut task, git_of_task) = fixture.run_agent(agent).await;
    task.given_title = Some("#52: add it".parse().unwrap());

    fixture.commit(&task, &git_of_task).await.unwrap();

    assert_eq!(
        git(fixture.worktree(), &["log", "-1", "--format=%B"]),
        "#52: add it\n\nNook-Task: 1"
    );
}

#[tokio::test]
async fn an_agent_that_leaves_the_task_branch_moves_the_task_to_error() {
    for (switch, head) in [
        (["switch", "--create", "other"], "refs/heads/other"),
        (["switch", "--orphan", "other"], "refs/heads/other"),
        (["switch", "--detach", "HEAD"], "a detached HEAD"),
    ] {
        let mut fixture = Fixture::new(&[]);
        let agent = FakeAgent::new()
            .step(Step::git(&switch))
            .write("added", "x");

        let error = fixture.run(agent).await.unwrap_err();

        assert_eq!(
            error.to_string(),
            format!("the worktree is on {head}, not on the task's branch \"nook/1\"")
        );
        let task = fixture.store.task(fixture.task.id).unwrap();
        assert_eq!(task.state, TaskState::Error);
        assert!(task.reason.contains(head), "{}", task.reason);
        assert_eq!(fixture.branch_head(), fixture.base);
        assert_eq!(fixture.recorded_commits(), []);
    }
}

#[tokio::test]
async fn the_diff_file_holds_an_added_a_changed_and_a_deleted_file() {
    let mut fixture = Fixture::new(&[("changed", b"1\n2\n"), ("deleted", b"gone\n")]);
    let agent = FakeAgent::new()
        .write("added", "new\n")
        .commit("by the agent")
        .write("changed", "1\ntwo\n")
        .step(Step::delete("deleted"));

    fixture.run(agent).await.unwrap();

    let blob = |revision: &str, path: &str| {
        let object = format!("{revision}:{path}");
        fixture.repo.git(&["rev-parse", &object])
    };
    let (base, head) = (fixture.base.as_str(), fixture.branch_head());
    let none = "0".repeat(40);
    let expected = format!(
        "diff --git a/added b/added\n\
         new file mode 100644\n\
         index {none}..{added}\n\
         --- /dev/null\n\
         +++ b/added\n\
         @@ -0,0 +1 @@\n\
         +new\n\
         diff --git a/changed b/changed\n\
         index {before}..{after} 100644\n\
         --- a/changed\n\
         +++ b/changed\n\
         @@ -1,2 +1,2 @@\n \
         1\n\
         -2\n\
         +two\n\
         diff --git a/deleted b/deleted\n\
         deleted file mode 100644\n\
         index {deleted}..{none}\n\
         --- a/deleted\n\
         +++ /dev/null\n\
         @@ -1 +0,0 @@\n\
         -gone\n",
        added = blob(&head, "added"),
        before = blob(base, "changed"),
        after = blob(&head, "changed"),
        deleted = blob(base, "deleted"),
    );
    assert_eq!(fixture.diff(), expected);
    let path = fixture.diff_path();
    assert_eq!(fixture.repo.head(), fixture.base);
    fixture
        .repo
        .git(&["apply", "--check", path.to_str().unwrap()]);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
}

/// In the same repository, `git apply` would take the contents of a binary file from there.
#[tokio::test]
async fn the_diff_file_reproduces_files_that_are_binary_or_not_utf_8() {
    let files: [(&str, &[u8]); 3] = [
        (".gitattributes", b"image binary\n"),
        ("image", b"\x00\x01\xff"),
        ("latin-1", b"caf\xe9\n"),
    ];
    let mut fixture = Fixture::new(&files);
    let agent = FakeAgent::new()
        .write("image", "new contents")
        .step(Step::git(&["mv", "latin-1", "with space \u{e9}"]));

    fixture.run(agent).await.unwrap();

    let other = TestRepo::init(fixture.home.path().join("other"));
    other.write("README", "readme\n");
    for (path, contents) in files {
        other.write(path, contents);
    }
    other.commit("the same files");
    let path = fixture.diff_path();
    other.git(&["apply", "--index", path.to_str().unwrap()]);
    let tree = format!("{}^{{tree}}", fixture.branch_head());
    assert_eq!(
        other.git(&["write-tree"]),
        fixture.repo.git(&["rev-parse", &tree])
    );
}

#[tokio::test]
async fn the_diff_file_is_empty_when_the_agent_changes_nothing() {
    let mut fixture = Fixture::new(&[]);

    fixture.run(FakeAgent::new()).await.unwrap();

    assert_eq!(fixture.diff(), "");
}

#[tokio::test]
async fn the_diff_file_has_only_the_changes_of_the_task_when_the_base_branch_moves() {
    let mut fixture = Fixture::new(&[]);
    let (task, git) = fixture
        .run_agent(FakeAgent::new().write("by-the-task", "x\n"))
        .await;
    fixture.repo.write("by-a-person", "x\n");
    let moved = fixture.repo.commit("move the base branch");
    assert_ne!(moved, fixture.base);

    fixture.commit(&task, &git).await.unwrap();

    let diff = fixture.diff();
    let files: Vec<&str> = diff
        .lines()
        .filter(|line| line.starts_with("diff "))
        .collect();
    assert_eq!(files, ["diff --git a/by-the-task b/by-the-task"]);
}

#[tokio::test]
async fn a_diff_file_that_cannot_be_written_moves_the_task_to_error() {
    let mut fixture = Fixture::new(&[]);
    std::fs::create_dir_all(fixture.diff_path()).unwrap();

    let error = fixture.run(FakeAgent::new()).await.unwrap_err();

    assert_eq!(
        error.to_string(),
        format!("could not write the diff {}", fixture.diff_path().display())
    );
    let task = fixture.store.task(fixture.task.id).unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert!(
        task.reason.contains("could not write the diff"),
        "{}",
        task.reason
    );
}

/// The index is copied, and a shared part of it would stay behind.
#[tokio::test]
async fn the_index_is_one_file_whatever_the_settings_say() {
    let mut fixture = Fixture::new(&[]);
    fixture.repo.git(&["config", "core.splitIndex", "true"]);

    let agent = FakeAgent::new().write("added", "x");
    fixture.run(agent).await.unwrap();

    let git_dir = git(fixture.worktree(), &["rev-parse", "--git-dir"]);
    let names = std::fs::read_dir(git_dir).unwrap();
    let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let names: Vec<String> = names.collect();
    assert!(names.contains(&"index".to_owned()), "{names:?}");
    assert!(
        !names.iter().any(|name| name.starts_with("sharedindex")),
        "{names:?}"
    );
}
