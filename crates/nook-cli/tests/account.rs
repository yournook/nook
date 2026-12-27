//! Tests of the accounts of an agent, with a fake Claude Code that signs in, and that goes on in a
//! conversation only with the account in which it began.

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{LONG, StopDaemon, bash, pid_in_lock};
use nook_test_support::{
    Cli, FakeCli, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of, wait_until,
    wait_until_exists,
};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};

/// What Claude Code wrote at a limit into the file of its conversation. The limit is over, so a
/// test moves its end.
const LIMIT: &str = include_str!("../../nook-core/tests/fixtures/claude-limit.jsonl");

/// The reason of a task whose agent did not go on because of a variable.
const VARIABLE_ASKS: &str = "it needs the account \"work\", but ANTHROPIC_API_KEY in its \
     environment decides about the login; the conversation is still there: remove the variable and \
     resume the task again, or retry it in a new conversation";

/// The registered project `app` with two slots, whose only agent is the fake Claude Code.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    /// `env` is the `[env]` of the project.
    fn new(env: &str) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::ClaudeCode);
        agent.will_call(&[bash("echo x >> added")]);
        // Only a program with this name signs in and out.
        let program = home.path().join("agent/claude");
        for end in ["", ".body"] {
            let of = |path: &Path| format!("{}{end}", path.display());
            symlink(of(&agent.path()), of(&program)).expect("the link can be made");
        }
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "max_parallel = 2\n\
             [[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
             args = [\"--print\", \"--\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"test ! -e bad\"\n\
             [env]\n{env}",
            program.display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo, agent }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .current_dir(self.repo.path());
        command
    }

    /// Runs `nook` with `args`, which must exit with `code`, and returns what it printed.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        stdout_of(&output) + &stderr_of(&output)
    }

    fn open(&self, args: &[&str]) -> Terminal {
        let size = TerminalOptions::default().size(40, 140);
        Terminal::spawn(self.command(args), &size)
    }

    /// Begins to add the account `name`, up to the question of the agent.
    #[track_caller]
    fn begin_adding(&self, name: &str) -> Terminal {
        let terminal = self.open(&["account", "add", "claude", name]);
        terminal.wait_for_text(LONG, "Paste code here >");
        terminal
    }

    /// Adds the account `name`, and returns its home.
    #[track_caller]
    fn add(&self, name: &str) -> PathBuf {
        let before = self.homes();
        let mut terminal = self.begin_adding(name);
        terminal.send(b"yes\r");
        assert!(terminal.wait_for_exit(LONG).success());
        let mut homes = self.homes();
        homes.retain(|home| !before.contains(home));
        assert_eq!(homes.len(), 1, "{homes:?}");
        homes.remove(0)
    }

    /// The homes that Nook has made and not deleted.
    fn homes(&self) -> Vec<PathBuf> {
        let entries = fs::read_dir(self.home.nook_dir().join("accounts"));
        let entries = entries.into_iter().flatten();
        entries
            .map(|entry| entry.expect("it can be read").path())
            .collect()
    }

    /// The accounts of Claude Code as `(name, is_chosen, running)`.
    #[track_caller]
    fn accounts(&self) -> Vec<(String, bool, u64)> {
        let accounts = self.json()["accounts"].take();
        let accounts = accounts.as_array().expect("it is an array").iter();
        let of_claude_code = accounts.filter(|account| account["kind"] == "claude-code");
        of_claude_code
            .map(|account| {
                let name = account["name"].as_str().expect("it has a name");
                let is_chosen = account["is_chosen"].as_bool().expect("it says so");
                let running = account["running"].as_u64().expect("it is a number");
                (name.to_owned(), is_chosen, running)
            })
            .collect()
    }

    #[track_caller]
    fn json(&self) -> Value {
        let printed = self.nook(&["account", "list", "--json"], 0);
        serde_json::from_str(&printed).expect("the output is JSON")
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let printed = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    }

    #[track_caller]
    fn wait_for_state(&self, id: u64, state: &str) -> Value {
        wait_until(LONG, || {
            let details = self.details(id);
            let is_there = details["state"] == state;
            if is_there { Ok(details) } else { Err(details) }
        })
    }

    /// Starts a task whose agent works until there is the returned file. Its gate does not let
    /// it pass, so that it can be resumed and retried.
    #[track_caller]
    fn start_one_that_waits(&self) -> PathBuf {
        let [started, go] = ["started", "go"].map(|name| self.home.path().join(name));
        let gate = wait_until_exists(&format!("'{}'", go.display()));
        let waits = format!("echo x >> bad; touch '{}'; {gate}", started.display());
        self.agent.will_call(&[bash(&waits)]);
        self.nook(&["run", "wait"], 0);
        wait_until(LONG, || started.exists().then_some(()).ok_or("not there"));
        self.agent.will_call(&[bash("echo x >> added")]);
        go
    }

    /// Lets task 1 fail, which was asked for the word quince, and whose conversation is in the
    /// account `work`. New agents use `default` again.
    #[track_caller]
    fn run_one_that_fails_in_work(&self) {
        self.add("work");
        self.nook(&["account", "use", "claude", "work"], 0);
        self.agent.will_call(&[bash("echo x >> bad")]);
        self.nook(&["run", "The word is quince."], 0);
        self.wait_for_state(1, "failed");
        self.nook(&["account", "use", "claude", "default"], 0);
        self.agent.will_call(&[bash("echo x >> added")]);
    }

    /// Lets the tasks 2 and 3 have the two slots until there is the returned file.
    #[track_caller]
    fn take_the_slots(&self) -> PathBuf {
        let go = self.home.path().join("go");
        for id in 2..=3 {
            let started = self.home.path().join(format!("started-{id}"));
            let gate = wait_until_exists(&format!("'{}'", go.display()));
            let waits = format!("touch '{}'; {gate}", started.display());
            self.agent.will_call(&[bash(&waits)]);
            self.nook(&["run", "wait"], 0);
            wait_until(LONG, || started.exists().then_some(()).ok_or("not there"));
        }
        self.agent.will_call(&[bash("echo x >> added")]);
        go
    }

    /// Waits until the second run of task 1 has failed.
    #[track_caller]
    fn wait_for_second_run(&self) -> Value {
        wait_until(LONG, || {
            let details = self.details(1);
            let is_over = details["state"] == "failed" && details["runs"] == 2;
            if is_over { Ok(details) } else { Err(details) }
        })
    }
}

