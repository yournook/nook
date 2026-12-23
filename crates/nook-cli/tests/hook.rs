//! Tests of `nook hook`, which an agent runs before each operation, with a fake Claude Code
//! that a daemon started.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::Instant;

use common::{LONG, StopDaemon};
use nook_client::Attempt;
use nook_core::paths::NookDir;
use nook_core::protocol::{PROTOCOL_VERSION, Request, Response};
use nook_core::task::TaskId;
use nook_test_support::{
    FakeClaude, TempHome, TestRepo, stderr_of, stdout_of, wait_until, wait_until_exists,
};
use serde_json::{Value, json};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

/// The registered project `app`, whose agent is a fake Claude Code. The user has a hook of
/// their own, which writes down what it gets.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    claude: FakeClaude,
    /// The daemon refuses the operations whose JSON contains this.
    refused: &'static str,
}

impl Fixture {
    fn new(refused: &'static str) -> Self {
        let home = TempHome::new();
        let claude = FakeClaude::write_to(&home.path().join("claude"));
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        let own = json!({ "hooks": { "PreToolUse": [{ "matcher": "Bash", "hooks": [{
            "type": "command",
            "command": format!("cat >> {}", home.path().join("own-hook").display()),
        }] }] } });
        let args = format!("['--settings', '{own}', '--', '{{prompt}}']");
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"claude\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = {args}\ninteractive_args = {args}\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            claude.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self {
            home,
            repo,
            claude,
            refused,
        }
    }

    /// The program `nook` in the repository. A daemon that it starts refuses what the
    /// fixture says.
    fn command(&self, nook: &Path) -> Command {
        let mut command = self.home.command(nook);
        command.current_dir(self.repo.path());
        if !self.refused.is_empty() {
            command.env("NOOK_REFUSE_OPERATIONS", self.refused);
        }
        command
    }

    /// Runs a task whose agent makes these calls, and returns what became of each.
    #[track_caller]
    fn run_with(&self, nook: &Path, calls: &[(&str, Value)]) -> Vec<(String, Option<String>)> {
        self.claude.will_call(calls);
        let output = self.command(nook).args(["run", "--wait", "do it"]).output();
        let output = output.expect("nook should run");
        let results = self.claude.results();
        results.unwrap_or_else(|error| panic!("{error}: {output:?}"))
    }

    #[track_caller]
    fn run(&self, calls: &[(&str, Value)]) -> Vec<(String, Option<String>)> {
        self.run_with(Path::new(NOOK), calls)
    }

    /// A command that puts the secret of its run into the file `name`.
    fn tell_secret(&self, name: &str) -> (&'static str, Value) {
        let path = self.home.path().join(name);
        bash(&format!(
            "printf %s \"$NOOK_HOOK_SECRET\" > {}",
            path.display()
        ))
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.home.path().join(name)).expect("the file should be read")
    }

    fn has(&self, name: &str) -> bool {
        self.home.path().join(name).exists()
    }
}

fn bash(command: &str) -> (&'static str, Value) {
    ("Bash", json!({ "command": command }))
}

/// The operation in the reason that the daemon of a test gives.
#[track_caller]
fn operation_in(refusal: Option<&String>) -> Value {
    let refusal = refusal.expect("the operation should be refused");
    let operation = refusal
        .strip_prefix("Nook refuses this for a test: ")
        .and_then(|rest| rest.strip_suffix(" Go on without it.\n"));
    let operation = operation.unwrap_or_else(|| panic!("not the refusal of the daemon: {refusal}"));
    serde_json::from_str(operation).expect("the operation is JSON")
}

/// Runs `nook hook` as Claude Code does before a command.
fn ask(home: &TempHome, secret: &str, args: &[&str]) -> Output {
    let input = home.path().join("input.json");
    let call = json!({ "cwd": "/w", "tool_name": "Bash", "tool_input": { "command": "true" } });
    fs::write(&input, call.to_string()).expect("the input should be written");
    home.command(NOOK)
        .args(["hook", "claude-code"])
        .args(args)
        .env("NOOK_HOOK_DIR", home.nook_dir())
        .env("NOOK_HOOK_SECRET", secret)
        .stdin(fs::File::open(&input).expect("the input should open"))
        .output()
        .expect("nook should run")
}

