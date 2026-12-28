//! Tests of the accounts of `OpenCode`, with a fake one that keeps its logins and conversations in
//! one database, and that uses the database of the user unless it has a server of its own.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{LONG, StopDaemon, bash, wait_for_details};
use nook_test_support::{
    Cli, FakeCli, TempHome, Terminal, TerminalOptions, TestRepo, stderr_of, stdout_of, wait_until,
};
use serde_json::Value;

/// The arguments of an agent with a server of its own.
const STANDALONE: &str = "\"run\", \"--standalone\", \"--\", \"{prompt}\"";

/// The registered project `app`, whose only agent is the fake `OpenCode`, and a user who has a
/// login of their own.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    agent: FakeCli,
    /// The database that `opencode` uses in the terminal of the user.
    of_user: PathBuf,
}

impl Fixture {
    /// `kind` is the line of the agent with its kind, or nothing.
    fn new(kind: &str, args: &str) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), Cli::OpenCode);
        let environment = home.path().join("environment");
        let works = format!("echo x >> added; env > '{}'", environment.display());
        agent.will_call(&[bash(&works)]);
        // Only a program with this name signs in.
        let program = home.path().join("agent/opencode");
        for end in ["", ".body"] {
            let of = |path: &Path| format!("{}{end}", path.display());
            symlink(of(&agent.path()), of(&program)).expect("the link can be made");
        }
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\n{kind}command = \"{}\"\nargs = [{args}]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            program.display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let data = home.path().join(".local/share/opencode");
        fs::create_dir_all(&data).expect("the directory can be made");
        let of_user = data.join("opencode.db");
        fs::write(&of_user, "of the user\n").expect("the database can be written");
        Self {
            home,
            repo,
            agent,
            of_user,
        }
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

    fn begin_adding(&self, name: &str) -> Terminal {
        let size = TerminalOptions::default().size(40, 140);
        let command = self.command(&["account", "add", "opencode", name]);
        Terminal::spawn(command, &size)
    }

    /// Adds the account `name`, and returns its database.
    #[track_caller]
    fn add(&self, name: &str) -> PathBuf {
        let before = self.databases();
        let mut terminal = self.begin_adding(name);
        terminal.wait_for_text(LONG, "Paste code here >");
        terminal.send(b"yes\r");
        assert!(terminal.wait_for_exit(LONG).success());
        let mut databases = self.databases();
        databases.retain(|database| !before.contains(database));
        assert_eq!(databases.len(), 1, "{databases:?}");
        let database = databases.remove(0);
        // Nook ends the server of the sign-in only after it has told the user of the account.
        let server = database.with_file_name("state/opencode/service.json");
        wait_until(LONG, || {
            if server.exists() {
                Err(&server)
            } else {
                Ok(())
            }
        });
        database
    }

    /// The databases of the accounts that Nook has made and not deleted.
    fn databases(&self) -> Vec<PathBuf> {
        let homes = fs::read_dir(self.home.nook_dir().join("accounts"));
        let homes = homes.into_iter().flatten();
        homes
            .map(|home| home.expect("it can be read").path().join("opencode.db"))
            .collect()
    }

    /// The `task` of `nook status <id> --json` once its state is `state`.
    #[track_caller]
    fn wait_for_state(&self, id: u64, state: &str) -> Value {
        let status = || {
            let printed = self.nook(&["status", &id.to_string(), "--json"], 0);
            let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
            json["task"].take()
        };
        wait_for_details(LONG, &self.home, id, status, |details| {
            details["state"] == state
        })
    }
}

/// Every file below `dir` that has `secret` in it, which is in the login and in what the agent
/// prints when it signs in. The program that the daemon keeps there on macOS is no data.
fn files_with_secret(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).expect("the directory can be read") {
        let entry = entry.expect("the entry can be read");
        let (path, kind) = (entry.path(), entry.file_type().expect("it has a type"));
        if kind.is_dir() {
            found.extend(files_with_secret(&path));
        } else if kind.is_file() && entry.file_name() != "daemon-nook" {
            let bytes = fs::read(&path).expect("the file can be read");
            let has_it = bytes.windows(6).any(|it| it == b"secret");
            found.extend(has_it.then_some(path));
        }
    }
    found.sort();
    found
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("the file can be read")
}