/// Every file below `dir` that has `text` in it, without following links.
fn files_with(dir: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).expect("the directory can be read") {
        let entry = entry.expect("the entry can be read");
        let (path, kind) = (entry.path(), entry.file_type().expect("it has a type"));
        if kind.is_dir() {
            found.extend(files_with(&path, text));
        } else if kind.is_file() {
            let bytes = fs::read(&path).expect("the file can be read");
            let has_it = bytes.windows(text.len()).any(|it| it == text.as_bytes());
            found.extend(has_it.then_some(path));
        }
    }
    found
}

/// Every file of Nook in `home` that has the secret of the sign-in in it. The program that the daemon
/// keeps there on macOS is no data, and has each word of its own texts in it.
fn files_with_secret(home: &TempHome) -> Vec<PathBuf> {
    let nook = home.nook_dir();
    let mut found = files_with(&nook, "secret");
    found.retain(|path| *path != nook.join("daemon-nook"));
    found
}

/// The names of the accounts of the runs of a task, or `None` for `default`.
fn accounts_of_runs(details: &Value) -> Vec<Option<&str>> {
    let runs = details["agent_runs"].as_array().expect("it is an array");
    let account = |run: &Value| run["account"].is_object();
    runs.iter()
        .map(|run| account(run).then(|| run["account"]["name"].as_str().expect("it has a name")))
        .collect()
}

#[test]
fn an_account_is_added_by_a_sign_in_in_a_home_of_its_own_and_nook_keeps_nothing_of_it() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let settings = fixture.home.path().join(".claude");
    fs::create_dir(&settings).expect("the settings can be made");
    fs::write(settings.join("settings.json"), "{}").expect("it can be written");
    fs::write(settings.join(".credentials.json"), "of the default").expect("it can be written");
    assert_eq!(fixture.accounts(), [("default".to_owned(), true, 0)]);

    let mut terminal = fixture.begin_adding("work");
    terminal.send(b"yes\r");
    assert!(terminal.wait_for_exit(LONG).success());

    let printed = String::from_utf8_lossy(&terminal.output()).into_owned();
    let says = "`nook account use claude-code 'work'` lets new agents use it";
    assert!(printed.contains(says), "{printed}");
    // It is there, but nobody has chosen it.
    let expected = [("default", true), ("work", false)].map(|(name, is)| (name.to_owned(), is, 0));
    assert_eq!(fixture.accounts(), expected);
    let homes = fixture.homes();
    let [home] = &homes[..] else {
        panic!("{homes:?}")
    };
    assert!(!home.to_string_lossy().contains("work"));
    let mode = fs::metadata(home)
        .expect("it is there")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    let link = fs::read_link(home.join("settings.json"));
    assert_eq!(link.expect("it is a link"), settings.join("settings.json"));

    fixture.nook(&["daemon", "stop"], 0);
    // Only the agent has written it, into its own home.
    let login = home.join(".credentials.json");
    assert_eq!(files_with_secret(&fixture.home), [login]);
}

