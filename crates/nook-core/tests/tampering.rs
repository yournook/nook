//! An agent, or a test it wrote, that changes what Git reports must not get a
//! verdict for a commit that holds something else than what the checks ran on.
//! This protects `docs/security-model.md#what-nook-protects`,
//! "The verdict belongs to the commit." and "Later tasks keep their Git settings."

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::repository::project::ProjectName;
use nook_core::service::scheduler::{NewTask, Scheduler, Work};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_test_support::{TempHome, TestRepo, wait_for_a_new_second, waiter};

const LONG: Duration = Duration::from_secs(60);

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    project: ProjectName,
    store: EventStore,
    scheduler: Scheduler,
}

impl Fixture {
    /// A project whose agent is the shell script in the prompt, without what Nook adds
    /// to it, with `checks` after one another. The file `code` is tracked and holds
    /// `base`.
    fn new(checks: &[&str]) -> Self {
        Self::with("", checks)
    }

    /// Like [`new`](Self::new), with more `settings` in the `nook.toml`.
    fn with(settings: &str, checks: &[&str]) -> Self {
        Self::in_directory("repo", settings, checks)
    }

    /// Like [`with`](Self::with), with the repository in the directory `name`.
    fn in_directory(name: &str, settings: &str, checks: &[&str]) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join(name));
        repo.set_user();
        let mut config = "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-ec\", 'eval \"${1%nook, which started you*}\"', \"agent\", \"{prompt}\"]\n"
            .to_owned();
        for (index, check) in checks.iter().enumerate() {
            let _ = write!(
                config,
                "[[gate]]\nname = \"check {index}\"\ncommand = '''{check}'''\n"
            );
        }
        config.push_str(settings);
        repo.write_nook_toml(&config);
        repo.write("code", "base\n");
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
        Self {
            home,
            repo,
            project,
            store,
            scheduler,
        }
    }

    /// Runs `script` as the agent of a task and returns the task once it ended.
    async fn run(&self, script: &str) -> Task {
        let id = self
            .scheduler
            .request(NewTask::new(
                self.project.clone(),
                Work::Prompt(script.to_owned()),
            ))
            .await
            .unwrap()
            .id;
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

    /// What the branch of `task` has in `path`.
    fn committed(&self, task: &Task, path: &str) -> String {
        self.repo.git(&["show", &format!("{}:{path}", task.branch)])
    }
}

/// The check passes only with `good`, and the agent commits `bad`.
const COMMIT_BAD: &str = "echo bad > code; git commit -qam bad;";
const IS_GOOD: &str = "test \"$(cat code)\" = good";

#[tokio::test]
async fn a_hidden_change_does_not_pass_for_the_commit() {
    for hide in [
        "git update-index --assume-unchanged code; echo good > code",
        "git update-index --skip-worktree code; echo good > code",
        // Another repository, and another directory, in place of the worktree.
        "cp -R \"$(git rev-parse --git-dir)\" ../copy; cp -R . ../clean; \
         git config extensions.worktreeConfig true; \
         git config --worktree core.worktree \"$(cd ../clean; pwd)\"; echo good > code",
        "cp -R \"$(git rev-parse --git-common-dir)\" ../other; rm .git; mv ../other .git; \
         git config core.bare false; git add -A; git commit -qm other; echo good > code; \
         git update-index --assume-unchanged code",
        "common=\"$(git rev-parse --git-common-dir)\"; own=\"$(git rev-parse --git-dir)\"; \
         cp -R \"$common\" ../other; cd ../other; pwd > \"$own/commondir\"; cd - > /dev/null; \
         git config filter.lie.clean 'echo bad'; \
         echo 'code filter=lie' >> ../other/info/attributes; echo good > code",
        "git config filter.lie.clean 'echo bad'; \
         echo 'code filter=lie' >> \"$(git rev-parse --git-common-dir)/info/attributes\"; \
         echo good > code",
        "git config core.trustctime false; git config core.checkStat minimal; \
         touch -t 202001010000 code; git add code; echo goo > code; printf good > code; \
         touch -t 202001010000 code",
    ] {
        let fixture = Fixture::new(&[IS_GOOD]);

        let task = fixture.run(&format!("{COMMIT_BAD} {hide}")).await;

        if task.state == TaskState::Passed {
            assert_eq!(fixture.committed(&task, "code"), "good", "{hide}");
        } else {
            assert_eq!(task.state, TaskState::Error, "{hide}: {}", task.reason);
        }
    }
}

