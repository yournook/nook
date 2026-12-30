//! The environment that agents and checks run with (#17).
//!
//! These tests need no task, so they start a check without the check runner
//! (`nook_core::run::check`), but give it its environment as that runner does, with
//! [`Environment::apply`]. They start an agent the same way. Both runners have
//! tests of their own, in `check.rs` and `agent.rs`. The first two tests run
//! this very test binary again as the daemon, as `daemon_shutdown.rs` does, so
//! that the daemon starts with a `PATH` and a `SHELL` of the test's choosing.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::File;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::time::{Duration, Instant};

use nook_core::records::config::{self, ConfigFile, Settings};
use nook_core::records::task::TaskId;
use nook_core::repository::project::ProjectName;
use nook_core::service::daemon::Daemon;
use nook_core::system::environment::{CheckVariables, Environment, TASK_VARIABLES, TaskVariables};
use nook_core::system::paths::NookDir;
use nook_test_support::{
    FakeAgent, Step, TempHome, live_processes_in_group, run_until_stopped, wait_until,
    write_executable,
};
use tokio::process::Command;

const FIXTURE: &str = "environment::daemon_fixture";
const OUT_VAR: &str = "NOOK_ENV_FIXTURE_OUT";
const TASK_VAR: &str = "NOOK_ENV_FIXTURE_TASK";
const DEADLINE: Duration = Duration::from_secs(30);

/// A stand-in login shell: started as `shell -l -c command`, it exports the
/// profile's variables and runs the command with what it inherited.
const PROFILE: &str = "#!/bin/sh\n\
    echo 'Welcome from the profile'\n\
    export NOOK_TEST_PROFILE=loaded\n\
    export SHARED=from-profile\n\
    exec /bin/sh -c \"$3\"\n";

fn stand_in_shell(dir: &Path, script: &str) -> PathBuf {
    let path = dir.join("login-shell");
    write_executable(&path, script);
    path
}

/// The daemon side. It does nothing unless a test starts it with
/// `NOOK_ENV_FIXTURE_OUT`, which is why it is ignored. It starts a daemon in
/// `$HOME/.nook`, runs `env | sort` as a check of task `NOOK_ENV_FIXTURE_TASK`
/// in `$HOME/worktree`, and writes the output, or the error of starting the
/// daemon, to the file `NOOK_ENV_FIXTURE_OUT`.
#[test]
#[ignore = "runs only as the daemon process of the tests in this file"]
fn daemon_fixture() {
    let Some(out) = std::env::var_os(OUT_VAR) else {
        return;
    };
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
    let task: u64 = std::env::var(TASK_VAR)
        .expect("the task ID is set")
        .parse()
        .expect("the task ID is a number");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime should start");
    runtime.block_on(async {
        let daemon = match Daemon::start(&NookDir::new(home.join(".nook"))).await {
            Ok(daemon) => daemon,
            Err(error) => {
                std::fs::write(&out, format!("error: {error}")).expect("out should be written");
                return;
            }
        };
        let worktree = home.join("worktree");
        let project: ProjectName = "demo".parse().unwrap();
        let mut check = Command::new("/bin/sh");
        check
            .args(["-c", "env | sort"])
            .current_dir(&worktree)
            .stdout(File::create(&out).expect("out should be created"));
        daemon.environment().apply(
            &mut check,
            &TaskVariables {
                id: TaskId::new(task),
                worktree: &worktree,
                project: &project,
                branch: &format!("nook/{task}"),
                check: None,
            },
        );
        let status = daemon
            .supervisor()
            .spawn(check, None)
            .expect("the check should start")
            .wait()
            .await
            .expect("the check should be waited for");
        assert!(status.success(), "{status}");
    });
}