/// Protects `docs/security-model.md#what-nook-protects`, "Nook never reads a login."
#[test]
fn each_task_works_in_the_database_of_its_account_and_that_of_the_user_stays_as_it_is() {
    let fixture = Fixture::new("kind = \"opencode\"\n", STANDALONE);
    let _stop = StopDaemon(&fixture.home);
    let databases = ["work", "private"].map(|name| fixture.add(name));
    // The server that a sign-in may have started was never that of the user.
    let states = databases.each_ref().map(|it| it.with_file_name("state"));
    let stops = states.map(|state| format!("stop {}", state.display()));
    assert_eq!(fixture.agent.services(), stops);

    for (id, name) in [(1, "work"), (2, "private")] {
        fixture.nook(&["account", "use", "opencode", name], 0);
        fixture.nook(&["run", &format!("task {id}")], 0);
        let details = fixture.wait_for_state(id, "passed");
        assert_eq!(details["agent_runs"][0]["account"]["name"], name);
        let environment = read(&fixture.home.path().join("environment"));
        let named = format!(
            "OPENCODE_DB={}\n",
            databases[usize::from(id == 2)].display()
        );
        assert!(environment.contains(&named), "{environment}");
        // Other tools that the agent runs keep their state there too.
        assert!(!environment.contains("XDG_STATE_HOME"), "{environment}");
        assert!(!environment.contains("secret"), "{environment}");
    }

    let named = databases.each_ref().map(|it| it.display().to_string());
    assert_eq!(fixture.agent.homes(), named);
    for (database, [own, other]) in databases.iter().zip([["1", "2"], ["2", "1"]]) {
        let text = read(database);
        assert!(text.contains(&format!("task {own}")), "{text}");
        assert!(!text.contains(&format!("task {other}")), "{text}");
    }
    assert_eq!(read(&fixture.of_user), "of the user\n");
    assert!(!fixture.home.path().join(".local/state/opencode").exists());

    // Who goes back to `default` works with their own login again.
    fixture.nook(&["account", "use", "opencode", "default"], 0);
    fixture.nook(&["run", "task 3"], 0);
    fixture.wait_for_state(3, "passed");
    assert!(read(&fixture.of_user).contains("task 3"));

    fixture.nook(&["account", "remove", "opencode", "private", "--yes"], 0);
    assert_eq!(fixture.databases(), [databases[0].clone()]);
    fixture.nook(&["daemon", "stop"], 0);
    assert_eq!(
        files_with_secret(&fixture.home.nook_dir()),
        [databases[0].clone()]
    );
}

#[test]
fn opencode_1_neither_signs_in_nor_works_with_an_added_account() {
    let fixture = Fixture::new("kind = \"opencode\"\n", STANDALONE);
    let _stop = StopDaemon(&fixture.home);
    let refused = "only OpenCode 2, the package `@opencode/cli`, keeps accounts apart, and this is \
                   version 1";
    fixture.agent.will_be_version("1.19.6");
    let mut terminal = fixture.begin_adding("work");
    assert!(!terminal.wait_for_exit(LONG).success());
    let printed = String::from_utf8_lossy(&terminal.output()).into_owned();
    assert!(printed.contains(refused), "{printed}");
    assert!(!printed.contains("Paste code here"), "{printed}");
    assert_eq!(fixture.databases(), Vec::<PathBuf>::new());

    // The user installs the other one only after they have added an account.
    fixture.agent.will_be_version("2.6.7");
    fixture.add("work");
    fixture.nook(&["account", "use", "opencode", "work"], 0);
    fixture.agent.will_be_version("1.19.6");
    fixture.nook(&["run", "do it"], 0);
    let details = fixture.wait_for_state(1, "error");
    let reason = details["reason"].as_str().expect("it has a reason");
    assert!(reason.contains("the account \"work\""), "{reason}");
    assert!(reason.contains(refused), "{reason}");
    assert_eq!(details["agent_runs"][0]["account"]["name"], "work");
    assert_eq!(fixture.agent.homes(), [""; 0]);

    fixture.agent.will_be_version("2.6.7");
    fixture.nook(&["task", "retry", "1"], 0);
    fixture.wait_for_state(1, "passed");
    assert_eq!(read(&fixture.of_user), "of the user\n");
}

/// Without a kind, Nook adds nothing to the arguments of an agent and checks nothing else.
#[test]
fn an_agent_that_can_reach_the_server_of_the_user_works_only_with_their_account() {
    let fixture = Fixture::new("", "\"run\", \"--\", \"{prompt}\"");
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "first"], 0);
    fixture.wait_for_state(1, "passed");
    let before = read(&fixture.of_user);
    assert!(before.starts_with("of the user\nsaid first\n"), "{before}");

    fixture.add("work");
    fixture.nook(&["account", "use", "opencode", "work"], 0);
    fixture.nook(&["run", "second"], 0);

    let details = fixture.wait_for_state(2, "error");
    let reason = details["reason"].as_str().expect("it has a reason");
    assert!(reason.contains("`--standalone` is missing"), "{reason}");
    assert_eq!(read(&fixture.of_user), before);
    assert_eq!(fixture.agent.homes(), ["default"]);
}