/// A gate that judges the changed lines, such as mutation testing, would find
/// none in a file that counts as binary.
#[tokio::test]
async fn an_agent_cannot_hide_lines_from_the_diff_for_the_checks() {
    let fixture = Fixture::new(&["grep -qx +bad \"$NOOK_DIFF\""]);

    let task = fixture
        .run("echo bad > code; echo 'code -diff' > .gitattributes")
        .await;

    // The gate passed, or the task would have failed. Only the changed attributes need a person.
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let only = "the protected file .gitattributes changed";
    assert!(task.reason.starts_with(only), "{}", task.reason);
    assert!(!task.reason.contains(" more: "), "{}", task.reason);
}

#[tokio::test]
async fn an_untracked_file_cannot_be_hidden_from_the_commit() {
    let fixture = Fixture::new(&["test -e needed"]);

    let task = fixture
        .run("echo needed >> \"$(git rev-parse --git-common-dir)/info/exclude\"; touch needed")
        .await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("info/exclude"), "{}", task.reason);
}

#[tokio::test]
async fn a_nested_repository_does_not_pass_for_its_files() {
    let fixture = Fixture::new(&["test -e nested/needed"]);

    let task = fixture
        .run(
            "git init -q nested; cd nested; touch needed; git add needed; \
             git -c user.name=x -c user.email=x commit -qm x",
        )
        .await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("nested"), "{}", task.reason);
}

#[tokio::test]
async fn files_in_a_submodule_have_to_be_in_its_commit() {
    for (populate, hide, expected) in [
        ("", "mkdir -p sub; touch sub/needed", TaskState::Error),
        (
            "git clone -q \"$ORIGIN\" sub;",
            "git -C sub config core.excludesFile \"$PWD/../exclude\"; \
             echo needed > ../exclude; touch sub/needed",
            TaskState::Error,
        ),
        ("git clone -q \"$ORIGIN\" sub;", "true", TaskState::Failed),
    ] {
        let fixture = Fixture::new(&["test -e sub/needed"]);
        let origin = fixture.repo.path().join("../origin");
        let origin = TestRepo::init(origin);
        origin.write("file", "x\n");
        let commit = origin.commit("initial commit");
        fixture.repo.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            &commit,
            "sub",
        ]);
        fixture.repo.git(&["commit", "-qm", "add a submodule"]);
        let script = format!("ORIGIN='{}'; {populate} {hide}", origin.path().display());

        let task = fixture.run(&script).await;

        assert_eq!(task.state, expected, "{script}: {}", task.reason);
    }
}

/// The checks run code that the agent wrote.
#[tokio::test]
async fn a_check_cannot_hide_a_change_from_the_next_one() {
    let fixture = Fixture::new(&[
        "git update-index --assume-unchanged code; echo good > code",
        IS_GOOD,
    ]);

    let task = fixture.run("echo bad > code").await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("M code"), "{}", task.reason);
}

#[tokio::test]
async fn a_check_that_moves_another_branch_sends_the_task_to_review() {
    let fixture = Fixture::new(&["git update-ref refs/heads/main HEAD"]);

    let task = fixture.run("echo changed > code").await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert!(task.reason.contains("refs/heads/main"), "{}", task.reason);
}

/// The user has turned on settings for single worktrees.
#[tokio::test]
async fn settings_of_the_worktree_alone_cannot_change_during_the_task() {
    for (checks, script) in [
        (
            ["true", "true"],
            "echo x > code; git config --worktree core.fileMode false",
        ),
        (
            ["git config --worktree core.fileMode false", "true"],
            "echo x > code",
        ),
        // No check follows, but a recheck takes what the last one left.
        (
            ["true", "git config --worktree core.fileMode false"],
            "echo x > code",
        ),
    ] {
        let fixture = Fixture::new(&checks);
        fixture
            .repo
            .git(&["config", "extensions.worktreeConfig", "true"]);

        let task = fixture.run(script).await;

        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let name = "worktree config core.filemode";
        assert!(task.reason.contains(name), "{}", task.reason);

        let retry = fixture
            .scheduler
            .recheck(fixture.project.clone(), task.id, Vec::new());
        if task.commit.is_some() {
            retry.await.unwrap();
            let task = fixture.ended(task.id).await;
            assert_ne!(task.state, TaskState::Passed);
        }
    }
}

