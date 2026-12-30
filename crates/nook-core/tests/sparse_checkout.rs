//! Tasks in a repository with a sparse checkout, from the agent until the worktree goes.
//! The tests protect `docs/security-model.md#what-nook-protects`,
//! "The verdict belongs to the commit."

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree::DropOutcome;
use nook_core::service::scheduler::{NewTask, Scheduler, Work};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_test_support::{TempHome, TestRepo, git, waiter};

const LONG: Duration = Duration::from_secs(60);

/// What puts only `app` and the files at the root in the worktree, with cone mode and without it.
const MODES: [&[&str]; 2] = [
    &["sparse-checkout", "set", "--cone", "app"],
    &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
];

/// Passes only in such a worktree, with what the agent does in most tests.
const IS_SPARSE: &str = "grep -q changed app/code && test ! -e other";

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    project: ProjectName,
    store: EventStore,
    scheduler: Scheduler,
}

impl Fixture {
    /// A project with the files `app/code`, `app/more`, and `other/file`, and with `checks` after
    /// one another. The agent runs the script of [`agent_does`](Self::agent_does).
    fn new(settings: &str, checks: &[&str]) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let script = home.path().join("agent.sh");
        let mut config = format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"-e\", '{}']\n",
            script.display()
        );
        for (index, check) in checks.iter().enumerate() {
            let _ = write!(
                config,
                "[[gate]]\nname = \"check {index}\"\ncommand = '''{check}'''\n"
            );
        }
        config.push_str(settings);
        repo.set_user().write_nook_toml(&config);
        for path in ["app/code", "app/more", "other/file"] {
            repo.write(path, "base\n");
        }
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let store = EventStore::create(&nook, &project).unwrap();
        let path = std::env::var("PATH").unwrap();
        let environment: Environment = [("PATH", path)].into_iter().collect();
        let scheduler = Scheduler::new(
            nook,
            Arc::new(Supervisor::with_program(waiter())),
            environment,
        );
        let fixture = Self {
            home,
            repo,
            project,
            store,
            scheduler,
        };
        fixture.agent_does("echo changed > app/code");
        fixture
    }

    /// The same with a repository that has a sparse checkout, which a new worktree takes over.
    fn sparse(mode: &[&str], checks: &[&str]) -> Self {
        let fixture = Self::new("", checks);
        fixture.repo.git(mode);
        fixture
    }

    fn agent_does(&self, script: &str) {
        fs::write(self.home.path().join("agent.sh"), script).unwrap();
    }

    /// Runs a new task to its end.
    async fn run(&self) -> Task {
        let work = Work::Prompt("a task".to_owned());
        let new = NewTask::new(self.project.clone(), work);
        let id = self.scheduler.request(new).await.unwrap().id;
        self.ended(id).await
    }

    async fn retry(&self, id: TaskId) -> Task {
        let project = self.project.clone();
        let retry = self.scheduler.retry(project, id, None, None);
        retry.await.unwrap();
        self.ended(id).await
    }

    async fn recheck(&self, id: TaskId) -> Task {
        let project = self.project.clone();
        let recheck = self.scheduler.recheck(project, id, Vec::new());
        recheck.await.unwrap();
        self.ended(id).await
    }

    /// Waits until the task `id` has ended.
    async fn ended(&self, id: TaskId) -> Task {
        let ended = async {
            loop {
                let task = self.store.task(id).unwrap();
                if matches!(
                    task.state,
                    TaskState::NeedsReview
                        | TaskState::Passed
                        | TaskState::Failed
                        | TaskState::Error
                ) {
                    return task;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(LONG, ended)
            .await
            .expect("the task should end")
    }

    async fn clean(&self, task: &Task) -> Result<(), String> {
        let cleaned = self.scheduler.clean(self.project.clone(), task.id).await;
        cleaned.map(drop).map_err(|error| error.to_string())
    }

    /// Drops `task`, and returns the commit with what was not committed, if there was anything.
    async fn drop_task(&self, task: &Task) -> Result<Option<String>, String> {
        let project = self.project.clone();
        let dropped = self.scheduler.drop_task(project, task.id, None).await;
        match dropped.map_err(|error| error.to_string())?.outcome {
            DropOutcome::WorktreeRemoved { saved } => Ok(saved),
            other => panic!("{other:?}"),
        }
    }

    /// What the branch of `task` has in `path`.
    fn committed(&self, task: &Task, path: &str) -> String {
        self.repo.git(&["show", &format!("{}:{path}", task.branch)])
    }
}

fn status(worktree: &Path) -> String {
    git(worktree, &["status", "--porcelain"])
}

#[tokio::test]
async fn a_task_in_a_sparse_checkout_passes_and_can_be_cleaned_and_dropped() {
    for mode in MODES {
        for is_dropped in [false, true] {
            let fixture = Fixture::sparse(mode, &[IS_SPARSE, IS_SPARSE]);

            let task = fixture.run().await;

            let reason = &task.reason;
            assert_eq!(task.state, TaskState::Passed, "{mode:?}: {reason}");
            assert_eq!(fixture.committed(&task, "app/code"), "changed");
            assert_eq!(fixture.committed(&task, "other/file"), "base");
            // A person who looks into the worktree sees no file as deleted either.
            assert_eq!(status(&task.worktree), "");

            if is_dropped {
                assert_eq!(fixture.drop_task(&task).await, Ok(None));
                assert_eq!(fixture.committed(&task, "other/file"), "base");
            } else {
                assert_eq!(fixture.clean(&task).await, Ok(()));
            }
            assert!(!task.worktree.exists());
        }
    }
}

/// The repository itself has all files.
#[tokio::test]
async fn a_setup_can_make_the_checkout_sparse() {
    for mode in MODES {
        let words: Vec<_> = mode.iter().map(|word| format!("\"{word}\"")).collect();
        let setup = format!("[worktree]\nsetup = '''git {}'''\n", words.join(" "));
        let fixture = Fixture::new(&setup, &[IS_SPARSE]);

        let task = fixture.run().await;

        assert_eq!(task.state, TaskState::Passed, "{mode:?}: {}", task.reason);
        assert_eq!(fixture.clean(&task).await, Ok(()));
        assert!(!task.worktree.exists());
    }
}

#[tokio::test]
async fn a_task_in_a_sparse_checkout_can_be_rechecked_retried_and_restored() {
    for mode in MODES {
        let fixture = Fixture::sparse(mode, &["grep -q good app/code && test ! -e other"]);
        let task = fixture.run().await;
        assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
        let task = fixture.recheck(task.id).await;
        assert_eq!(task.state, TaskState::Failed, "{}", task.reason);

        fixture.agent_does("echo good > app/code");
        // What a person deleted before the retry is a change of the task.
        fs::remove_file(task.worktree.join("app/more")).unwrap();
        let task = fixture.retry(task.id).await;

        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(fixture.committed(&task, "app/code"), "good");
        assert_eq!(fixture.committed(&task, "other/file"), "base");
        let app = fixture
            .repo
            .git(&["ls-tree", "--name-only", &task.branch, "app/"]);
        assert_eq!(app, "app/code");

        // What is not committed is saved, and nothing else.
        fs::write(task.worktree.join("app/code"), "good and new\n").unwrap();
        assert!(fixture.drop_task(&task).await.unwrap().is_some());
        assert_eq!(fixture.committed(&task, "app/code"), "good and new");
        assert_eq!(fixture.committed(&task, "other/file"), "base");
        let task = fixture.retry(task.id).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(fixture.committed(&task, "other/file"), "base");
    }
}

/// The commit has the file, so the next check would not run on what the commit has.
#[tokio::test]
async fn a_file_that_a_check_deleted_is_missed_also_in_a_sparse_checkout() {
    for mode in MODES {
        let fixture = Fixture::sparse(mode, &["rm app/more", "true"]);

        let task = fixture.run().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert!(task.reason.ends_with("\n D app/more"), "{}", task.reason);
        let error = fixture.clean(&task).await.unwrap_err();
        assert!(error.contains("has uncommitted changes"), "{error}");
        assert!(error.ends_with("\n D app/more"), "{error}");
        assert!(task.worktree.exists());
    }
}

/// Git does not commit such a file, so it would be lost with the worktree.
#[tokio::test]
async fn a_changed_file_outside_the_patterns_keeps_the_worktree_and_the_error_says_why() {
    for mode in MODES {
        let fixture = Fixture::sparse(mode, &["true"]);
        fixture.agent_does("mkdir other; echo mine > other/file");

        let task = fixture.run().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let why = "\n M other/file\nother/file is outside the patterns of the sparse checkout, so \
                   Git leaves it out of a commit; commit it yourself with git add --sparse and git \
                   commit, or delete it if you do not need the change";
        assert!(task.reason.ends_with(why), "{}", task.reason);
        assert_eq!(fixture.committed(&task, "other/file"), "base");
        for error in [
            fixture.clean(&task).await.unwrap_err(),
            fixture.drop_task(&task).await.unwrap_err(),
        ] {
            assert!(error.contains("was not removed"), "{error}");
            assert!(error.ends_with(why), "{error}");
        }
        let file = task.worktree.join("other/file");
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");

        fs::remove_file(&file).unwrap();
        assert_eq!(fixture.drop_task(&task).await, Ok(None));
        assert_eq!(fixture.committed(&task, "other/file"), "base");
    }
}

/// Only the index of the worktree has it, and Nook replaces that with its own commit.
#[tokio::test]
async fn a_change_that_is_only_staged_outside_the_patterns_is_not_lost() {
    for mode in MODES {
        let fixture = Fixture::sparse(mode, &["true"]);
        fixture.agent_does(
            "mkdir other; echo mine > other/file\n\
             git add --sparse other/file; rm -r other",
        );

        let task = fixture.run().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "a change of other/file is staged but not committed";
        assert!(task.reason.contains(says), "{}", task.reason);
        let error = fixture.drop_task(&task).await.unwrap_err();
        assert!(error.contains(says), "{error}");
        let error = fixture.clean(&task).await.unwrap_err();
        assert!(error.contains("\nM  other/file\na change of "), "{error}");
        assert!(error.contains(says), "{error}");

        // As the error says.
        git(&task.worktree, &["commit", "--quiet", "--message", "mine"]);
        assert_eq!(fixture.drop_task(&task).await, Ok(None));
        assert_eq!(fixture.committed(&task, "other/file"), "mine");
    }
}

/// Git refuses to stage it.
#[tokio::test]
async fn a_new_file_outside_the_patterns_keeps_the_worktree() {
    for mode in MODES {
        let fixture = Fixture::sparse(mode, &["true"]);
        fixture.agent_does("mkdir other; echo mine > other/new");

        let task = fixture.run().await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert!(task.reason.contains("other/new"), "{}", task.reason);
        for error in [
            fixture.clean(&task).await.unwrap_err(),
            fixture.drop_task(&task).await.unwrap_err(),
        ] {
            assert!(error.contains("other/new"), "{error}");
        }
        assert!(task.worktree.join("other/new").exists());
    }
}

/// With fewer files in the worktree, a test that fails would not run.
#[tokio::test]
async fn patterns_that_the_agent_changed_need_a_person_and_do_not_stop_the_project() {
    for mode in MODES {
        let fixture = Fixture::sparse(mode, &["test ! -e app/more || false"]);
        // Git has no command that changes only the patterns in this way.
        fixture.agent_does(
            "echo changed > app/code\n\
             patterns=\"$(git rev-parse --git-path info/sparse-checkout)\"\n\
             printf '%s\\n' '/*' '!/other/' '!/app/more' > \"$patterns\"\n\
             git sparse-checkout reapply",
        );
        let task = fixture.run().await;
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let says = "refs or Git settings outside the task branch changed while the task ran: ";
        assert!(task.reason.starts_with(says), "{}", task.reason);
        assert!(
            task.reason.contains("info/sparse-checkout"),
            "{}",
            task.reason
        );
        assert!(task.worktree.join("app/code").exists());

        // The patterns stay, so a person has to look also if the gates pass now.
        fixture.agent_does("echo changed again > app/code");
        let task = fixture.retry(task.id).await;
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        assert!(
            task.reason.contains("info/sparse-checkout"),
            "{}",
            task.reason
        );
        assert_eq!(fixture.committed(&task, "app/more"), "base");

        // Only this worktree has them, so the next task runs, and fails.
        let next = fixture.run().await;
        assert_eq!(next.state, TaskState::Failed, "{}", next.reason);
    }
}

#[tokio::test]
async fn patterns_that_a_check_changed_end_the_checks() {
    // The last one leaves no trace.
    let narrower = "git sparse-checkout set --no-cone '/*' '!/other/' '!/app/more'";
    let wider = "git sparse-checkout add other";
    for (mode, change) in [(MODES[1], narrower), (MODES[0], wider), (MODES[1], wider)] {
        for checks in [&[change, "touch ../ran"][..], &[change]] {
            let fixture = Fixture::sparse(mode, checks);

            let task = fixture.run().await;

            assert_eq!(task.state, TaskState::Error, "{}", task.reason);
            assert!(
                task.reason.contains("info/sparse-checkout"),
                "{}",
                task.reason
            );
            assert!(!task.worktree.join("../ran").exists());
        }
    }
}