/// Asserts that Claude Code blocks the operation and tells the agent `reason`.
#[track_caller]
fn assert_not_asked(output: &Output, reason: &str) {
    let stderr = stderr_of(output);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert_eq!(stdout_of(output), "");
    let start = format!("Nook could not be asked whether this is allowed: {reason}");
    assert!(stderr.starts_with(&start), "{stderr}");
    assert!(
        stderr.contains("Do not look for a way around it."),
        "{stderr}"
    );
}

#[test]
fn every_kind_of_operation_reaches_the_daemon_in_the_common_form() {
    // In the JSON of each operation.
    let fixture = Fixture::new("kind");
    let _stop = StopDaemon(&fixture.home);
    let calls = [
        bash("echo hi"),
        ("Write", json!({ "file_path": "/w/a", "content": "new" })),
        ("Read", json!({ "file_path": "/w/b" })),
        ("WebFetch", json!({ "url": "https://example.com" })),
        ("Agent", json!({ "description": "Look", "prompt": "p" })),
        ("Skill", json!({ "skill": "hello" })),
        ("mcp__db__drop", json!({ "id": 7 })),
    ];

    let results = fixture.run(&calls);

    let arrived = results
        .iter()
        .map(|(_, refusal)| operation_in(refusal.as_ref()));
    let expected = [
        json!({ "kind": "command", "command": "echo hi" }),
        json!({ "kind": "edit", "paths": ["/w/a"] }),
        json!({ "kind": "read", "path": "/w/b" }),
        json!({ "kind": "web", "target": "https://example.com" }),
        json!({ "kind": "subagent", "description": "Look" }),
        json!({ "kind": "skill", "name": "hello" }),
        json!({ "kind": "other", "name": "mcp__db__drop", "input": { "id": 7 } }),
    ];
    assert_eq!(arrived.collect::<Vec<_>>(), expected);
}

#[test]
fn a_refusal_stops_only_its_operation_also_in_a_conversation() {
    let fixture = Fixture::new("forbidden");
    let _stop = StopDaemon(&fixture.home);
    let touch = |name: &str| {
        bash(&format!(
            "touch {}",
            fixture.home.path().join(name).display()
        ))
    };

    let results = fixture.run(&[touch("forbidden-1"), touch("allowed-1")]);

    assert_eq!(operation_in(results[0].1.as_ref())["kind"], "command");
    assert_eq!(results[1], ("Bash".to_owned(), None));
    assert!(!fixture.has("forbidden-1"));
    assert!(fixture.has("allowed-1"));
    // The hook of the user got both calls.
    let own = fixture.read("own-hook");
    assert!(
        own.contains("forbidden-1") && own.contains("allowed-1"),
        "{own}"
    );

    fixture
        .claude
        .will_call(&[touch("forbidden-2"), touch("allowed-2")]);
    let nook = NookDir::new(fixture.home.nook_dir());
    let Ok(Attempt::Ready(mut connection)) = nook_client::attempt(&nook) else {
        panic!("the daemon should answer");
    };
    let started = connection.request_task(&Request::StartConversation {
        project: "app".parse().expect("the name is valid"),
        task: TaskId::new(1).expect("1 is a task ID"),
    });
    started.expect("the conversation should start");
    let results = wait_until(LONG, || fixture.claude.results());

    assert_eq!(operation_in(results[0].1.as_ref())["kind"], "command");
    assert_eq!(results[1].1, None);
    assert!(!fixture.has("forbidden-2"));
    assert!(fixture.has("allowed-2"));
}