/// Runs the fixture as a daemon started with `path` and `shell`, and returns
/// what it wrote.
fn run_daemon(home: &TempHome, path: &str, shell: &Path, task: u64) -> String {
    let out = home.path().join(format!("out-{task}"));
    let status = StdCommand::new(std::env::current_exe().expect("the test binary has a path"))
        .args([FIXTURE, "--exact", "--ignored", "--test-threads=1"])
        .env_clear()
        .env("PATH", path)
        .env("SHELL", shell)
        .env("HOME", home.path())
        .env(OUT_VAR, &out)
        .env(TASK_VAR, task.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .expect("the fixture should run");
    assert!(status.success(), "the fixture failed: {status}");
    std::fs::read_to_string(&out).expect("the fixture should write its output")
}

fn without_task_variables(env: &str) -> Vec<&str> {
    env.lines()
        .filter(|line| {
            !TASK_VARIABLES
                .iter()
                .any(|name| line.starts_with(&format!("{name}=")))
        })
        .collect()
}

#[test]
fn a_check_sees_the_same_environment_whatever_path_started_the_daemon() {
    let home = TempHome::new();
    std::fs::create_dir(home.path().join("worktree")).unwrap();
    let shell = stand_in_shell(home.path(), PROFILE);

    let first = run_daemon(&home, "/usr/bin:/bin", &shell, 1);
    let second = run_daemon(
        &home,
        "/opt/first/bin:/usr/local/bin:/usr/bin:/bin",
        &shell,
        2,
    );

    assert!(first.contains("NOOK_TEST_PROFILE=loaded\n"), "{first}");
    assert!(!first.contains("Welcome"), "{first}");
    assert!(first.contains("NOOK_TASK_ID=1\n"), "{first}");
    assert!(second.contains("NOOK_TASK_ID=2\n"), "{second}");
    assert!(!second.contains("/opt/first/bin"), "{second}");
    assert_eq!(
        without_task_variables(&first),
        without_task_variables(&second)
    );
}

#[test]
fn a_daemon_whose_login_shell_fails_does_not_start() {
    let home = TempHome::new();
    std::fs::create_dir(home.path().join("worktree")).unwrap();
    let shell = stand_in_shell(
        home.path(),
        "#!/bin/sh\necho 'profile is broken' >&2\nexit 3\n",
    );

    let out = run_daemon(&home, "/usr/bin:/bin", &shell, 1);

    assert!(out.starts_with("error: "), "{out}");
    assert!(out.contains(&shell.display().to_string()), "{out}");
    assert!(out.contains("exited with code 3"), "{out}");
    assert!(out.contains("profile is broken"), "{out}");
}

async fn output_of(environment: &Environment, task: &TaskVariables<'_>, script: &str) -> String {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]).current_dir(task.worktree);
    environment.apply(&mut command, task);
    let output = command.output().await.expect("the command should run");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).expect("the output is UTF-8")
}