#[test]
fn a_sign_in_that_is_cancelled_or_fails_leaves_no_account() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let only_default = [("default".to_owned(), true, 0)];
    // `ctrl+g` and `q`, and then a code that the agent does not take.
    for (count, (typed, why)) in [
        (&b"\x07q"[..], "the sign-in was cancelled"),
        (b"no\r", "no account was added: "),
    ]
    .into_iter()
    .enumerate()
    {
        let mut terminal = fixture.begin_adding("work");
        terminal.send(typed);
        assert!(!terminal.wait_for_exit(LONG).success());
        let printed = String::from_utf8_lossy(&terminal.output()).into_owned();
        assert!(printed.contains(why), "{printed}");
        // Only the agent says why it failed, so that stays on the screen of the user.
        let (_, left) = printed
            .rsplit_once("\x1b[?1049l")
            .expect("the screen of the user is back");
        let has_failed = typed == b"no\r";
        let question = "Visit https://example.com/login?code=secret-code\r\nPaste code here >";
        assert_eq!(left.contains(question), has_failed, "{left}");
        assert_eq!(left.contains("secret-answer\r\n"), has_failed, "{left}");
        let error = printed.rsplit("Error").next().unwrap_or_default();
        assert!(!error.contains("secret"), "{error}");
        // The client does not wait until a cancelled one is gone.
        wait_until(LONG, || {
            let homes = fixture.homes();
            if homes.is_empty() { Ok(()) } else { Err(homes) }
        });
        assert_eq!(fixture.accounts(), only_default);
        assert_eq!(fixture.agent.signed_out().len(), count + 1);
    }
    fixture.nook(&["daemon", "stop"], 0);
    let none: [PathBuf; 0] = [];
    assert_eq!(files_with_secret(&fixture.home), none);
}

#[test]
fn a_sign_in_that_its_agent_did_not_end_leaves_nothing_on_the_screen() {
    for (signal, says) in [
        (Signal::KILL, "lost the daemon"),
        // As `nook daemon stop` does.
        (Signal::TERM, "no account was added: "),
    ] {
        let fixture = Fixture::new("");
        let _stop = StopDaemon(&fixture.home);
        let mut terminal = fixture.begin_adding("work");
        let daemon = pid_in_lock(&fixture.home).expect("the daemon runs");

        kill_process(daemon, signal).expect("it gets the signal");

        assert!(!terminal.wait_for_exit(LONG).success());
        let printed = String::from_utf8_lossy(&terminal.output()).into_owned();
        // The code in it may still be valid.
        let (_, left) = printed
            .rsplit_once("\x1b[?1049l")
            .expect("the screen of the user is back");
        assert!(left.contains(says), "{left}");
        assert!(!left.contains("secret"), "{left}");
        assert!(!left.contains("Paste code here"), "{left}");
    }
}