#[test]
fn a_secret_is_for_one_run_and_nobody_can_read_it_in_the_status() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);

    fixture.run(&[fixture.tell_secret("first")]);
    fixture.run(&[fixture.tell_secret("second")]);

    let (first, second) = (fixture.read("first"), fixture.read("second"));
    assert!(first.len() >= 32 && second.len() >= 32, "{first} {second}");
    assert_ne!(first, second);
    for secret in [first.as_str(), "wrong", ""] {
        let output = ask(&fixture.home, secret, &[]);
        assert_not_asked(&output, "no agent that runs now has this secret.");
    }
    let mut status = fixture.command(Path::new(NOOK));
    let status = status.args(["status", "1"]).output();
    let status = stdout_of(&status.expect("nook should run"));
    assert!(status.contains("NOOK_HOOK_SECRET"), "{status}");
    assert!(!status.contains(&first), "{status}");
}

#[test]
fn a_run_changes_no_file_of_the_user() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let dir = fixture.home.path().join(".claude");
    fs::create_dir(&dir).expect("the directory should be created");
    fs::write(dir.join("settings.json"), "{\"model\": \"haiku\"}").expect("it is written");
    let files = || -> BTreeMap<_, _> {
        let entries = fs::read_dir(&dir).expect("the directory should be read");
        let paths = entries.map(|entry| entry.expect("it is read").path());
        paths
            .map(|path| (path.clone(), fs::read(path).expect("it is a file")))
            .collect()
    };
    let before = files();

    assert_eq!(fixture.run(&[bash("true")]), [("Bash".to_owned(), None)]);

    assert_eq!(files(), before);
    assert!(!fixture.has(".claude.json"));
}

#[test]
fn nothing_happens_once_nook_is_gone() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let nook = fixture.home.path().join("nook");
    // Another process writes it, because on Linux nobody can run a file that a child of
    // this process still holds open.
    let copied = Command::new("cp").arg(NOOK).arg(&nook).status();
    assert!(copied.expect("cp should run").success());
    let made = fixture.home.path().join("made");

    let results = fixture.run_with(
        &nook,
        &[
            bash(&format!("rm {}", nook.display())),
            bash(&format!("touch {}", made.display())),
        ],
    );

    assert_eq!(results[0].1, None);
    let refusal = results[1].1.as_deref().expect("it should be blocked");
    assert!(refusal.contains("onFailure"), "{refusal}");
    assert!(!made.exists());
}

/// A daemon that answers the handshake and then says `answer` to every request, or nothing
/// if that is `None`.
fn fake_daemon(home: &TempHome, answer: Option<&'static str>) {
    fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
    let socket = NookDir::new(home.nook_dir()).socket();
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(socket).expect("the socket should bind");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.expect("a client should connect"));
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                let is_hello = line.contains("\"hello\"");
                line.clear();
                let welcome = Response::Welcome {
                    protocol: PROTOCOL_VERSION,
                    version: "test".to_owned(),
                };
                let answer = if is_hello {
                    Some(serde_json::to_string(&welcome).expect("a response is JSON"))
                } else {
                    answer.map(str::to_owned)
                };
                if let Some(answer) = answer {
                    // The client may be gone already.
                    let _ = writeln!(reader.get_mut(), "{answer}");
                }
            }
        }
    });
}

#[test]
fn an_operation_is_refused_unless_the_daemon_answers_as_it_should() {
    let home = TempHome::new();
    assert_not_asked(&ask(&home, "s", &[]), "the daemon does not run.");
    assert!(!home.nook_dir().exists(), "no daemon was started");

    fake_daemon(&home, None);
    let late = ask(&home, "s", &["--limit-ms", "200"]);
    assert_not_asked(&late, "there was no answer in time");

    for (answer, reason) in [
        (
            "{\"type\":\"operation_answered\"}",
            "could not talk to the daemon",
        ),
        (
            "{\"type\":\"operation_answered\",\"answer\":\"maybe\"}",
            "could not talk to the daemon",
        ),
        ("nonsense", "could not talk to the daemon"),
        (
            "{\"type\":\"pong\"}",
            "the daemon gave an unexpected answer",
        ),
    ] {
        fake_daemon(&home, Some(answer));
        assert_not_asked(&ask(&home, "s", &[]), reason);
    }

    fake_daemon(
        &home,
        Some("{\"type\":\"operation_answered\",\"answer\":\"allow\"}"),
    );
    let allowed = ask(&home, "s", &[]);
    assert!(allowed.status.success(), "{}", stderr_of(&allowed));
    // Anything here could be taken for a permission.
    assert_eq!(stdout_of(&allowed), "");
}