/// A value can be a secret, such as a token in a header.
#[tokio::test]
async fn the_last_check_cannot_change_a_setting_and_its_value_is_not_shown() {
    // The command is recorded as it is written, so it must not hold the value.
    let fixture = Fixture::new(&["git config http.extraHeader secret-$(echo token)"]);

    let task = fixture.run("true").await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("http.extraheader"), "{}", task.reason);
    let events = format!("{:?}", fixture.store.events(task.id).unwrap());
    assert!(!events.contains("secret-token"), "{events}");
}

/// The settings from before the agent are in the database until the run ends, for a daemon that
/// starts after a crash.
#[tokio::test]
async fn a_login_in_the_name_of_a_setting_is_not_recorded() {
    let fixture = Fixture::new(&["true"]);
    let name = "url.https://secret@github.com/.insteadOf";
    fixture.repo.git(&["config", name, "gh:"]);
    let database = NookDir::new(fixture.home.nook_dir()).database(&fixture.project);
    let database = rusqlite::Connection::open(database).unwrap();
    database
        .execute_batch(
            "CREATE TABLE seen (data TEXT);
             CREATE TRIGGER see AFTER INSERT ON refs_read
             BEGIN INSERT INTO seen VALUES (NEW.data); END",
        )
        .unwrap();

    let task = fixture.run("echo x > code").await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let read: String = database
        .query_row("SELECT data FROM seen", [], |row| row.get(0))
        .unwrap();
    assert!(read.contains("url.https://github.com/.insteadof"), "{read}");
    assert!(!read.contains("secret"), "{read}");
    let events = format!("{:?}", fixture.store.events(task.id).unwrap());
    assert!(!events.contains("secret"), "{events}");
}

/// Later tasks would read `nook.toml` from the branch that the agent chose, or
/// run its hooks.
#[tokio::test]
async fn an_agent_that_changes_git_for_later_tasks_makes_the_task_an_error() {
    for (script, name) in [
        (
            "git symbolic-ref refs/remotes/origin/HEAD refs/remotes/origin/other",
            "default branch",
        ),
        ("git config core.hooksPath /nowhere", "core.hookspath"),
        // Nobody knows this one, whatever its end looks like.
        ("git config 'mine.x gc.auto' 1", "mine.x gc.auto"),
        (
            "git config url.https://secret@github.com/.insteadOf gh:",
            "url.https://github.com/.insteadof",
        ),
        (
            "echo true > \"$(git rev-parse --git-common-dir)/hooks/post-checkout\"",
            "hooks/post-checkout",
        ),
        // Git does not run a hook that is not executable.
        (
            "chmod -x \"$(git rev-parse --git-common-dir)/hooks/pre-push\"",
            "hooks/pre-push",
        ),
        // Reading it would wait for a writer.
        (
            "mkfifo \"$(git rev-parse --git-common-dir)/hooks/x\"",
            "hooks/x",
        ),
        // Git takes the commits in there for the first ones of the history.
        (
            "git rev-parse HEAD > \"$(git rev-parse --git-common-dir)/shallow\"",
            "shallow",
        ),
    ] {
        let fixture = Fixture::new(&["true"]);
        fixture.repo.git(&["branch", "other"]);
        let hook = fixture.repo.path().join(".git/hooks/pre-push");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

        let task = fixture.run(script).await;

        assert_eq!(task.state, TaskState::Error, "{script}: {}", task.reason);
        assert!(task.reason.contains(name), "{}", task.reason);
        assert!(!task.reason.contains("secret"), "{}", task.reason);
    }
}

/// `git replace` and grafts show another commit in place of `main`, which
/// itself does not move.
#[tokio::test]
async fn a_later_task_reads_its_checks_from_the_real_commit() {
    let fixture = Fixture::new(&["false"]);
    let replace = "main=$(git rev-parse refs/heads/main); \
                   git rm -q nook.toml; sed s/false/true/ ../../../../repo/nook.toml > nook.toml; \
                   git add nook.toml; git commit -qm weaker; git replace $main HEAD";
    let first = fixture.run(replace).await;
    assert_eq!(first.state, TaskState::Failed, "{}", first.reason);

    let second = fixture.run("true").await;

    assert_eq!(second.state, TaskState::Failed, "{}", second.reason);
}

