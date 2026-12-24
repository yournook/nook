mod common;

use std::io::{BufRead as _, BufReader};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{KillOnDrop, with_small_files};
use nook_test_support::{
    AgentScript, Cli, FakeAgent, FakeCli, Step, TempHome, TestRepo, isolate_git,
    live_processes_in_group, wait_until,
};

const LONG: Duration = Duration::from_secs(30);

fn command(script: &AgentScript, cwd: &Path) -> Command {
    let mut command = Command::new(script.path());
    isolate_git(&mut command)
        .current_dir(cwd)
        .stdin(Stdio::null());
    command
}

fn run(script: &AgentScript, cwd: &Path, args: &[&str]) -> Output {
    command(script, cwd)
        .args(args)
        .output()
        .expect("agent should run")
}

/// A home with an empty repository and the agent's directory next to it.
fn setup() -> (TempHome, TestRepo, std::path::PathBuf) {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let agent_dir = home.path().join("agent");
    (home, repo, agent_dir)
}

#[test]
fn records_its_arguments_including_spaces_quotes_and_empty_ones() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new().step(Step::RecordArgs).write_to(&dir);
    let args = [
        "plain",
        "two words",
        "it's",
        "\"double\"",
        "",
        "$HOME `x`",
        "-n",
    ];

    let output = run(&script, repo.path(), &args);

    assert!(output.status.success());
    assert_eq!(script.args(), args);
}

#[test]
fn records_no_arguments_when_there_are_none() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new().step(Step::RecordArgs).write_to(&dir);
    run(&script, repo.path(), &[]);
    assert_eq!(script.args(), Vec::<String>::new());
}

#[test]
fn records_its_working_directory() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new().step(Step::RecordCwd).write_to(&dir);
    run(&script, repo.path(), &[]);
    assert_eq!(script.cwd(), repo.path());
}

#[test]
fn records_the_environment_it_was_given() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new().step(Step::RecordEnv).write_to(&dir);

    let output = command(&script, repo.path())
        .env("NOOK_TEST_VALUE", "a value with 'quotes' and spaces")
        .output()
        .unwrap();

    assert!(output.status.success());
    let env = script.env();
    assert_eq!(env["NOOK_TEST_VALUE"], "a value with 'quotes' and spaces");
    assert_eq!(env["GIT_AUTHOR_NAME"], "Nook Test");
}

#[test]
fn records_stay_outside_the_working_directory() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::RecordArgs)
        .step(Step::RecordCwd)
        .step(Step::RecordEnv)
        .commit("nothing else")
        .write_to(&dir);
    repo.write("README", "hi\n");

    run(&script, repo.path(), &[]);

    assert_eq!(repo.git(&["ls-files"]), "README");
}

#[test]
fn adds_edits_and_deletes_files() {
    let (_home, repo, dir) = setup();
    let tricky = "it's \"quoted\" $HOME `date` \\n\nsecond line\n";
    repo.write("edit.txt", "before\n")
        .write("gone.txt", "bye\n");
    let script = FakeAgent::new()
        .write("new/nested/file.txt", tricky)
        .write("edit.txt", "after\n")
        .step(Step::Delete {
            path: "gone.txt".to_owned(),
        })
        .write_to(&dir);

    let output = run(&script, repo.path(), &[]);

    assert!(output.status.success());
    let read = |path: &str| std::fs::read_to_string(repo.path().join(path)).unwrap();
    assert_eq!(read("new/nested/file.txt"), tricky);
    assert_eq!(read("edit.txt"), "after\n");
    assert!(!repo.path().join("gone.txt").exists());
}

#[test]
fn commits_what_it_changed() {
    let (_home, repo, dir) = setup();
    repo.write("README", "hi\n");
    let before = repo.commit("init");
    let script = FakeAgent::new()
        .write("feature.txt", "work\n")
        .commit("agent: add it's feature")
        .write_to(&dir);

    let output = run(&script, repo.path(), &[]);

    assert!(output.status.success(), "{output:?}");
    assert_ne!(repo.head(), before);
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]),
        "agent: add it's feature"
    );
    assert_eq!(repo.git(&["show", "HEAD:feature.txt"]), "work");
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
}

#[test]
fn runs_a_git_command() {
    let (_home, repo, dir) = setup();
    repo.write("README", "hi\n");
    repo.commit("init");
    let script = FakeAgent::new()
        .step(Step::Git(vec![
            "branch".to_owned(),
            "from-agent".to_owned(),
        ]))
        .write_to(&dir);

    let output = run(&script, repo.path(), &[]);

    assert!(output.status.success());
    assert_eq!(repo.git(&["branch", "--list", "from-agent"]), "from-agent");
}

