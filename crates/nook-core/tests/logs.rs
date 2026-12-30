//! The log files of whole tasks (#22), run by the scheduler with shell commands
//! as setup, agent, and checks.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskState};
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree;
use nook_core::service::scheduler::{NewTask, Scheduler, Work};
use nook_core::system::environment::Environment;
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_test_support::{TempHome, TestRepo, wait_while_larger, waiter};

const LONG: Duration = Duration::from_secs(60);

/// A task that has ended, and where its logs are.
struct Ended {
    home: TempHome,
    repo: TestRepo,
    store: EventStore,
    task: Task,
    lock: PathBuf,
    logs: PathBuf,
}

/// Runs a task to its end. The commands find `files` in `$FILES`.
async fn run_task(files: &[(&str, &[u8])], setup: &str, agent: &str, checks: [&str; 2]) -> Ended {
    let home = TempHome::new();
    let files_dir = home.path().join("files");
    fs::create_dir(&files_dir).unwrap();
    for (name, bytes) in files {
        fs::write(files_dir.join(name), bytes).unwrap();
    }
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    // The agent changes a file, because the task would need review otherwise.
    // Neither check name can be used as a file name as it is.
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"-c\", 'echo x > added; {agent}']\n\
         [worktree]\nsetup = '{setup}'\n\
         [[gate]]\nname = \"../unit tests\"\ncommand = '''{}'''\n\
         [[gate]]\nname = \"lint/all\"\ncommand = '''{}'''\n",
        checks[0], checks[1]
    ));
    repo.commit("initial commit");
    let nook = NookDir::new(home.nook_dir());
    let project: ProjectName = "app".parse().unwrap();
    home.register_project("app", repo.path());
    let environment: Environment = [
        ("PATH", "/usr/bin:/bin"),
        ("FILES", files_dir.to_str().unwrap()),
    ]
    .into_iter()
    .collect();
    let scheduler = Scheduler::new(
        nook.clone(),
        Arc::new(Supervisor::with_program(waiter())),
        environment,
    );
    let store = EventStore::create(&nook, &project).unwrap();

    let id = scheduler
        .request(NewTask::new(
            project.clone(),
            Work::Prompt("a prompt".to_owned()),
        ))
        .await
        .unwrap()
        .id;
    let ended = async {
        loop {
            let task = store.task(id).unwrap();
            if matches!(
                task.state,
                TaskState::Passed | TaskState::Failed | TaskState::Error
            ) {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let task = tokio::time::timeout(LONG, ended)
        .await
        .expect("the task should end");
    Ended {
        lock: nook.project_lock(&project),
        logs: nook.task_logs(&project, id),
        home,
        repo,
        store,
        task,
    }
}

/// Every file in `dir` with its contents, without the directories for what the
/// checks write.
fn read_all(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| {
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect()
}

fn expected(logs: &[(&str, &str)]) -> BTreeMap<String, Vec<u8>> {
    logs.iter()
        .map(|&(name, text)| (name.to_owned(), text.as_bytes().to_vec()))
        .collect()
}

/// A task whose processes each print their name to both streams.
async fn run_printing_task(agent_exit: i32, first_check_exit: i32) -> Ended {
    run_task(
        &[],
        "echo setup; echo setup err >&2",
        &format!("echo agent; echo agent err >&2; exit {agent_exit}"),
        [
            &format!("echo first; echo first err >&2; exit {first_check_exit}"),
            "echo second; echo second err >&2",
        ],
    )
    .await
}

const ALL_LOGS: [(&str, &str); 8] = [
    ("setup.stdout", "setup\n"),
    ("setup.stderr", "setup err\n"),
    ("agent.stdout", "agent\n"),
    ("agent.stderr", "agent err\n"),
    ("check-1.stdout", "first\n"),
    ("check-1.stderr", "first err\n"),
    ("check-2.stdout", "second\n"),
    ("check-2.stderr", "second err\n"),
];

#[tokio::test]
async fn each_log_has_exactly_the_bytes_that_were_written() {
    let names = ALL_LOGS.map(|(name, _)| name);
    // 1 MiB of every byte value, starting at a different one in each file.
    let contents: Vec<Vec<u8>> = (0..names.len())
        .map(|first| (0..=u8::MAX).cycle().skip(first).take(1 << 20).collect())
        .collect();
    let files: Vec<(&str, &[u8])> = names
        .into_iter()
        .zip(contents.iter().map(Vec::as_slice))
        .collect();
    let print =
        |name: &str| format!("cat \"$FILES/{name}.stdout\"; cat \"$FILES/{name}.stderr\" >&2");
    // Setup does not get the environment of the project.
    let setup = print("setup").replace("$FILES", "../../../../files");

    let ended = run_task(
        &files,
        &setup,
        &print("agent"),
        [&print("check-1"), &print("check-2")],
    )
    .await;

    assert_eq!(ended.task.state, TaskState::Passed, "{}", ended.task.reason);
    let logs = read_all(&ended.logs);
    assert_eq!(logs.len(), files.len(), "{:?}", logs.keys());
    for (name, bytes) in files {
        // Not `assert_eq`, which would print both contents.
        assert!(logs[name] == bytes, "{name} differs");
    }
}

#[tokio::test]
async fn a_passed_a_failed_and_an_error_task_have_their_logs() {
    let passed = run_printing_task(0, 0).await;
    assert_eq!(passed.task.state, TaskState::Passed);
    assert_eq!(read_all(&passed.logs), expected(&ALL_LOGS));

    let failed = run_printing_task(0, 1).await;
    assert_eq!(failed.task.state, TaskState::Failed);
    assert_eq!(read_all(&failed.logs), expected(&ALL_LOGS));

    // The checks of a task whose agent failed do not run.
    let error = run_printing_task(1, 0).await;
    assert_eq!(error.task.state, TaskState::Error);
    assert_eq!(read_all(&error.logs), expected(&ALL_LOGS[..4]));
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Other users cannot reach the daemon or its data."
#[tokio::test]
async fn only_the_owner_can_access_the_logs() {
    let ended = run_printing_task(0, 0).await;

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&ended.logs), 0o700);
    for (name, _) in ALL_LOGS {
        assert_eq!(mode(&ended.logs.join(name)), 0o600, "{name}");
    }
}

#[tokio::test]
async fn cleaning_a_task_keeps_its_logs() {
    let mut ended = run_printing_task(0, 1).await;

    let cleaned = worktree::clean(
        &mut ended.store,
        &ended.lock,
        ended.repo.path(),
        ended.home.path().join("index"),
        ended.task.id,
        "main",
        None,
    )
    .unwrap();

    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert!(!ended.task.worktree.exists());
    assert_eq!(read_all(&ended.logs), expected(&ALL_LOGS));
    drop(ended.home);
}

/// The most that Nook stores of one stream.
const LIMIT: usize = 64 * 1024 * 1024;
const CUT: &str = "\n[nook: output over the limit of 64 MiB was cut off here]\n";

#[tokio::test]
async fn output_over_the_limit_is_cut_visibly_and_the_exit_code_decides() {
    for (exit, state) in [(0, TaskState::Passed), (1, TaskState::Failed)] {
        let print = format!("echo begin; yes | head -c {}; echo end", LIMIT * 3 / 2);
        let check = format!("{print}; {{ {print}; }} >&2; exit {exit}");

        let ended = run_task(&[], "true", "true", [&check, "echo next"]).await;

        assert_eq!(ended.task.state, state, "{}", ended.task.reason);
        let logs = read_all(&ended.logs);
        let mut expected = format!("begin\n{}", "y\n".repeat(LIMIT / 2));
        expected.truncate(LIMIT - CUT.len());
        expected.push_str(CUT);
        for name in ["check-1.stdout", "check-1.stderr"] {
            // Not `assert_eq`, which would print both contents.
            assert!(logs[name] == expected.as_bytes(), "{name} differs");
        }
        assert_eq!(logs["check-2.stdout"], b"next\n");
    }
}

#[tokio::test]
async fn output_of_exactly_the_limit_is_not_cut() {
    let check = format!("yes | head -c {LIMIT}");

    let ended = run_task(&[], "true", "true", [&check, "true"]).await;

    let logs = read_all(&ended.logs);
    let expected = "y\n".repeat(LIMIT / 2);
    assert!(
        logs["check-1.stdout"] == expected.as_bytes(),
        "check-1.stdout differs"
    );
}

/// The file is trimmed while the process runs, not only at its end: the check
/// passes only if it sees its own log shrink.
#[tokio::test]
async fn a_process_that_still_runs_cannot_fill_the_disk() {
    let log = "$FILES/../.nook/projects/app/logs/1/check-1.stdout";
    let waits = wait_while_larger(&format!("\"{log}\""), LIMIT as u64);
    let check = format!("yes | head -c {}; {waits}", LIMIT * 3 / 2);

    let ended = run_task(&[], "true", "true", [&check, "true"]).await;

    assert_eq!(ended.task.state, TaskState::Passed, "{}", ended.task.reason);
}