#[test]
fn an_operation_is_refused_if_the_agent_says_too_little() {
    let home = TempHome::new();
    let hook = |variable: &str, input: Stdio| {
        let mut command = home.command(NOOK);
        command.args(["hook", "claude-code"]).stdin(input);
        for name in ["NOOK_HOOK_DIR", "NOOK_HOOK_SECRET"] {
            command.env_remove(name);
        }
        command.env(variable, "x");
        command.output().expect("nook should run")
    };
    let nothing = hook("NOOK_HOOK_DIR", Stdio::null());
    assert_not_asked(&nothing, "what Claude Code sent has an unknown form: ");
    let input = home.path().join("input.json");
    fs::write(&input, r#"{"cwd":"/w","tool_name":"X","tool_input":{}}"#).expect("it is written");
    let input = || Stdio::from(fs::File::open(&input).expect("the input should open"));
    let without_secret = hook("NOOK_HOOK_DIR", input());
    assert_not_asked(&without_secret, "there is no NOOK_HOOK_SECRET");
    let without_dir = hook("NOOK_HOOK_SECRET", input());
    assert_not_asked(&without_dir, "there is no NOOK_HOOK_DIR");
}

/// Prints how long one operation waits for the hook, next to what a shell and a start of
/// nook take alone. Run it with nothing else running:
/// `cargo test --release -p nook-cli --test all time_of_a_hook -- --ignored --nocapture`
#[test]
#[ignore = "it measures and checks no time"]
fn time_of_a_hook() {
    const ROUNDS: usize = 300;
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let done = fixture.home.path().join("done");
    let wait = wait_until_exists(&format!("'{}'", done.display()));
    fixture
        .claude
        .will_call(&[fixture.tell_secret("secret"), bash(&wait)]);
    let mut run = fixture.command(Path::new(NOOK));
    let run = run.args(["run", "do it"]).output();
    assert!(run.expect("nook should run").status.success());
    let secret = wait_until(LONG, || {
        let secret = fs::read_to_string(fixture.home.path().join("secret"));
        secret.ok().filter(|text| !text.is_empty()).ok_or("none")
    });
    // It leaves the input behind that each round gets.
    assert!(ask(&fixture.home, &secret, &[]).status.success());

    let scripts = [
        "exit 0".to_owned(),
        format!("'{NOOK}' --version"),
        format!("'{NOOK}' hook claude-code"),
    ];
    let mut times = [const { Vec::new() }; 3];
    for _ in 0..ROUNDS {
        for (script, times) in scripts.iter().zip(&mut times) {
            let input = fs::File::open(fixture.home.path().join("input.json"));
            let mut command = fixture.home.command("/bin/sh");
            command
                .args(["-c", script])
                .env("NOOK_HOOK_DIR", fixture.home.nook_dir())
                .env("NOOK_HOOK_SECRET", &secret)
                .stdin(input.expect("the input should open"));
            let start = Instant::now();
            let output = command.output().expect("the shell should run");
            times.push(start.elapsed());
            assert!(output.status.success(), "{}", stderr_of(&output));
        }
    }
    fs::write(done, "").expect("the agent should go on");

    for (name, times) in ["a shell", "nook --version", "nook hook"]
        .iter()
        .zip(&mut times)
    {
        times.sort_unstable();
        let at = |percent| times[(ROUNDS - 1) * percent / 100];
        println!(
            "{name}: median {:?}, 95 % {:?}, from {:?} to {:?}",
            at(50),
            at(95),
            at(0),
            at(100)
        );
    }
}

#[test]
fn the_help_does_not_list_the_hook() {
    let output = TempHome::new().command(NOOK).arg("--help").output();
    let help = stdout_of(&output.expect("nook should run"));
    assert!(help.contains("daemon") && !help.contains("hook"), "{help}");
}