#[test]
fn a_choice_counts_for_new_agents_a_resume_keeps_its_account_and_a_retry_takes_the_new_one() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let work = fixture.add("work").display().to_string();
    let go = fixture.start_one_that_waits();

    let said = fixture.nook(&["account", "use", "claude", "work"], 0);

    let expected = "new agents of Claude Code use \"work\"\n1 agent that runs keeps \"default\"\n";
    assert_eq!(said, expected);
    let both = [
        ("default".to_owned(), false, 1),
        ("work".to_owned(), true, 0),
    ];
    assert_eq!(fixture.accounts(), both);
    // The new one works while the first one still does.
    fixture.nook(&["run", "do it", "--wait"], 0);
    assert_eq!(fixture.details(1)["state"], "running");
    assert_eq!(fixture.agent.homes(), ["default", &work]);
    fs::write(go, "").expect("the gate should open");
    fixture.wait_for_state(1, "failed");
    let second = fixture.details(2);
    assert_eq!(accounts_of_runs(&second), [Some("work")]);
    let status = fixture.nook(&["status", "2"], 0);
    assert!(status.contains("fake  account work\n"), "{status}");
    // Nothing says so of a task that never had another one.
    let status = fixture.nook(&["status", "1"], 0);
    assert!(!status.contains("account"), "{status}");

    fixture.nook(&["daemon", "stop"], 0);
    for (command, home, accounts) in [
        ("resume", "default", vec![None, None]),
        ("retry", &work, vec![None, None, Some("work")]),
        (
            "resume",
            &work,
            vec![None, None, Some("work"), Some("work")],
        ),
    ] {
        fixture.nook(&["task", command, "1"], 0);
        let details = wait_until(LONG, || {
            let details = fixture.details(1);
            let runs = accounts_of_runs(&details).len();
            let is_over = details["state"] == "failed" && runs == accounts.len();
            if is_over { Ok(details) } else { Err(details) }
        });
        assert_eq!(accounts_of_runs(&details), accounts);
        let homes = fixture.agent.homes();
        assert_eq!(homes.last().map(String::as_str), Some(home), "{command}");
        // The choice of the person is that of before.
        assert!(fixture.accounts()[1].1);
    }
}

/// No other account can go on in the conversation, so what the person added has to go to a new one.
#[test]
fn a_resume_or_retry_after_an_account_was_removed_tells_a_new_agent_what_was_added() {
    for is_queued in [false, true] {
        let fixture = Fixture::new("");
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails_in_work();
        let remove = ["account", "remove", "claude", "work", "--yes"];
        let resume = ["task", "resume", "1", "Keep the name.", "--or-retry"];

        if is_queued {
            // Others have the two slots, so the resume waits.
            let go = fixture.take_the_slots();
            let said = fixture.nook(&resume, 0);
            assert_eq!(said, "queued task 1, which then goes on\n");
            fixture.nook(&remove, 0);
            fs::write(go, "").expect("the gate should open");
        } else {
            // Nobody knows now whether the account is there, so nothing is given up.
            let list = fixture.home.nook_dir().join("accounts.toml");
            let there = fs::read_to_string(&list).expect("the list can be read");
            fs::write(&list, "account = 7").expect("the list can be written");
            let refused = fixture.nook(&resume, 1);
            assert!(refused.contains("accounts.toml"), "{refused}");
            fs::write(&list, there).expect("the list can be written");
            assert_eq!(accounts_of_runs(&fixture.details(1)), [Some("work")]);

            fixture.nook(&remove, 0);
            let said = fixture.nook(&resume, 0);
            let expected = "task 1 cannot be resumed; retrying it in a new conversation\n";
            assert_eq!(said, expected);
        }

        began_anew_with_both_texts(&fixture.wait_for_second_run());
    }
}

/// Fails unless the second run in `details` was in a new conversation of `default`. Only such a
/// one is told the first text again.
#[track_caller]
fn began_anew_with_both_texts(details: &Value) {
    assert_eq!(accounts_of_runs(details), [Some("work"), None]);
    let told = details["agent_runs"][1]["agent_prompt"].as_str();
    let told = told.expect("the agent was told something");
    let at = ["quince", "Keep the name."].map(|text| told.find(text));
    assert!(at[0].is_some() && at[0] < at[1], "{told}");
}

/// It ends as if the variable had been there when the user resumed the task.
#[test]
fn a_variable_that_comes_while_a_resume_waits_leads_to_a_new_conversation_if_the_user_said_so() {
    for or_retry in [true, false] {
        let fixture = Fixture::new("");
        let _stop = StopDaemon(&fixture.home);
        fixture.run_one_that_fails_in_work();
        let go = fixture.take_the_slots();
        let resume = ["task", "resume", "1", "Keep the name.", "--or-retry"];
        fixture.nook(&resume[..4 + usize::from(or_retry)], 0);

        let settings = fixture.repo.path().join("nook.toml");
        let before = fs::read_to_string(settings).expect("the settings can be read");
        let key = "ANTHROPIC_API_KEY = \"key\"\n";
        fixture.repo.write_nook_toml(&(before + key));
        fixture.repo.commit("a key of its own");
        fs::write(go, "").expect("the gate should open");

        if or_retry {
            began_anew_with_both_texts(&fixture.wait_for_second_run());
        } else {
            assert_eq!(fixture.wait_for_second_run()["reason"], VARIABLE_ASKS);
        }
    }
}