#[test]
fn a_failing_git_command_fails_the_agent() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::Git(vec!["no-such-subcommand".to_owned()]))
        .write_to(&dir);
    assert!(!run(&script, repo.path(), &[]).status.success());
}

#[test]
fn prints_to_stdout_and_stderr_as_given() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::Stdout("out 'one'\nout two".to_owned()))
        .step(Step::Stderr("err \"one\"\n".to_owned()))
        .write_to(&dir);

    let output = run(&script, repo.path(), &[]);

    assert_eq!(output.stdout, b"out 'one'\nout two");
    assert_eq!(output.stderr, b"err \"one\"\n");
}

#[test]
fn exits_with_the_given_code() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::Stdout("before".to_owned()))
        .exit(7)
        .step(Step::Stdout("after".to_owned()))
        .write_to(&dir);

    let output = run(&script, repo.path(), &[]);

    assert_eq!(output.status.code(), Some(7));
    assert_eq!(output.stdout, b"before");
}

#[test]
fn exits_with_zero_when_it_has_no_exit_step() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new().write_to(&dir);
    assert_eq!(run(&script, repo.path(), &[]).status.code(), Some(0));
}

#[test]
fn sleeps_before_the_steps_after_it() {
    let (_home, repo, dir) = setup();
    let pause = Duration::from_millis(300);
    let script = FakeAgent::new()
        .step(Step::Sleep(pause))
        .exit(3)
        .write_to(&dir);

    let started = Instant::now();
    let output = run(&script, repo.path(), &[]);

    assert_eq!(output.status.code(), Some(3));
    assert!(started.elapsed() >= pause, "{:?}", started.elapsed());
}

#[test]
fn starts_a_background_child_that_outlives_the_agent() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::Background(vec![Step::WaitForFile(dir.join("gate"))]))
        .write_to(&dir);

    let mut child = command(&script, repo.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = KillOnDrop(child.id());
    assert!(child.wait().unwrap().success());

    let children = wait_until(LONG, || {
        let children = script.children();
        if children.is_empty() {
            Err("no child recorded")
        } else {
            Ok(children)
        }
    });
    assert_eq!(children.len(), 1);
    let alive = live_processes_in_group(group.0);
    assert!(
        alive.contains(&children[0]),
        "{alive:?} should contain {children:?}"
    );
}

#[test]
fn background_steps_run_in_the_child() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::Background(vec![
            Step::Sleep(Duration::from_millis(50)),
            Step::RecordCwd,
        ]))
        .write_to(&dir);

    let output = command(&script, repo.path()).output().unwrap();
    assert!(output.status.success());

    let cwd = wait_until(LONG, || {
        std::fs::read_to_string(dir.join("agent-records/cwd")).map_err(|error| error.kind())
    });
    assert_eq!(cwd.trim_end(), repo.path().to_str().unwrap());
    assert_eq!(script.children().len(), 1);
}

/// Runs `program` until it writes more than `blocks` blocks, see [`with_small_files`].
#[track_caller]
fn end_in_the_middle_of_a_write(program: &Path, cwd: &Path, blocks: u32) {
    let output = with_small_files(program, blocks)
        .arg("an argument")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("the program should run");
    assert!(!output.status.success(), "no write failed: {output:?}");
}

#[test]
fn a_record_is_there_only_once_it_is_whole() {
    for (step, name) in [
        (Step::RecordArgs, "args"),
        (Step::RecordCwd, "cwd"),
        (Step::RecordEnv, "env"),
    ] {
        let (_home, repo, dir) = setup();
        let script = FakeAgent::new().step(step).write_to(&dir);
        let record = dir.join("agent-records").join(name);

        end_in_the_middle_of_a_write(script.path(), repo.path(), 0);
        assert!(!record.exists(), "{name} is there before it is whole");

        assert!(run(&script, repo.path(), &["an argument"]).status.success());
        assert_ne!(std::fs::read(&record).unwrap(), b"", "{name}");
    }
}