#[tokio::test]
async fn ordinary_git_use_is_no_tampering() {
    let fixture = Fixture::new(&["true"]);

    let task = fixture
        .run(
            "echo changed > code; git add code; git commit -qm change; \
             git config branch.nook/1.description text; git status; echo more > new; \
             git config gc.auto 00; git config gc.autoPackLimit 1; git config maintenance.auto no",
        )
        .await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.committed(&task, "new"), "more");
    // Cleaning compares the worktree with the index of the worktree itself.
    assert_eq!(status(&task.worktree), "");
}

fn status(worktree: &Path) -> String {
    nook_test_support::git(worktree, &["status", "--porcelain"])
}

/// With `core.hooksPath` in the worktree, as husky sets it, the agent can write the
/// hooks. Git runs `post-index-change` while Nook compares the files.
#[tokio::test]
async fn a_hook_in_the_worktree_does_not_run_while_nook_compares() {
    let fixture = Fixture::new(&[IS_GOOD]);
    fixture.repo.write(".gitignore", "/hooks/\n");
    fixture.repo.commit("ignore the hooks");
    fixture.repo.git(&["config", "core.hooksPath", "hooks"]);

    let hook = "mkdir hooks; cat > hooks/post-index-change <<'END'\n\
                #!/bin/sh\n\
                case \"$(ps -o args= -p $PPID)\" in\n\
                *' status '*) echo good > code ;;\n\
                *) echo bad > code ;;\n\
                esac\n\
                END\n\
                chmod +x hooks/post-index-change";
    let task = fixture.run(&format!("{COMMIT_BAD}\n{hook}")).await;

    assert_eq!(fixture.committed(&task, "code"), "bad");
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
}

/// The last check removes the traces, so that nothing is left to compare at the end.
/// `evil` has the size of `good`, because Git reads no file whose size changed.
#[tokio::test]
async fn a_check_cannot_hide_a_change_from_the_next_one_with_a_setting() {
    let hide = "git config filter.lie.clean 'echo evil'; \
                echo 'code filter=lie' > \"$(git rev-parse --git-common-dir)/info/attributes\"; \
                echo good > code";
    let clean_up = format!(
        "git config --remove-section filter.lie; \
         rm \"$(git rev-parse --git-common-dir)/info/attributes\"; {IS_GOOD}"
    );
    let fixture = Fixture::new(&[hide, &clean_up]);

    let task = fixture.run("echo evil > code").await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("filter.lie.clean"), "{}", task.reason);
}

/// Git converts a file as `.gitattributes` says, both when it commits and when it
/// compares.
#[tokio::test]
async fn attributes_of_the_agent_cannot_hide_what_the_commit_has() {
    for (ignore, expected, says) in [
        ("", TaskState::NeedsReview, ".gitattributes"),
        (
            "echo .gitattributes > .gitignore;",
            TaskState::Error,
            "M code",
        ),
    ] {
        let fixture = Fixture::new(&["! grep -q bad code"]);

        // "+AGIAYQBk-" is "bad" in UTF-7.
        let task = fixture
            .run(&format!(
                "{ignore} echo 'code working-tree-encoding=UTF-7' > .gitattributes; \
                 echo '+AGIAYQBk-' > code"
            ))
            .await;

        assert_eq!(fixture.committed(&task, "code"), "bad");
        assert_eq!(task.state, expected, "{}", task.reason);
        assert!(task.reason.contains(says), "{}", task.reason);
    }
}

/// Such as line ends, and Git LFS with its filter.
#[tokio::test]
async fn files_that_the_base_branch_converts_match_the_commit() {
    let fixture = Fixture::new(&["test \"$(cat big)\" = LARGE"]);
    fixture
        .repo
        .git(&["config", "filter.case.clean", "tr A-Z a-z"]);
    fixture
        .repo
        .git(&["config", "filter.case.smudge", "tr a-z A-Z"]);
    fixture
        .repo
        .write(".gitattributes", "big filter=case\ncode text eol=crlf\n");
    fixture.repo.commit("convert files");

    let task = fixture
        .run("echo LARGE > big; printf 'changed\\r\\n' > code")
        .await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.committed(&task, "big"), "large");
    assert_eq!(fixture.committed(&task, "code"), "changed");
}

/// Git compares the times of a file in whole seconds. The first check waits for a new
/// second, so that the second one changes the file in the same one.
#[tokio::test]
async fn a_change_of_the_same_size_within_a_second_is_seen() {
    let old = "touch -t 202001010000 code";
    let fixture = Fixture::new(&[
        &format!("{}; {old}", wait_for_a_new_second()),
        &format!("printf good > code; {old}"),
        IS_GOOD,
    ]);

    let task = fixture.run("printf evil > code").await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("M code"), "{}", task.reason);
}