/// Nothing is lost for the user: the rejection, the conversation, and what they wrote.
#[test]
fn a_rejected_task_stays_so_while_a_variable_is_in_the_way_and_then_goes_on_as_if_it_never_was() {
    for has_submodule in [false, true] {
        let review = "[[gate]]\nname = \"look\"\ncommand = \"test ! -e look\"\n\
                      on_fail = \"review\"\n[env]\n";
        let fixture = Fixture::new("");
        let settings = fixture.repo.path().join("nook.toml");
        let without = fs::read_to_string(settings).expect("the settings can be read");
        let without = without.replace("[env]\n", review);
        fixture.repo.write_nook_toml(&without);
        if has_submodule {
            let nested = TestRepo::init(fixture.repo.path().join("nested"));
            nested.set_user();
            nested.write("file", "one\n").commit("nested");
        }
        fixture.repo.commit("another gate");
        let _stop = StopDaemon(&fixture.home);
        fixture.add("work");
        fixture.nook(&["account", "use", "claude", "work"], 0);
        fixture.agent.will_call(&[bash("echo x >> look")]);
        fixture.nook(&["run", "The word is quince."], 0);
        fixture.wait_for_state(1, "needs_review");
        fixture.nook(&["account", "use", "claude", "default"], 0);
        fixture.nook(&["task", "reject", "1", "--reason", "Too long."], 0);
        let go = fixture.take_the_slots();
        fixture.nook(&["task", "resume", "1", "Keep the name."], 0);

        let key = "ANTHROPIC_API_KEY = \"key\"\n";
        fixture.repo.write_nook_toml(&(without.clone() + key));
        fixture.repo.commit("a key of its own");
        fs::write(go, "").expect("the gate should open");

        let stopped = fixture.wait_for_second_run();
        assert_eq!(stopped["reason"], VARIABLE_ASKS);
        let status = fixture.nook(&["status", "1"], 0);
        let cannot = "its conversation goes on once the variable ANTHROPIC_API_KEY is removed; it \
                      decides about the login in place of the account \"work\"";
        for says in ["rejected by the user", "Too long.", VARIABLE_ASKS, cannot] {
            assert!(status.contains(says), "{says}: {status}");
        }
        let refused = fixture.nook(&["task", "recheck", "1"], 1);
        assert!(refused.contains("was rejected by the user"), "{refused}");
        let refused = fixture.nook(&["task", "resume", "1"], 1);
        let retry = "`nook task retry 1` runs its agent in a new conversation";
        assert!(refused.contains(&format!("{cannot}; {retry}")), "{refused}");

        fixture.repo.write_nook_toml(&without);
        fixture.repo.commit("no key anymore");
        fixture.nook(&["task", "resume", "1"], 0);

        let done = fixture.wait_for_state(1, "needs_review");
        let sessions = [0, 2].map(|run| done["agent_runs"][run]["session"].as_str());
        assert!(
            sessions[0].is_some() && sessions[0] == sessions[1],
            "{done}"
        );
        let remembered = fixture.agent.remembered();
        let [first, last] = &remembered[..] else {
            panic!("{remembered:?}");
        };
        assert!(first.contains("quince"), "{first}");
        assert!(last.contains("Keep the name."), "{last}");
        // The agent learns what the user said about its work, and nothing that is for the user.
        let stands = "\n## Where the task stands\n\nfailed: Too long.\n";
        assert!(last.contains(stands), "{last}");
        let rejected = "\n## Why the user rejected it\n\nToo long.\n";
        assert!(last.contains(rejected), "{last}");
        for for_the_user in ["variable", "ANTHROPIC_API_KEY", "retry it"] {
            assert!(!last.contains(for_the_user), "{for_the_user}: {last}");
        }
    }
}

#[test]
fn a_limit_is_that_of_one_account_and_the_dialog_of_t_offers_the_other() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let work = fixture.add("work").display().to_string();
    // 2100-01-01 12:00 UTC, so it is this day in every time zone but the outermost.
    let limit = LIMIT.replace("1793595600", "4102488000");
    assert_ne!(limit, LIMIT);
    fixture.agent.will_fail("You've hit your limit", &limit);
    fixture.nook(&["run", "do it"], 0);
    let stopped = fixture.wait_for_state(1, "error");
    assert_eq!(stopped["reason"], "usage limit");

    let terminal = fixture.open(&[]);
    terminal.wait_for_text(LONG, "claude default  ! limit until Jan 1");
    // The clients see a choice that somebody makes elsewhere.
    fixture.nook(&["account", "use", "claude-code", "work"], 0);
    terminal.wait_for_text(LONG, "claude work  -");
    terminal.send(b"t");
    terminal.wait_for_text(LONG, "The usage limit of default ends Jan 1");
    terminal.wait_for_text(LONG, "A new conversation uses work.");
    terminal.esc_until_gone(LONG, "The usage limit of default");

    fixture.agent.will_succeed();
    fixture.nook(&["run", "do it", "--wait"], 0);
    assert_eq!(fixture.agent.homes(), ["default", &work]);
}