#[test]
fn a_file_that_the_agent_writes_is_there_only_once_it_is_whole() {
    let (_home, repo, dir) = setup();
    repo.write("edited", "before\n");
    repo.commit("init");
    let read = |name: &str| std::fs::read_to_string(repo.path().join(name)).ok();
    for (name, before) in [("edited", Some("before\n")), ("new", None)] {
        let script = FakeAgent::new().write(name, "after\n").write_to(&dir);

        end_in_the_middle_of_a_write(script.path(), repo.path(), 0);
        assert_eq!(read(name).as_deref(), before);
        // The half that was written is not in the way of a test that looks at the repository.
        assert_eq!(repo.git(&["status", "--porcelain"]), "");

        assert!(run(&script, repo.path(), &[]).status.success());
        assert_eq!(read(name).as_deref(), Some("after\n"));
        repo.commit(name);
    }
}

#[test]
fn the_results_of_a_fake_cli_are_there_only_once_they_are_whole() {
    for kind in [Cli::ClaudeCode, Cli::Codex, Cli::OpenCode] {
        let home = TempHome::new();
        let cli = FakeCli::write_to(&home.path().join("cli"), kind);
        // Only the results of all calls together are larger than a block.
        let calls = vec![("Read", serde_json::json!({})); 200];
        cli.will_call(&calls);

        end_in_the_middle_of_a_write(&cli.path(), home.path(), 1);
        let error = cli.results().unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);

        let status = home.command(cli.path()).status().unwrap();
        assert!(status.success());
        assert_eq!(cli.results().unwrap(), vec![("Read".to_owned(), None); 200]);
    }
}

#[test]
fn a_hook_of_the_user_that_does_not_read_its_input_blocks_nothing() {
    for kind in [Cli::ClaudeCode, Cli::Codex, Cli::OpenCode] {
        let home = TempHome::new();
        let cli = FakeCli::write_to(&home.path().join("cli"), kind);
        let options = cli.configure(home.path(), "true", Path::new("/nook"), true);
        // More than fits into a pipe.
        let command = format!("true {}", "x".repeat(200_000));
        cli.will_call(&[("Bash", serde_json::json!({ "command": command }))]);

        let status = home.command(cli.path()).args(options).status().unwrap();

        assert!(status.success());
        assert_eq!(cli.results().unwrap(), [("Bash".to_owned(), None)]);
    }
}

/// Spawns `script` in its own process group, with its output discarded.
fn spawn(script: &AgentScript, cwd: &Path) -> (Child, KillOnDrop) {
    let child = command(script, cwd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let group = KillOnDrop(child.id());
    (child, group)
}

fn wait_for_file(path: &Path) {
    wait_until(LONG, || {
        std::fs::metadata(path).map_err(|error| error.kind())
    });
}

fn send_sigterm(pid: u32) {
    let signalled = Command::new("kill")
        .args(["-s", "TERM", &pid.to_string()])
        .status()
        .unwrap();
    assert!(signalled.success());
}

#[test]
fn waits_for_a_file_before_the_steps_after_it() {
    let (_home, repo, dir) = setup();
    let gate = repo.path().join("gate");
    // `git add gate` fails, and so does the agent, if it does not wait for
    // the gate.
    let script = FakeAgent::new()
        .write("before.txt", "")
        .step(Step::WaitForFile(gate.clone()))
        .step(Step::Git(vec!["add".to_owned(), "gate".to_owned()]))
        .write_to(&dir);

    let (mut child, _group) = spawn(&script, repo.path());
    wait_for_file(&repo.path().join("before.txt"));
    std::fs::write(&gate, "").unwrap();

    assert!(child.wait().unwrap().success());
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "gate");
}

#[test]
fn ignores_sigterm_when_asked_to() {
    let (_home, repo, dir) = setup();
    let gate = dir.join("gate");
    let script = FakeAgent::new()
        .step(Step::IgnoreSigterm)
        .step(Step::RecordCwd)
        .step(Step::WaitForFile(gate.clone()))
        .write("survived.txt", "yes\n")
        .write_to(&dir);

    let (mut child, _group) = spawn(&script, repo.path());
    wait_for_file(&dir.join("agent-records/cwd"));

    // The gate is closed, so the agent is still waiting when the signal comes.
    send_sigterm(child.id());
    assert!(child.try_wait().unwrap().is_none(), "the agent should live");
    std::fs::write(&gate, "").unwrap();
    let status = child.wait().unwrap();

    assert_eq!(status.signal(), None, "{status:?}");
    assert!(status.success(), "{status:?}");
    assert!(repo.path().join("survived.txt").exists());
}