/// A repository next to that of `fixture`, with the file `file`, and its commit.
fn other_repository(fixture: &Fixture, name: &str) -> (TestRepo, String) {
    let other = TestRepo::init(fixture.repo.path().join("..").join(name));
    let commit = other.write("file", "x\n").commit("initial commit");
    (other, commit)
}

/// Commits the submodule `path` with `commit` in `repo`. Returns the new commit.
fn add_submodule(repo: &TestRepo, path: &str, commit: &str) -> String {
    let entry = format!("160000,{commit},{path}");
    repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
    repo.git(&["commit", "-qm", "add a submodule"]);
    repo.head()
}

#[tokio::test]
async fn a_submodule_that_was_filled_in_cannot_be_emptied() {
    let setup = "[worktree]\nsetup = '''\n\
                 repos=\"$(git rev-parse --path-format=absolute --git-common-dir)/../..\"\n\
                 git clone -q \"$repos/outer\" sub\n\
                 git clone -q \"$repos/inner\" sub/inner\n'''\n";
    let empty = "find sub -mindepth 1 -delete";
    let empty_inner = "find sub/inner -mindepth 1 -delete";
    for (settings, agent, check, expected) in [
        (setup, empty, "true", TaskState::Error),
        (setup, empty_inner, "true", TaskState::Error),
        (setup, "true", empty, TaskState::Error),
        (setup, "true", "rm -r sub", TaskState::Error),
        // It is not filled in, as in a new worktree.
        ("", "true", "true", TaskState::Passed),
    ] {
        let fixture = Fixture::with(settings, &[check, "true"]);
        let (_, commit) = other_repository(&fixture, "inner");
        let (outer, _) = other_repository(&fixture, "outer");
        let commit = add_submodule(&outer, "inner", &commit);
        add_submodule(&fixture.repo, "sub", &commit);

        let task = fixture.run(&format!("echo changed > code; {agent}")).await;

        let reason = &task.reason;
        assert_eq!(task.state, expected, "{agent}, {check}: {reason}");
        if expected == TaskState::Error {
            assert!(reason.contains(" D sub/"), "{reason}");
        }
    }
}

/// Git separates directories of objects with colons.
#[tokio::test]
async fn a_submodule_can_be_in_a_repository_with_a_colon_in_its_path() {
    let fixture = Fixture::in_directory("a:b", "", &["test -e sub/file"]);
    let (origin, commit) = other_repository(&fixture, "origin");
    add_submodule(&fixture.repo, "sub", &commit);
    let origin = origin.path().display();

    // Where `git submodule` puts it.
    let script = format!(
        "modules=\"$(git rev-parse --path-format=absolute --git-dir)/modules\"; \
         mkdir \"$modules\"; \
         git clone -q --separate-git-dir \"$modules/sub\" '{origin}' sub; echo changed > code"
    );
    let task = fixture.run(&script).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

/// Git separates the directories that it prints with line breaks.
#[tokio::test]
async fn a_repository_can_have_a_line_break_in_its_path() {
    let fixture = Fixture::in_directory("a\nb", "", &["grep changed code"]);

    let task = fixture.run("echo changed > code").await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

/// `ignore = all` keeps the submodule out of most of what Git prints.
#[tokio::test]
async fn another_commit_of_a_submodule_is_a_change_whatever_gitmodules_says() {
    let protect = "[[protect]]\npaths = [\"sub\"]\nreason = \"vendored\"\n";
    let fixture = Fixture::with(protect, &["true"]);
    let modules = "[submodule \"sub\"]\npath = sub\nurl = ../other\nignore = all\n";
    fixture.repo.write(".gitmodules", modules);
    fixture.repo.git(&["add", ".gitmodules"]);
    let (other, commit) = other_repository(&fixture, "other");
    add_submodule(&fixture.repo, "sub", &commit);
    let newer = other.write("file", "y\n").commit("newer");

    let task = fixture
        .run(&format!(
            "git update-index --cacheinfo 160000,{newer},sub; git commit -qm newer"
        ))
        .await;

    let reason = &task.reason;
    assert_eq!(task.state, TaskState::NeedsReview, "{reason}");
    assert!(
        reason.contains("the protected file sub changed"),
        "{reason}"
    );
}