#[test]
fn removing_signs_out_and_deletes_the_home_but_not_while_an_agent_works_with_it() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let home = fixture.add("work");
    fixture.nook(&["account", "use", "claude", "work"], 0);
    let go = fixture.start_one_that_waits();
    let remove = ["account", "remove", "claude", "work", "--yes"];
    let error = fixture.nook(&remove, 1);
    assert!(error.contains("an agent works with the account"), "{error}");
    fs::write(go, "").expect("the gate should open");
    fixture.wait_for_state(1, "failed");
    assert_eq!(fixture.agent.signed_out(), [""; 0]);

    // Without a yes, it stays.
    let said = fixture.nook(&remove[..4], 0);
    assert!(said.contains("[y/N]") && said.contains("stays"), "{said}");
    assert!(home.exists());
    let said = fixture.nook(&remove, 0);
    assert_eq!(said, "removed the account \"work\" of Claude Code\n");

    assert_eq!(fixture.agent.signed_out(), [home.display().to_string()]);
    assert!(!home.exists());
    assert_eq!(fixture.accounts(), [("default".to_owned(), true, 0)]);
    // Its conversation cannot go on, also not in another account.
    let error = fixture.nook(&["task", "resume", "1"], 1);
    let why = "its last conversation began in the account \"work\", which was removed";
    assert!(error.contains(why), "{error}");
    assert_eq!(fixture.details(1)["cannot_resume"], why);
    let offer = "`nook task retry 1` runs its agent in a new conversation";
    assert!(error.contains(offer), "{error}");
    fixture.nook(&["task", "retry", "1"], 0);
    let retried = wait_until(LONG, || {
        let details = fixture.details(1);
        let is_over = details["state"] == "failed" && accounts_of_runs(&details).len() == 2;
        if is_over { Ok(details) } else { Err(details) }
    });
    assert_eq!(accounts_of_runs(&retried), [Some("work"), None]);
    assert_eq!(fixture.agent.homes()[1], "default");
}

#[test]
fn an_account_whose_agent_cannot_sign_out_stays_unless_the_user_insists() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let home = fixture.add("work");
    fixture.agent.will_not_sign_out();
    let remove = ["account", "remove", "claude", "work", "--yes"];

    let error = fixture.nook(&remove, 1);

    assert!(error.contains("signing out failed"), "{error}");
    assert!(error.contains("--without-sign-out"), "{error}");
    assert!(home.join(".credentials.json").exists());
    fixture.nook(&["account", "use", "claude", "work"], 0);
    fixture.nook(&[&remove[..], &["--without-sign-out"]].concat(), 0);
    assert!(!home.exists());
    assert_eq!(fixture.agent.signed_out().len(), 1);
    assert_eq!(fixture.accounts(), [("default".to_owned(), true, 0)]);
}

#[test]
fn an_account_gets_another_name_and_stays_the_same() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let home = fixture.add("work");
    fixture.nook(&["account", "use", "claude", "work"], 0);

    let said = fixture.nook(&["account", "rename", "claude", "work", "shop"], 0);

    assert_eq!(
        said,
        "renamed the account \"work\" of Claude Code to \"shop\"\n"
    );
    let expected = [("default", false), ("shop", true)].map(|(name, is)| (name.to_owned(), is, 0));
    assert_eq!(fixture.accounts(), expected);
    assert_eq!(fixture.homes(), [home]);
    let listed = fixture.nook(&["account", "list"], 0);
    assert!(
        listed.starts_with("Claude Code\n     default\n  *  shop\nCodex\n  *  default\n"),
        "{listed}"
    );
    let error = fixture.nook(&["account", "use", "claude", "work"], 1);
    let why = "there is no account \"work\" of Claude Code, only: default, shop";
    assert!(error.contains(why), "{error}");
    let remove = ["account", "remove", "claude", "default", "--yes"];
    // Nobody is asked about what is refused anyway.
    for args in [&remove[..], &remove[..4]] {
        let error = fixture.nook(args, 1);
        assert!(error.contains("cannot be removed"), "{error}");
        assert!(!error.contains("[y/N]"), "{error}");
    }
}