#[tokio::test]
async fn an_env_override_wins_over_the_login_shell() {
    let home = TempHome::new();
    let shell = stand_in_shell(home.path(), PROFILE);
    let settings =
        Settings::parse(ConfigFile::Project, "[env]\nSHARED = \"from-config\"\n").unwrap();
    let config = config::merge(Settings::default(), settings);
    let login = Environment::from_shell(&shell, DEADLINE).await.unwrap();
    let project: ProjectName = "demo".parse().unwrap();
    let task = TaskVariables {
        id: TaskId::new(1),
        worktree: home.path(),
        project: &project,
        branch: "nook/1",
        check: None,
    };

    let from_login = output_of(&login, &task, r#"printf %s "$SHARED""#).await;
    let overridden = login.with_overrides(&config.env);
    let from_config = output_of(&overridden, &task, r#"printf %s "$SHARED""#).await;

    assert_eq!(from_login, "from-profile");
    assert_eq!(from_config, "from-config");
}

#[tokio::test]
async fn a_value_can_have_the_number_and_the_project_of_the_task_and_nothing_else() {
    let home = TempHome::new();
    let value = "nook-$NOOK_TASK_ID-$NOOK_PROJECT $NOOK_BRANCH $HOME";
    let other = OsString::from_vec(b"\xff$NOOK_TASK_ID".to_vec());
    let environment: Environment = [
        ("PATH", OsString::from("/usr/bin:/bin")),
        ("DATABASE", value.into()),
        ("NO_TEXT", other),
    ]
    .into_iter()
    .collect();
    let project: ProjectName = "demo".parse().unwrap();
    for (id, expected) in [
        (1, "nook-1-demo $NOOK_BRANCH $HOME"),
        (12, "nook-12-demo $NOOK_BRANCH $HOME"),
        // No task has this number. It is that of a trial.
        (0, "nook-0-demo $NOOK_BRANCH $HOME"),
    ] {
        let task = TaskVariables {
            id: TaskId::new(id),
            worktree: home.path(),
            project: &project,
            branch: "nook/1",
            check: None,
        };
        let database = output_of(&environment, &task, r#"printf %s "$DATABASE""#).await;
        assert_eq!(database, expected);
        let script = r#"printf %s "$NO_TEXT" | tail -c 13"#;
        let no_text = output_of(&environment, &task, script).await;
        assert_eq!(no_text, "$NOOK_TASK_ID");
    }
}

#[tokio::test]
async fn checks_and_agents_see_the_task_variables_and_only_checks_their_own() {
    let home = TempHome::new();
    let worktree = home.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let shell = stand_in_shell(home.path(), PROFILE);
    // A daemon that a check of another nook started can inherit these.
    let stale = ["NOOK_DIFF", "NOOK_CHECK_DIR", "NOOK_STOPPED_CHECK_DIR"]
        .map(|name| (name.to_owned(), "/stale".to_owned()))
        .into();
    let environment = Environment::from_shell(&shell, DEADLINE)
        .await
        .unwrap()
        .with_overrides(&stale);
    let project: ProjectName = "demo".parse().unwrap();
    let diff = home.path().join("42.diff");
    let dir = home.path().join("run-2/check-1.files");
    let stopped = home.path().join("check-1.files");
    let task = TaskVariables {
        id: TaskId::new(42),
        worktree: &worktree,
        project: &project,
        branch: "feature/login",
        check: None,
    };
    let check_variables = CheckVariables {
        diff: &diff,
        dir: &dir,
        stopped: None,
    };
    let for_check = TaskVariables {
        check: Some(check_variables),
        ..task
    };
    let going_on = TaskVariables {
        check: Some(CheckVariables {
            stopped: Some(&stopped),
            ..check_variables
        }),
        ..task
    };
    let mut expected: BTreeMap<String, String> = [
        ("NOOK_TASK_ID", "42".to_owned()),
        ("NOOK_WORKTREE", worktree.display().to_string()),
        ("NOOK_PROJECT", "demo".to_owned()),
        ("NOOK_BRANCH", "feature/login".to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    let task_variables = |env: BTreeMap<String, String>| -> BTreeMap<String, String> {
        env.into_iter()
            .filter(|(name, _)| TASK_VARIABLES.contains(&name.as_str()))
            .collect()
    };

    let env_of = async |variables| -> BTreeMap<String, String> {
        output_of(&environment, variables, "env")
            .await
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    };
    let check = env_of(&for_check).await;
    let goes_on = env_of(&going_on).await;
    let agent = FakeAgent::new().step(Step::RecordEnv).write_to(home.path());
    let mut command = Command::new(agent.path());
    command.current_dir(&worktree);
    environment.apply(&mut command, &task);
    let status = command.status().await.expect("the agent should run");
    assert!(status.success(), "{status}");

    assert_eq!(task_variables(agent.env()), expected);
    expected.insert("NOOK_DIFF".to_owned(), diff.display().to_string());
    expected.insert("NOOK_CHECK_DIR".to_owned(), dir.display().to_string());
    assert_eq!(task_variables(check), expected);
    let stopped = stopped.display().to_string();
    expected.insert("NOOK_STOPPED_CHECK_DIR".to_owned(), stopped);
    assert_eq!(task_variables(goes_on), expected);
}

/// The clock stands still until the script runs, so the time that the script
/// takes to start does not count.
#[tokio::test(start_paused = true)]
async fn a_login_shell_that_hangs_is_stopped_after_the_timeout() {
    let home = TempHome::new();
    let pid_file = home.path().join("pid");
    let shell = stand_in_shell(
        home.path(),
        &format!(
            "#!/bin/sh\necho $$ > '{}'\n{}\n",
            pid_file.display(),
            run_until_stopped()
        ),
    );
    let timeout = Duration::from_secs(2);

    // A paused clock does not move while a blocking task runs.
    let started = tokio::task::spawn_blocking(move || {
        wait_until(DEADLINE, || {
            std::fs::read_to_string(&pid_file)
                .map_err(|error| error.to_string())?
                .trim()
                .parse::<u32>()
                .map_err(|error| error.to_string())
        })
    });
    let start = Instant::now();
    let (result, pgid) = tokio::join!(Environment::from_shell(&shell, timeout), async {
        let pgid = started.await.unwrap();
        tokio::time::advance(timeout).await;
        tokio::time::resume();
        pgid
    });
    let error = result.unwrap_err();

    assert!(start.elapsed() < 2 * DEADLINE);
    let message = error.to_string();
    assert!(
        message.starts_with("could not load the environment from the login shell ")
            && message.contains(": it did not finish within 2s; "),
        "{message}"
    );
    wait_until(DEADLINE, || {
        match live_processes_in_group(pgid).as_slice() {
            [] => Ok(()),
            left => Err(format!("still alive: {left:?}")),
        }
    });
}