#[test]
fn stops_on_sigterm_unless_told_to_ignore_it() {
    let (_home, repo, dir) = setup();
    let script = FakeAgent::new()
        .step(Step::RecordCwd)
        .step(Step::WaitForFile(dir.join("gate")))
        .write_to(&dir);

    let (mut child, _group) = spawn(&script, repo.path());
    wait_for_file(&dir.join("agent-records/cwd"));

    send_sigterm(child.id());

    assert_eq!(child.wait().unwrap().signal(), Some(15));
}

#[test]
fn ignoring_sigterm_is_inherited_by_background_children() {
    let (_home, repo, dir) = setup();
    let gate = dir.join("gate");
    let script = FakeAgent::new()
        .step(Step::IgnoreSigterm)
        .step(Step::Background(vec![
            Step::RecordCwd,
            Step::WaitForFile(gate.clone()),
            Step::Write {
                path: "child-survived.txt".to_owned(),
                contents: "yes\n".to_owned(),
            },
        ]))
        .write_to(&dir);

    let (mut child, group) = spawn(&script, repo.path());
    assert!(child.wait().unwrap().success());
    let pid = wait_until(LONG, || {
        script
            .children()
            .first()
            .copied()
            .ok_or("no child recorded")
    });
    wait_for_file(&dir.join("agent-records/cwd"));

    // The gate is closed, so the child is still waiting when the signal comes.
    send_sigterm(pid);
    assert!(
        live_processes_in_group(group.0).contains(&pid),
        "the child should live"
    );
    std::fs::write(&gate, "").unwrap();

    wait_for_file(&repo.path().join("child-survived.txt"));
}

/// A test that is killed cannot stop its agents.
#[test]
fn agents_end_when_the_test_is_killed_while_they_wait() {
    if let Some(dir) = std::env::var_os("NOOK_WAITING_AGENT_DIR") {
        let dir = Path::new(&dir);
        let script = FakeAgent::new()
            .step(Step::Background(vec![Step::WaitForFile(dir.join("never"))]))
            .step(Step::Background(vec![Step::RunUntilStopped]))
            .write_to(dir);
        let (mut agent, _group) = spawn(&script, dir);
        assert!(agent.wait().unwrap().success());
        let children = script.children();
        println!("\nagents {} {} {}", agent.id(), children[0], children[1]);
        // Waits here until it is killed, or until the test that should kill it is gone.
        let _ = std::io::stdin().read_line(&mut String::new());
        return;
    }
    let home = TempHome::new();
    let mut test = Command::new(std::env::current_exe().unwrap())
        .args([
            "agents_end_when_the_test_is_killed_while_they_wait",
            "--exact",
            "--nocapture",
        ])
        .env("NOOK_WAITING_AGENT_DIR", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let agents = BufReader::new(test.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find_map(|line| line.strip_prefix("agents ").map(str::to_owned))
        .expect("the test should print its agents");
    let pids: Vec<u32> = agents.split(' ').map(|pid| pid.parse().unwrap()).collect();
    let (group, children) = (pids[0], &pids[1..]);
    let _group = KillOnDrop(group);
    let alive = live_processes_in_group(group);
    assert!(
        children.iter().all(|child| alive.contains(child)),
        "{alive:?} should contain {children:?}"
    );

    // SIGKILL. A process that nobody has waited for still has its pid.
    test.kill().unwrap();
    assert_eq!(test.wait().unwrap().signal(), Some(9));

    wait_until(LONG, || {
        let alive = live_processes_in_group(group);
        if alive.is_empty() { Ok(()) } else { Err(alive) }
    });
}

/// Linux refuses to exec a file that any process has open for writing
/// (`ETXTBSY`), also if a forked child holds it open. Many threads that write and
/// run scripts at once make that likely. On macOS this takes minutes if each
/// script is a new executable, because macOS checks those one at a time.
#[test]
fn scripts_written_and_run_from_many_threads_start() {
    const THREADS: usize = 8;
    const RUNS: usize = 100;
    let home = TempHome::new();
    std::thread::scope(|scope| {
        for thread in 0..THREADS {
            let home = &home;
            scope.spawn(move || {
                for run in 0..RUNS {
                    let script = FakeAgent::new()
                        .step(Step::Exit(0))
                        .write_to(&home.path().join(format!("agent-{thread}-{run}")));
                    let status = Command::new(script.path())
                        .stdin(Stdio::null())
                        .status()
                        .unwrap_or_else(|error| {
                            panic!("script {thread}-{run} should start: {error}")
                        });
                    assert!(status.success(), "{status}");
                }
            });
        }
    });
}