#[test]
fn a_project_whose_agent_is_a_script_of_the_user_is_named() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let repo = TestRepo::init(fixture.home.path().join("web"));
    let script = fixture.agent.path().display().to_string();
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{script}\"\n\
         args = [\"--print\", \"--\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
    ));
    repo.commit("initial commit");
    fixture.home.register_project("web", repo.path());

    let listed = fixture.nook(&["account", "list"], 0);

    let says = "The choice may have no effect in web: Claude Code runs there through agent.sh, \
                which may choose the login itself.\n";
    assert!(listed.ends_with(says), "{listed}");
    let scripts = json!([{ "kind": "claude-code", "command": script, "projects": ["web"] }]);
    assert_eq!(fixture.json()["scripts"], scripts);
}

#[test]
fn an_agent_cannot_change_the_accounts_nor_the_home_of_another_one() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let (own, other) = (fixture.add("work"), fixture.add("shop"));
    fixture.nook(&["account", "use", "claude", "work"], 0);
    let said = fixture.home.path().join("said");
    let nook = env!("CARGO_BIN_EXE_nook");
    let direct = format!("'{nook}' account use claude shop");
    // The hook does not see what a script does, but the daemon sees who asks.
    let script = fixture.home.path().join("script.sh");
    let tries = [
        "use claude shop",
        "rename claude shop mine",
        "remove claude shop --yes",
    ];
    let tries = tries.map(|args| {
        let said = said.display();
        format!("'{nook}' account {args} >> '{said}' 2>&1\n")
    });
    fs::write(&script, tries.concat() + "true\n").expect("the script can be written");
    let list = fixture.home.nook_dir().join("accounts.toml");
    let write = |path: &Path| ("Write", json!({ "file_path": path, "content": "x" }));
    fixture.agent.will_call(&[
        bash(&direct),
        write(&other.join("CLAUDE.md")),
        write(&list),
        // An agent keeps its plans and its memory there.
        write(&own.join("plans/plan.md")),
        bash(&format!("sh '{}'", script.display())),
        bash("echo x > added"),
    ]);

    fixture.nook(&["run", "do it", "--wait"], 0);

    let results = fixture.agent.results().expect("the agent got to its end");
    let refused: Vec<bool> = results.iter().map(|(_, why)| why.is_some()).collect();
    let expected = [true, true, true, false, false, false];
    assert_eq!(refused, expected, "{results:?}");
    let said = fs::read_to_string(said).expect("nook answered");
    let why = "an agent cannot do this, a person has to";
    assert_eq!(said.matches(why).count(), 3, "{said}");
    let expected = [("default", false), ("work", true), ("shop", false)];
    let expected = expected.map(|(name, is)| (name.to_owned(), is, 0));
    assert_eq!(fixture.accounts(), expected);
    assert!(other.exists());
}

#[test]
fn a_variable_of_the_user_wins_and_the_list_says_so() {
    let fixture = Fixture::new("ANTHROPIC_API_KEY = \"secret-key\"\n");
    let _stop = StopDaemon(&fixture.home);
    fixture.add("work");

    let said = fixture.nook(&["account", "use", "claude", "work"], 0);

    let why = "The choice has no effect in app: ANTHROPIC_API_KEY in its [env] decides about the \
               login of Claude Code.";
    assert!(said.contains(why), "{said}");
    let listed = fixture.nook(&["account", "list"], 0);
    assert!(listed.contains(why), "{listed}");
    let overrides = json!([{
        "kind": "claude-code",
        "variable": "ANTHROPIC_API_KEY",
        "projects": ["app"],
        "is_from_shell": false,
    }]);
    assert_eq!(fixture.json()["overrides"], overrides);
    fixture.nook(&["run", "do it", "--wait"], 0);
    assert_eq!(fixture.agent.homes(), ["default"]);
    assert_eq!(accounts_of_runs(&fixture.details(1)), [None]);
}

#[test]
fn the_board_knows_from_the_start_that_a_variable_of_the_user_wins() {
    let fixture = Fixture::new("CLAUDE_CONFIG_DIR = \"/own\"\n");
    let _stop = StopDaemon(&fixture.home);
    fixture.add("work");
    fixture.nook(&["account", "use", "claude", "work"], 0);
    fixture.nook(&["daemon", "stop"], 0);

    let terminal = fixture.open(&[]);

    terminal.wait_for_text(LONG, "claude default  -");
}

#[test]
fn what_a_daemon_left_of_an_account_is_listed_and_can_be_removed() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let home = fixture.add("work");
    fixture.nook(&["daemon", "stop"], 0);
    // A daemon was killed while it removed the account, and the agent cannot sign out now.
    fixture.agent.will_not_sign_out();
    let list = fixture.home.nook_dir().join("accounts.toml");
    let there = fs::read_to_string(&list).expect("the list can be read");
    let marked = there + "unfinished = \"removing\"\n";
    fs::write(&list, marked).expect("the list can be written");

    let left = wait_until(LONG, || {
        let accounts = fixture.json()["accounts"].take();
        let left = accounts[1].clone();
        if left["name"] == "work" {
            Ok(left)
        } else {
            Err(accounts)
        }
    });
    assert_eq!(left["is_left_over"], true);
    let error = fixture.nook(&["account", "use", "claude", "work"], 1);
    assert!(error.contains("it can only be removed"), "{error}");
    let said = fixture.nook(&["account", "remove", "claude", "work"], 0);
    let warns = "Its login may stay valid if Nook cannot sign out of it.";
    assert!(said.contains(warns), "{said}");

    fixture.nook(&["account", "remove", "claude", "work", "--yes"], 0);
    assert!(!home.exists());
    assert_eq!(fixture.accounts(), [("default".to_owned(), true, 0)]);
}

#[test]
fn a_queued_resume_waits_for_a_removal_that_the_next_daemon_finishes() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let home = fixture.add("work");
    fixture.nook(&["account", "use", "claude", "work"], 0);
    fixture.agent.will_call(&[bash("echo x >> bad")]);
    fixture.nook(&["run", "do it"], 0);
    fixture.wait_for_state(1, "failed");
    fixture.nook(&["account", "use", "claude", "default"], 0);
    // Two others have the slots, so the resume waits until the next daemon starts.
    let never = wait_until_exists("never");
    fixture.agent.will_call(&[bash(&never)]);
    for id in 2..=3 {
        fixture.nook(&["run", "wait"], 0);
        fixture.wait_for_state(id, "running");
    }
    fixture.nook(&["task", "resume", "1"], 0);
    assert_eq!(fixture.details(1)["state"], "queued");
    fixture.nook(&["daemon", "stop"], 0);
    let list = fixture.home.nook_dir().join("accounts.toml");
    let there = fs::read_to_string(&list).expect("the list can be read");
    let marked = there + "unfinished = \"removing\"\n";
    fs::write(&list, marked).expect("the list can be written");

    fixture.nook(&["account", "list"], 0);

    let resumed = wait_until(LONG, || {
        let details = fixture.details(1);
        let is_over = details["state"] == "failed" || details["state"] == "error";
        if is_over { Ok(details) } else { Err(details) }
    });
    let why = "its last conversation began in the account \"work\", which was removed; retry the \
               task in a new conversation?";
    assert_eq!(resumed["reason"], why);
    assert!(!home.exists());
}

#[test]
fn an_account_is_added_and_chosen_in_the_terminal_ui() {
    let fixture = Fixture::new("");
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.open(&[]);
    terminal.wait_for_text(LONG, "claude  -");
    terminal.send(b"u");
    terminal.wait_for_text(LONG, "+ add an account");
    terminal.send(b"j\r");
    terminal.wait_for_text(LONG, "The name of the new account of Claude Code:");
    terminal.send(b"work\r");
    terminal.wait_for_text(LONG, "Paste code here >");
    terminal.send(b"no\r");
    terminal.wait_for_text(LONG, "no account was added: ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Usage and accounts");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "The name of the new account of Claude Code:");
    terminal.send(b"work\r");
    terminal.wait_for_text(LONG, "Paste code here >");
    terminal.send(b"yes\r");
    terminal.wait_for_text(LONG, "Added work.");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "New tasks use work.");
    terminal.wait_for_text(LONG, "claude work  -");

    fixture.nook(&["run", "do it", "--wait"], 0);
    let homes = fixture.homes();
    assert_eq!(fixture.agent.homes(), [homes[0].display().to_string()]);
    // Each account is asked for its usage with its own login.
    let asked = fixture.agent.asked_homes();
    assert!(asked.contains(&homes[0].display().to_string()), "{asked:?}");
}
