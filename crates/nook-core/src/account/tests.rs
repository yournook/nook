//! The accounts without a daemon, with a fake agent that signs in and out.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_agent::Kind;
use nook_test_support::{
    TempHome, TestRepo, live_processes_in_group, run_until_stopped, wait_until, write_executable,
};
use tokio::task::spawn_blocking;
use tokio::time::{advance, pause, resume, timeout};

use super::event::AccountUsed;
use super::file::Unfinished;
use super::sign_in::SigningIn;
use super::{
    AccountId, AccountKey, AccountName, AccountReport, Accounts, DEFAULT, Home, Obstacle, Override,
    Purpose, QUESTION_POLL, Script, Wanted,
};
use crate::Error;
use crate::environment::Environment;
use crate::paths::NookDir;
use crate::protocol::Response;
use crate::resume::Conversation;
use crate::supervisor::Supervisor;
use crate::terminal::TerminalSize;
use crate::usage::{Asker, Finding, Meter};

const LONG: Duration = Duration::from_secs(30);

/// What the agent prints when it signs in and out, and what it stores. It must be nowhere else.
const SECRET: &str = "s3cret";

/// Signs in if it is told `yes`, and signs out unless there is a file `stays`. If there is a
/// file `hangs`, it signs out never. It writes down how it was started.
const AGENT: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$*|$CLAUDE_CONFIG_DIR|$ANTHROPIC_API_KEY|$FROM_PROJECT|$PWD" >> "$dir/calls"
case "$*" in
"auth login")
    printf 's3cret, yes? '
    read -r answer
    [ "$answer" = yes ] || exit 3
    echo s3cret > "$CLAUDE_CONFIG_DIR/.credentials.json" ;;
"auth logout")
    if [ -e "$dir/hangs" ]; then
        echo $$ > "$dir/pid"
        {hang}
    fi
    echo s3cret >&2
    [ -e "$dir/stays" ] && exit 4
    rm "$CLAUDE_CONFIG_DIR/.credentials.json" ;;
*) exit 5 ;;
esac
"#;

struct Fixture {
    accounts: Accounts,
    nook: NookDir,
    environment: Environment,
    home: TempHome,
}

fn claude() -> Kind {
    "claude-code".parse().unwrap()
}

fn codex() -> Kind {
    "codex".parse().unwrap()
}

fn name(name: &str) -> AccountName {
    name.parse().unwrap()
}

fn text(error: &Error) -> String {
    crate::error::describe(error)
}

impl Fixture {
    fn new() -> Self {
        Self::with(&[])
    }

    /// The login shell also sets `variables`. No project is registered, so the agent is the
    /// program that people have installed.
    fn with(variables: &[(&str, &str)]) -> Self {
        let home = TempHome::new();
        let agent = AGENT.replace("{hang}", &run_until_stopped());
        write_executable(&home.path().join("claude"), &agent);
        let nook = NookDir::new(home.nook_dir());
        fs::create_dir_all(nook.root()).unwrap();
        let path = format!("{}:/usr/bin:/bin", home.path().display());
        let user = home.path().display().to_string();
        let own = [("PATH", path.as_str()), ("HOME", user.as_str())];
        let environment = Environment::from_iter(own.into_iter().chain(variables.iter().copied()));
        Self {
            accounts: Accounts::new(nook.clone(), environment.clone()),
            nook,
            environment,
            home,
        }
    }

    /// The same as a later daemon finds it.
    fn again(self) -> Self {
        Self {
            accounts: Accounts::new(self.nook.clone(), self.environment.clone()),
            ..self
        }
    }

    /// Registers a project whose agent has this `kind` and is `command`, with this `[env]`.
    fn register(&self, project: &str, kind: &str, command: &str, env: &str) {
        self.register_all(project, &[(kind, command)], env);
    }

    /// The same with several agents, each with its kind and its command.
    fn register_all(&self, project: &str, agents: &[(&str, &str)], env: &str) {
        let repo = TestRepo::init(self.home.path().join(project));
        let agents = agents.iter().enumerate().map(|(nr, (kind, command))| {
            format!(
                "[[agent]]\nname = \"agent-{nr}\"\nkind = \"{kind}\"\ncommand = \"{command}\"\n\
                 args = [\"{{prompt}}\"]\n"
            )
        });
        let agents: String = agents.collect();
        repo.write_nook_toml(&format!(
            "{agents}[[gate]]\nname = \"test\"\ncommand = \"true\"\n[env]\n{env}\n"
        ));
        repo.commit("initial commit");
        self.home.register_project(project, repo.path());
    }

    /// Adds an account of Claude Code, whose user answers `answer` to the agent.
    async fn sign_in(&self, account: &str, answer: &str) -> Result<AccountKey, Error> {
        let size = TerminalSize::DEFAULT;
        let (signing_in, sign_in) = self.accounts.sign_in(claude(), name(account), size)?;
        let SigningIn {
            attachment,
            outcome,
        } = signing_in;
        attachment.keyboard.send(format!("{answer}\n").into()).await;
        let supervisor = Supervisor::new();
        let ((), added) = tokio::join!(sign_in.run(&supervisor), outcome.added());
        { added.map(|account| account.key) }.map_err(|it| it.error)
    }

    async fn add(&self, account: &str) -> AccountKey {
        self.sign_in(account, "yes").await.unwrap()
    }

    fn home_of(&self, key: AccountKey) -> PathBuf {
        self.nook.account_home(key.id.unwrap())
    }

    /// The names of the accounts of Claude Code that clients see. The chosen one has a `*`, and
    /// one that is left over a `?`.
    fn names(&self) -> Vec<String> {
        let list = self.accounts.watch().borrow().clone();
        let mark = |account: &AccountReport| match (account.is_chosen, account.is_left_over) {
            (true, false) => "*",
            (false, true) => "?",
            (false, false) => "",
            (true, true) => "*?",
        };
        { list.of(claude()) }
            .map(|account| format!("{}{}", account.name, mark(account)))
            .collect()
    }

    /// How many homes are there.
    fn homes(&self) -> usize {
        let homes = fs::read_dir(self.nook.root().join("accounts"));
        homes.map_or(0, Iterator::count)
    }

    /// How the agent was started.
    fn calls(&self) -> Vec<String> {
        let calls = fs::read_to_string(self.home.path().join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }

    fn mark(&self, file: &str) {
        fs::write(self.home.path().join(file), "").unwrap();
    }

    /// Begins work for a new conversation, and returns the variables and the account of it.
    async fn begin(
        &self,
        environment: &Environment,
    ) -> (BTreeMap<String, String>, Option<AccountUsed>) {
        let in_use = self.accounts.begin(claude(), Wanted::Chosen, environment);
        let in_use = in_use.await.unwrap();
        (in_use.variables.clone(), in_use.used.clone())
    }
}

fn conversation(account: Option<AccountUsed>) -> Conversation {
    Conversation {
        agent: "main".to_owned(),
        kind: Some(claude()),
        session: "0a218508".to_owned(),
        transcript: None,
        account,
    }
}

fn used(key: AccountKey, account: &str) -> AccountUsed {
    AccountUsed {
        id: key.id.unwrap(),
        name: name(account),
    }
}

#[test]
fn a_name_is_short_and_has_only_what_a_row_can_show() {
    for good in [
        "a",
        "work",
        "Ümit 2",
        "me@example.org",
        "a-b_c.d+e",
        &"x".repeat(20),
    ] {
        assert_eq!(good.parse::<AccountName>().unwrap().as_str(), good);
    }
    assert_eq!(name("  work ").as_str(), "work");
    for (bad, why) in [
        ("", "it is blank"),
        ("  ", "it is blank"),
        (&*"x".repeat(21), "more than 20 characters"),
        ("a/b", "use only letters"),
        ("a\nb", "use only letters"),
        ("a\x1b", "use only letters"),
        (DEFAULT, "without Nook"),
    ] {
        let refused = bad.parse::<AccountName>().unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
}

#[test]
fn an_id_has_one_form_because_it_names_a_directory() {
    let id = AccountId::try_from("00c0ffee".to_owned()).unwrap();
    assert_eq!(id.to_string(), "00c0ffee");
    for bad in [
        "",
        "c0ffee",
        "00C0FFEE",
        "+0c0ffee",
        "../c0ffe",
        "000c0ffee",
    ] {
        AccountId::try_from(bad.to_owned()).unwrap_err();
    }
}

#[tokio::test]
async fn a_new_account_has_a_private_home_that_shares_only_the_settings() {
    let fixture = Fixture::with(&[("ANTHROPIC_API_KEY", "key of the user")]);
    let default = fixture.home.path().join(".claude");
    fs::create_dir_all(default.join("skills")).unwrap();
    for file in [
        "settings.json",
        ".credentials.json",
        ".claude.json",
        "history.jsonl",
    ] {
        fs::write(default.join(file), "of the user").unwrap();
    }

    let key = fixture.add("work").await;

    assert_eq!(fixture.names(), ["default*", "work"]);
    let home = fixture.home_of(key);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&home), 0o700);
    assert_eq!(mode(home.parent().unwrap()), 0o700);
    let entries = fs::read_dir(&home).unwrap().map(|entry| entry.unwrap());
    let mut names: Vec<_> = entries
        .map(|entry| (entry.file_name(), entry.path().is_symlink()))
        .collect();
    names.sort();
    let expected = [
        (".credentials.json", false),
        ("settings.json", true),
        ("skills", true),
    ];
    assert_eq!(
        names,
        expected.map(|(name, is_link)| (name.into(), is_link))
    );
    // The agent signs in in the home, and the key of the user does not get in the way.
    let real = fs::canonicalize(&home).unwrap();
    let calls = fixture.calls();
    let [call] = &calls[..] else {
        panic!("{calls:?}");
    };
    let start = format!("auth login|{}|||", home.display());
    assert!(call.starts_with(&start), "{call}");
    assert!(call.ends_with(&*real.to_string_lossy()), "{call}");
    // Nothing of the login, and no name in the path.
    let written = fs::read_to_string(fixture.nook.accounts_file()).unwrap();
    assert!(!written.contains(SECRET), "{written}");
    assert!(!home.display().to_string().contains("work"));
}

#[tokio::test]
async fn a_home_keeps_what_it_has_and_gets_settings_that_come_later() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    let (home, default) = (fixture.home_of(key), fixture.home.path().join(".claude"));
    fs::create_dir_all(&default).unwrap();
    fs::write(home.join("CLAUDE.md"), "own").unwrap();
    fs::write(default.join("CLAUDE.md"), "of the user").unwrap();
    fs::write(default.join("settings.json"), "{}").unwrap();
    // The agent says what is wrong with settings that nobody can look up.
    symlink("skills", default.join("skills")).unwrap();

    fixture.begin(&fixture.environment).await;
    let skills = fs::read_link(home.join("skills")).unwrap();
    assert_eq!(skills, default.join("skills"));
    // The link is there already.
    fixture.begin(&fixture.environment).await;

    assert_eq!(fs::read_to_string(home.join("CLAUDE.md")).unwrap(), "own");
    let link = fs::read_link(home.join("settings.json")).unwrap();
    assert_eq!(link, default.join("settings.json"));
}

#[tokio::test]
async fn a_sign_in_that_fails_leaves_nothing_and_does_not_say_what_was_printed() {
    let fixture = Fixture::new();

    let error = text(&fixture.sign_in("work", "no").await.unwrap_err());

    let expected = "no account was added: `claude auth login` exited with code 3";
    assert_eq!(error, expected);
    assert_eq!(fixture.names(), ["default*"]);
    assert_eq!(fixture.homes(), 0);
    // The name is free again.
    fixture.add("work").await;
    assert_eq!(fixture.names(), ["default*", "work"]);
}

/// What the terminal shows until it has `expected`.
async fn until_shown(signing_in: &mut SigningIn, expected: &str) {
    let (mut recording, mut shown) = (Vec::new(), String::new());
    while !shown.contains(expected) {
        let part = signing_in.attachment.next().await.unwrap();
        recording.extend(part.expect("the sign-in goes on"));
        shown.clear();
        for line in recording.split(|&byte| byte == b'\n') {
            if let Ok(Response::SessionOutput(output)) = serde_json::from_slice(line) {
                shown += &String::from_utf8_lossy(&output.bytes);
            }
        }
    }
}

#[tokio::test]
async fn a_client_that_leaves_cancels_the_sign_in() {
    let fixture = Fixture::new();
    let size = TerminalSize::DEFAULT;
    let begun = fixture.accounts.sign_in(claude(), name("work"), size);
    let (mut signing_in, sign_in) = begun.unwrap();
    // It is no account before somebody has signed in, but the name is taken.
    assert_eq!(fixture.names(), ["default*"]);
    let twice = fixture.accounts.sign_in(claude(), name("work"), size);
    let twice = text(&twice.unwrap_err());
    let why = "adding or removing another account \"work\" of Claude Code is not over yet; try \
               again in a moment, or remove it if it is still listed";
    assert_eq!(twice, why);

    let leaves = async {
        until_shown(&mut signing_in, "yes? ").await;
        drop(signing_in);
    };
    let supervisor = Supervisor::new();
    tokio::join!(sign_in.run(&supervisor), leaves);

    assert_eq!(fixture.names(), ["default*"]);
    assert_eq!(fixture.homes(), 0);
}

#[tokio::test]
async fn a_sign_in_in_which_nothing_happens_ends_after_15_minutes() {
    let fixture = Fixture::new();
    let begun = fixture
        .accounts
        .sign_in(claude(), name("work"), TerminalSize::DEFAULT);
    let (mut signing_in, sign_in) = begun.unwrap();
    let supervisor = Supervisor::new();
    let waits = async {
        until_shown(&mut signing_in, "yes? ").await;
        pause();
        advance(Duration::from_mins(15)).await;
        resume();
        signing_in.outcome.added().await
    };

    let ((), added) = tokio::join!(sign_in.run(&supervisor), waits);

    let not_added = added.unwrap_err();
    assert!(!not_added.says_why);
    let error = text(&not_added.error);
    let expected = "nothing happened in `claude auth login` for 900s";
    assert!(error.ends_with(expected), "{error}");
}

#[tokio::test]
async fn a_daemon_that_stops_leaves_the_sign_in_to_the_next_one() {
    let fixture = Fixture::new();
    let begun = fixture
        .accounts
        .sign_in(claude(), name("work"), TerminalSize::DEFAULT);
    let (mut signing_in, sign_in) = begun.unwrap();
    let supervisor = Supervisor::new();
    let stops = async {
        until_shown(&mut signing_in, "yes? ").await;
        supervisor.shutdown_after(async {}).await.unwrap();
        signing_in.outcome.added().await.unwrap_err();
    };
    tokio::join!(sign_in.run(&supervisor), stops);
    assert_eq!(fixture.homes(), 1);

    let next = fixture.again();
    let unfinished = next.accounts.unfinished();
    assert_eq!(unfinished.len(), 1);
    // What a client begins meanwhile is not touched, and not taken over.
    let size = TerminalSize::DEFAULT;
    let _other = next
        .accounts
        .sign_in(claude(), name("other"), size)
        .unwrap();
    assert_eq!(next.accounts.unfinished().len(), 0);
    next.accounts.clone().finish(unfinished).await;

    assert_eq!(next.homes(), 1);
    assert_eq!(next.names(), ["default*"]);
}

#[tokio::test]
async fn a_kind_whose_login_nobody_knows_gets_no_account() {
    let fixture = Fixture::new();
    let kind = "opencode".parse().unwrap();
    let begun = fixture
        .accounts
        .sign_in(kind, name("work"), TerminalSize::DEFAULT);
    let error = text(&begun.unwrap_err());
    assert!(error.contains("more than one login"), "{error}");
    assert!(!fixture.nook.accounts_file().exists());
}

/// Writes the fake agent also to `command` in a directory `dir` of its own, where it writes down
/// how it was started, and returns its path.
fn another_agent(fixture: &Fixture, dir: &str, command: &str) -> String {
    let dir = fixture.home.path().join(dir);
    fs::create_dir_all(&dir).unwrap();
    write_executable(&dir.join(command), AGENT);
    dir.join(command).display().to_string()
}

/// How the agents in the directory `dir` were started.
fn calls_in(fixture: &Fixture, dir: &str) -> Vec<String> {
    let calls = fs::read_to_string(fixture.home.path().join(dir).join("calls"));
    let calls = calls.unwrap_or_default();
    calls.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn a_script_of_the_user_never_signs_in_or_out() {
    let fixture = Fixture::new();
    let script = another_agent(&fixture, "own", "claude-2");
    fixture.register("app", "claude-code", &script, "FROM_PROJECT = \"yes\"");

    // One sign-in works, one does not, and the account of the first one goes again.
    let key = fixture.add("work").await;
    fixture.sign_in("other", "no").await.unwrap_err();
    fixture.accounts.remove(key, false).await.unwrap();

    assert_eq!(calls_in(&fixture, "own"), [""; 0]);
    let calls = fixture.calls();
    let parts = calls.iter().map(|call| {
        let parts: Vec<_> = call.split('|').collect();
        (parts[0], parts[3])
    });
    let expected = ["auth login", "auth login", "auth logout", "auth logout"];
    assert!(parts.eq(expected.map(|args| (args, ""))), "{calls:?}");
}

#[tokio::test]
async fn the_first_agent_with_the_name_of_the_program_signs_in_with_its_environment() {
    let fixture = Fixture::new();
    let script = another_agent(&fixture, "own", "claude-2");
    let agent = another_agent(&fixture, "bin", "claude");
    fixture.register("script", "claude-code", &script, "");
    // This one is in the worktree of a task, so it is nowhere else.
    fixture.register("worktree", "claude-code", "bin/claude", "");
    let env = "FROM_PROJECT = \"yes\"\nANTHROPIC_API_KEY = \"key\"";
    fixture.register("app", "claude-code", &agent, env);
    fixture.register("later", "claude-code", "claude", "");

    let key = fixture.add("work").await;

    let start = format!("auth login|{}||yes|", fixture.home_of(key).display());
    let calls = calls_in(&fixture, "bin");
    assert!(
        calls.len() == 1 && calls[0].starts_with(&start),
        "{calls:?}"
    );
    assert_eq!(calls_in(&fixture, "own"), [""; 0]);
    assert_eq!(fixture.calls(), [""; 0]);
}

#[tokio::test]
async fn nobody_signs_in_or_out_if_the_program_is_not_there() {
    let fixture = Fixture::new();
    let script = another_agent(&fixture, "own", "claude-2");
    fixture.register("app", "claude-code", &script, "");
    let key = fixture.add("work").await;
    let nowhere = BTreeMap::from([("PATH".to_owned(), "/nowhere".to_owned())]);
    let environment = fixture.environment.with_overrides(&nowhere);
    let fixture = Fixture {
        environment,
        ..fixture
    };
    let fixture = fixture.again();

    let error = text(&fixture.sign_in("other", "yes").await.unwrap_err());
    let why = "no account was added: could not start `claude auth login`, and only the program \
               claude itself signs in and out: ";
    assert!(error.starts_with(why), "{error}");
    assert_eq!(fixture.names(), ["default*", "work"]);
    assert_eq!(fixture.homes(), 1);

    let error = text(&fixture.accounts.remove(key, false).await.unwrap_err());
    let why = "the account stays, because signing out failed: could not start `claude auth \
               logout`, and only the program claude itself signs in and out: ";
    assert!(error.starts_with(why), "{error}");
    assert_eq!(fixture.names(), ["default*", "work"]);
    assert_eq!(calls_in(&fixture, "own"), [""; 0]);
}

#[tokio::test]
async fn new_agents_use_the_chosen_account_and_default_names_no_home() {
    let fixture = Fixture::new();
    let none = (BTreeMap::new(), None);
    assert_eq!(fixture.begin(&fixture.environment).await, none);
    assert!(!fixture.nook.accounts_file().exists());
    let key = fixture.add("work").await;
    assert_eq!(
        fixture.begin(&fixture.environment).await,
        none,
        "adding is not choosing"
    );

    fixture.accounts.choose(key).unwrap();

    assert_eq!(fixture.names(), ["default", "work*"]);
    let home = fixture.home_of(key).display().to_string();
    let variables = BTreeMap::from([("CLAUDE_CONFIG_DIR".to_owned(), home)]);
    let work = (variables, Some(used(key, "work")));
    assert_eq!(fixture.begin(&fixture.environment).await, work);
    // The other kind has a choice of its own.
    let other = fixture
        .accounts
        .begin(codex(), Wanted::Chosen, &fixture.environment);
    assert_eq!(other.await.unwrap().used, None);

    // Another daemon reads the same.
    let next = fixture.again();
    assert_eq!(next.begin(&next.environment).await, work);
    next.accounts.choose(claude().into()).unwrap();
    assert_eq!(next.names(), ["default*", "work"]);
    assert_eq!(next.begin(&next.environment).await, none);
}

#[tokio::test]
async fn a_conversation_goes_on_only_in_its_own_account() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    let of_work = conversation(Some(used(key, "work")));
    let begin = |conversation, environment| {
        fixture
            .accounts
            .begin(claude(), Wanted::Of(conversation), environment)
    };
    let check = |env| fixture.accounts.check(Some(&of_work), env);
    let none = BTreeMap::new();

    let account = begin(&of_work, &fixture.environment).await.unwrap();
    assert_eq!(account.used, Some(used(key, "work")));
    let home = Home {
        own: fixture.home_of(key),
        default: fixture.home.path().join(".claude"),
        shared: claude().login().unwrap().shared,
    };
    assert_eq!(account.home, Some(home));
    drop(account);
    assert_eq!(check(&none), Ok(()));
    fixture.accounts.choose(key).unwrap();
    let of_default = conversation(None);
    let account = begin(&of_default, &fixture.environment).await.unwrap();
    assert_eq!((&account.used, &account.home), (&None, &None));
    assert_eq!(fixture.accounts.check(Some(&of_default), &none), Ok(()));
    assert_eq!(fixture.accounts.check(None, &none), Ok(()));

    // Something else would decide about its login. The name is the one that it has now.
    fixture.accounts.rename(key, name("company")).unwrap();
    let env = BTreeMap::from([("ANTHROPIC_API_KEY".to_owned(), "key".to_owned())]);
    let why = "it needs the account \"company\", but ANTHROPIC_API_KEY in its environment decides \
               about the login";
    let in_the_way = |is_being_removed| Obstacle::Overridden {
        variable: "ANTHROPIC_API_KEY",
        name: name("company"),
        is_being_removed,
    };
    assert_eq!(check(&env), Err(in_the_way(false)));
    let decided = fixture.environment.with_overrides(&env);
    assert_eq!(text(&begin(&of_work, &decided).await.unwrap_err()), why);

    fixture.accounts.remove(key, false).await.unwrap();
    let why = "its last conversation began in the account \"work\", which was removed";
    assert_eq!(check(&none), Err(Obstacle::Lasting(why.to_owned())));
    let refused = begin(&of_work, &fixture.environment).await.unwrap_err();
    assert_eq!(text(&refused), why);
}

#[tokio::test]
async fn a_login_that_the_user_has_set_wins_and_the_list_says_so() {
    let fixture = Fixture::with(&[("ANTHROPIC_AUTH_TOKEN", SECRET), ("CODEX_API_KEY", "")]);
    // No agent of this one is asked for its usage, but it gets the account all the same.
    let env = "CLAUDE_CONFIG_DIR = \"/own\"";
    fixture.register("app", "claude-code", "bin/claude", env);
    fixture.register("web", "claude-code", "claude", "OTHER = \"1\"");
    assert_eq!(fixture.accounts.watch().borrow().overrides, []);

    // Clients know it as soon as there is a choice.
    let key = fixture.add("work").await;
    let list = fixture.accounts.watch().borrow().clone();
    fixture.accounts.choose(key).unwrap();
    let begun = fixture.begin(&fixture.environment).await;
    assert_eq!(begun, (BTreeMap::new(), None));

    let said: Vec<_> = list.overrides.iter().map(Override::describe).collect();
    let expected = [
        "The choice has no effect: ANTHROPIC_AUTH_TOKEN in your login shell decides about the \
         login of Claude Code.",
        "The choice has no effect in app: CLAUDE_CONFIG_DIR in its [env] decides about the login \
         of Claude Code.",
    ];
    assert_eq!(said, expected);
    let again = fixture.accounts.look_again().unwrap();
    assert_eq!(again.overrides, list.overrides);
    assert!(!serde_json::to_string(&list).unwrap().contains(SECRET));
}

#[test]
fn the_login_shell_is_named_only_for_the_projects_where_it_counts() {
    let (key, token) = ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN");
    let shell = |projects: Option<&str>, variable: &str| {
        let scope = projects.map_or_default(|projects| format!(" in {projects}"));
        format!(
            "The choice has no effect{scope}: {variable} in your login shell decides about the \
             login of Claude Code."
        )
    };
    let own = |projects: &str, whose: &str| {
        format!(
            "The choice has no effect in {projects}: ANTHROPIC_API_KEY in {whose} [env] decides \
             about the login of Claude Code."
        )
    };
    let (nothing, no_key) = (String::new(), format!("{key} = \"\""));
    let neither = format!("{no_key}\n{token} = \"\"");
    let other_key = format!("{key} = \"1\"\n{token} = \"\"");
    for (projects, expected) in [
        (vec![], vec![shell(None, key)]),
        (vec![&nothing, &nothing], vec![shell(None, key)]),
        (
            vec![&no_key, &nothing],
            vec![shell(Some("p0"), token), shell(Some("p1"), key)],
        ),
        (vec![&neither, &nothing], vec![shell(Some("p1"), key)]),
        (vec![&nothing, &neither], vec![shell(Some("p0"), key)]),
        (vec![&neither], vec![]),
        // The value of the project takes the place of that of the login shell.
        (
            vec![&other_key, &nothing],
            vec![shell(Some("p1"), key), own("p0", "its")],
        ),
        // One sentence has all projects for which the same is true.
        (
            vec![&no_key, &nothing, &other_key, &nothing, &no_key, &other_key],
            vec![
                shell(Some("p0, p4"), token),
                shell(Some("p1, p3"), key),
                own("p2, p5", "their"),
            ],
        ),
    ] {
        let fixture = Fixture::with(&[(key, SECRET), (token, SECRET)]);
        for (nr, env) in projects.iter().enumerate() {
            fixture.register(&format!("p{nr}"), "claude-code", "claude", env);
        }
        let list = fixture.accounts.look_again().unwrap();
        let said: Vec<_> = list.doubts(claude()).collect();
        assert_eq!(said, expected, "{projects:?}");
    }
}

#[test]
fn a_sentence_names_at_most_three_projects_and_the_list_has_all() {
    let projects = |count: usize| -> Vec<_> { (1..=count).map(|nr| format!("p{nr}")).collect() };
    for (count, named) in [
        (1, "p1"),
        (3, "p1, p2, p3"),
        (4, "p1, p2, p3, and 1 more"),
        (9, "p1, p2, p3, and 6 more"),
    ] {
        let variable = Override {
            kind: claude(),
            variable: "A_KEY".to_owned(),
            projects: Some(projects(count)),
            is_from_shell: true,
        };
        let says = format!("The choice has no effect in {named}: A_KEY in your login shell");
        assert!(variable.describe().starts_with(&says), "{variable:?}");
        let script = Script {
            kind: claude(),
            command: "own".to_owned(),
            projects: projects(count),
        };
        let says = format!("The choice may have no effect in {named}: Claude Code runs there");
        assert!(script.describe().starts_with(&says), "{script:?}");
    }

    let fixture = Fixture::with(&[("ANTHROPIC_API_KEY", SECRET)]);
    for project in projects(9) {
        fixture.register(&project, "claude-code", "claude", "");
    }
    fixture.register(
        "without",
        "claude-code",
        "claude",
        "ANTHROPIC_API_KEY = \"\"",
    );
    let list = fixture.accounts.look_again().unwrap();
    let [only] = &list.overrides[..] else {
        panic!("{:?}", list.overrides);
    };
    assert_eq!(only.projects, Some(projects(9)));
}

#[test]
fn every_agent_of_a_project_counts_for_the_scripts_and_each_command_once() {
    let fixture = Fixture::new();
    let (own, claude_code) = ("/own/agent-2", "claude-code");
    let agents = [
        (claude_code, "claude"),
        (claude_code, own),
        (claude_code, "claude-3"),
        (claude_code, own),
        ("codex", own),
    ];
    fixture.register_all("app", &agents, "");
    fixture.register_all("web", &agents[..2], "");

    let list = fixture.accounts.look_again().unwrap();

    let found = list.scripts.iter();
    let found = found.map(|it| (it.kind, it.command.as_str(), it.projects.join(" ")));
    let expected = [
        (claude(), own, "app web".to_owned()),
        (claude(), "claude-3", "app".to_owned()),
        (codex(), own, "app".to_owned()),
    ];
    assert_eq!(found.collect::<Vec<_>>(), expected);
}

#[test]
fn a_command_with_another_name_may_choose_the_login_itself() {
    let fixture = Fixture::new();
    for (project, kind, command) in [
        ("app", "claude-code", "/own/agent-2"),
        ("installed", "claude-code", "claude"),
        ("web", "claude-code", "/own/agent-2"),
        ("absolute", "claude-code", "/own/claude"),
        ("worktree", "claude-code", "bin/claude"),
        ("shop", "claude-code", "claude-3"),
        ("of-codex", "codex", "/own/agent-2"),
    ] {
        fixture.register(project, kind, command, "");
    }

    let list = fixture.accounts.look_again().unwrap();

    let script = |kind, command: &str, projects: &[&str]| Script {
        kind,
        command: command.to_owned(),
        projects: projects.iter().map(|it| (*it).to_owned()).collect(),
    };
    let expected = [
        script(claude(), "/own/agent-2", &["app", "web"]),
        script(claude(), "claude-3", &["shop"]),
        script(codex(), "/own/agent-2", &["of-codex"]),
    ];
    assert_eq!(list.scripts, expected);
    let said: Vec<_> = list.doubts(codex()).collect();
    let expected = "The choice may have no effect in of-codex: Codex runs there through agent-2, \
                    which may choose the login itself.";
    assert_eq!(said, [expected]);
}

#[tokio::test]
async fn a_file_that_cannot_be_read_stops_new_agents_and_the_clients_know_why() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    let file = fixture.nook.accounts_file();
    let good = fs::read(&file).unwrap();
    fs::write(&file, "account = 7").unwrap();

    let begun = fixture
        .accounts
        .begin(claude(), Wanted::Chosen, &fixture.environment);
    assert!(text(&begun.await.unwrap_err()).contains("accounts.toml"));
    // Nobody says that a conversation is lost.
    let of_work = conversation(Some(used(key, "work")));
    let checked = fixture.accounts.check(Some(&of_work), &BTreeMap::new());
    let Err(Obstacle::Now(why)) = checked else {
        panic!("{checked:?}");
    };
    assert!(why.contains("accounts.toml"), "{why}");
    assert_eq!(
        fixture.accounts.lasting(&of_work, &fixture.environment),
        None
    );
    let error = text(&fixture.accounts.look_again().unwrap_err());
    assert!(error.contains("accounts.toml"), "{error}");
    let seen = fixture.accounts.watch().borrow().clone();
    assert_eq!(seen.problem, Some(error));
    assert_eq!(fixture.accounts.unfinished().len(), 0);
    assert_eq!(fs::read_to_string(&file).unwrap(), "account = 7");
    let fixture = fixture.again();
    assert_eq!(fixture.names(), [""; 0]);
    assert!(
        fixture.accounts.may_have_news(),
        "somebody may have repaired it"
    );

    fs::write(&file, good).unwrap();
    assert_eq!(fixture.accounts.look_again().unwrap().problem, None);
    // A choice of an account that is gone is no choice of the default one.
    let text_of = fs::read_to_string(&file).unwrap();
    let (chosen, _) = text_of.split_once("[[account]]").unwrap();
    fs::write(&file, chosen).unwrap();
    let begun = fixture
        .accounts
        .begin(claude(), Wanted::Chosen, &fixture.environment);
    let error = text(&begun.await.unwrap_err());
    assert!(error.contains("is not there anymore"), "{error}");
    assert!(
        error.contains("take the line claude-code out of [chosen]"),
        "{error}"
    );
}

#[test]
fn only_a_file_that_is_not_there_means_that_there_are_no_accounts() {
    let fixture = Fixture::new();
    assert_eq!(fixture.accounts.look_again().unwrap().problem, None);
    // It is there and cannot be read, which root could with a file without permissions.
    fs::create_dir_all(fixture.nook.accounts_file()).unwrap();
    let error = text(&fixture.accounts.look_again().unwrap_err());
    assert!(error.contains("could not read"), "{error}");
    assert!(error.contains("accounts.toml"), "{error}");
}

#[tokio::test]
async fn an_account_can_get_another_name_but_not_that_of_another_one() {
    let fixture = Fixture::new();
    let work = fixture.add("work").await;
    let own = fixture.add("own").await;
    let home = fixture.home_of(work);

    fixture.accounts.rename(work, name("company")).unwrap();
    // A name that stays is no conflict with itself.
    fixture.accounts.rename(work, name("company")).unwrap();

    assert_eq!(fixture.names(), ["default*", "company", "own"]);
    assert!(home.is_dir());
    let taken = fixture.accounts.rename(work, name("own")).unwrap_err();
    assert!(text(&taken).contains("already"));
    // The same name for the other kind is no conflict.
    let of_codex = fixture
        .accounts
        .sign_in(codex(), name("own"), TerminalSize::DEFAULT);
    let _signing_in = of_codex.unwrap();
    let default = fixture.accounts.rename(claude().into(), name("mine"));
    let refused = text(&default.unwrap_err());
    let why = "the account \"default\" cannot be renamed, because it is the login that Claude \
               Code has without Nook";
    assert_eq!(refused, why);

    fixture.accounts.remove(own, false).await.unwrap();
    for refused in [
        fixture.accounts.rename(own, name("again")),
        fixture.accounts.choose(own),
    ] {
        assert_eq!(
            text(&refused.unwrap_err()),
            "the account is not there anymore"
        );
    }
}

#[tokio::test]
async fn removing_signs_out_and_deletes_the_home_but_not_what_it_shares() {
    let fixture = Fixture::new();
    let skill = fixture.home.path().join(".claude/skills/a");
    fs::create_dir_all(&skill).unwrap();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    let home = fixture.home_of(key);

    fixture.accounts.remove(key, false).await.unwrap();

    let calls = fixture.calls();
    let expected = format!("auth logout|{}|", home.display());
    assert!(calls[1].starts_with(&expected), "{calls:?}");
    assert_eq!(fixture.homes(), 0);
    assert!(skill.is_dir());
    assert_eq!(fixture.names(), ["default*"]);
    let begun = fixture.begin(&fixture.environment).await;
    assert_eq!(begun, (BTreeMap::new(), None));
    for gone in [key, claude().into()] {
        fixture.accounts.remove(gone, false).await.unwrap_err();
    }
}

#[tokio::test]
async fn an_account_whose_agent_does_not_sign_out_stays_unless_the_user_insists() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    fixture.mark("stays");

    let error = text(&fixture.accounts.remove(key, false).await.unwrap_err());

    let expected = "the account stays, because signing out failed: `claude auth logout` exited \
                    with code 4; `nook account remove --without-sign-out` deletes it all the same";
    assert_eq!(error, expected);
    assert_eq!(fixture.names(), ["default", "work*"]);
    assert!(fixture.home_of(key).join(".credentials.json").exists());

    let before = fixture.calls().len();
    fixture.accounts.remove(key, true).await.unwrap();
    assert_eq!(fixture.calls().len(), before, "it was not asked again");
    assert_eq!(fixture.names(), ["default*"]);
    assert_eq!(fixture.homes(), 0);
}

#[tokio::test]
async fn a_change_that_was_made_is_no_failure_if_the_projects_cannot_be_read() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fs::write(fixture.nook.projects_file(), "no table").unwrap();
    fixture.accounts.look_again().unwrap_err();

    fixture.accounts.choose(key).unwrap();

    assert_eq!(fixture.accounts.after_change().chosen(claude()), key);
}

#[tokio::test]
async fn why_nobody_could_sign_out_is_said_also_if_the_account_cannot_be_kept() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    let file = fixture.nook.accounts_file();
    let agent = format!(
        "#!/bin/sh\necho 'account = 7' > '{}'\nexit 4\n",
        file.display()
    );
    write_executable(&fixture.home.path().join("claude"), &agent);

    let error = text(&fixture.accounts.remove(key, false).await.unwrap_err());

    assert!(error.contains("exited with code 4"), "{error}");
    assert!(error.contains("could not keep it: invalid "), "{error}");
}

#[tokio::test]
async fn the_name_of_an_account_that_is_being_removed_is_not_free_yet() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    let again = || {
        let size = TerminalSize::DEFAULT;
        let begun = fixture.accounts.sign_in(claude(), name("work"), size);
        text(&begun.unwrap_err())
    };
    assert!(again().contains("already"), "{}", again());
    let _removal = fixture.accounts.begin_removal(key, false).unwrap();
    assert!(again().contains("is not over yet"), "{}", again());
}

#[tokio::test]
async fn a_sign_out_that_does_not_end_is_stopped() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.mark("hangs");
    let pid = fixture.home.path().join("pid");
    let time_passes = async {
        let group = spawn_blocking(move || {
            wait_until(LONG, || {
                let pid = fs::read_to_string(&pid).unwrap_or_default();
                pid.trim().parse::<u32>()
            })
        });
        let group = group.await.unwrap();
        pause();
        advance(Duration::from_secs(30)).await;
        resume();
        group
    };

    let (removed, group) = tokio::join!(fixture.accounts.remove(key, false), time_passes);

    let error = text(&removed.unwrap_err());
    assert!(error.contains("did not end within 30s"), "{error}");
    assert_eq!(live_processes_in_group(group), [0_u32; 0]);
    assert_eq!(fixture.names(), ["default*", "work"]);
}

#[tokio::test]
async fn an_account_that_works_stays_and_a_question_only_delays_its_removal() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    let running = || {
        let list = fixture.accounts.watch().borrow().clone();
        list.find(key).unwrap().running
    };
    let begin = || {
        fixture
            .accounts
            .begin(claude(), Wanted::Chosen, &fixture.environment)
    };

    let mut seen = fixture.accounts.watch();
    let (one, other) = (begin().await.unwrap(), begin().await.unwrap());
    assert_eq!(running(), 2);
    assert!(seen.has_changed().unwrap());
    drop(one);
    assert_eq!(running(), 1);
    let error = text(&fixture.accounts.remove(key, false).await.unwrap_err());
    assert!(error.contains("an agent works with the account \"work\""));
    assert_eq!(fixture.names(), ["default", "work*"]);
    drop(other);

    let ask = || {
        let environment = &fixture.environment;
        { &fixture.accounts }.begin_question(claude(), key.id, environment)
    };
    seen.mark_unchanged();
    let question = ask().unwrap();
    assert_eq!(running(), 0, "it is no agent that works");
    assert!(!seen.has_changed().unwrap(), "there is nothing to tell");
    let is_removed = async {
        fixture.accounts.remove(key, false).await.unwrap();
    };
    let answers = async {
        until_removing(&fixture, key).await;
        assert_eq!(
            text(&ask().unwrap_err()),
            "the account is not there anymore"
        );
        assert!(fixture.home_of(key).is_dir());
        assert_eq!(fixture.calls().len(), 1);
        assert!(fixture.accounts.uses().contains(&(key, Purpose::Question)));
        let waits = fixture.accounts.wait_for_questions(key);
        assert!(timeout(QUESTION_POLL * 3, waits).await.is_err());
        drop(question);
        fixture.accounts.wait_for_questions(key).await;
    };
    tokio::join!(is_removed, answers);
    assert_eq!(fixture.homes(), 0);
}

/// Waits until clients do not see the account `key` anymore, because it is being removed.
async fn until_removing(fixture: &Fixture, key: AccountKey) {
    let mut list = fixture.accounts.watch();
    let gone = list.wait_for(|list| list.find(key).is_none()).await;
    gone.unwrap();
}

#[tokio::test]
async fn a_start_waits_for_the_end_of_a_removal_and_then_does_what_is_true() {
    for stays in [true, false] {
        let fixture = Fixture::new();
        let key = fixture.add("work").await;
        let accounts = &fixture.accounts;
        accounts.choose(key).unwrap();
        if stays {
            fixture.mark("stays");
        }
        let work = Some(used(key, "work"));
        let of_work = conversation(work.clone());
        let begin = |wanted| accounts.begin(claude(), wanted, &fixture.environment);
        // The removal waits for it, so that does not end before the test is ready.
        let question = accounts.begin_question(claude(), key.id, &fixture.environment);
        let starts = async {
            until_removing(&fixture, key).await;
            let mut new = Box::pin(begin(Wanted::Chosen));
            let mut old = Box::pin(begin(Wanted::Of(&of_work)));
            tokio::select! {
                biased;
                _ = &mut new => panic!("it did not wait"),
                _ = &mut old => panic!("it did not wait"),
                () = std::future::ready(()) => {}
            }
            // Nobody says meanwhile that the conversation is lost.
            assert_eq!(accounts.check(Some(&of_work), &BTreeMap::new()), Ok(()));
            assert_eq!(accounts.lasting(&of_work, &fixture.environment), None);
            // Nor that it will be there once a variable is removed.
            let key = Environment::from_iter([("ANTHROPIC_API_KEY", "key")]);
            let in_the_way = Obstacle::Overridden {
                variable: "ANTHROPIC_API_KEY",
                name: name("work"),
                is_being_removed: true,
            };
            assert_eq!(accounts.lasting(&of_work, &key), Some(in_the_way));
            assert_eq!(accounts.needed(claude(), Wanted::Chosen), work);
            drop(question);
            tokio::join!(new, old)
        };

        let (removed, (new, old)) = tokio::join!(accounts.remove(key, false), starts);

        assert_eq!(removed.is_err(), stays);
        let new = new.unwrap().used.clone();
        if stays {
            assert_eq!(new, work);
            assert_eq!(old.unwrap().used, work);
        } else {
            assert_eq!(new, None);
            let why = "its last conversation began in the account \"work\", which was removed";
            assert_eq!(text(&old.unwrap_err()), why);
            assert_eq!(
                accounts.lasting(&of_work, &fixture.environment),
                Some(Obstacle::Lasting(why.to_owned()))
            );
        }
    }
}

#[tokio::test]
async fn a_conversation_is_lost_only_once_nothing_brings_its_account_back() {
    let lost = "its last conversation began in the account \"work\", which was removed";
    let left = "its last conversation began in the account \"work\", whose removal did not come \
                to its end; it can only be removed";
    let (for_now, for_good): (fn(_) -> _, fn(_) -> _) = (Obstacle::Now, Obstacle::Lasting);
    for (unfinished, why, obstacle, is_lost) in [
        (Unfinished::Removing, left, for_now, false),
        (Unfinished::Deleting, lost, for_good, true),
    ] {
        let fixture = Fixture::new();
        let key = fixture.add("work").await;
        fixture.accounts.choose(key).unwrap();
        fixture.accounts.mark(key, Some(unfinished)).unwrap();
        // Nobody works on it after a restart.
        let fixture = fixture.again();
        let accounts = &fixture.accounts;
        let of_work = conversation(Some(used(key, "work")));

        let old = accounts.begin(claude(), Wanted::Of(&of_work), &fixture.environment);
        assert_eq!(text(&old.await.unwrap_err()), why);
        let check = || accounts.check(Some(&of_work), &BTreeMap::new());
        assert_eq!(check(), Err(obstacle(why.to_owned())));
        let removed = accounts.lasting(&of_work, &fixture.environment);
        assert_eq!(removed, is_lost.then(|| Obstacle::Lasting(why.to_owned())));
        // The person has agreed that new agents use the default one.
        assert_eq!(fixture.begin(&fixture.environment).await.1, None);
        assert_eq!(accounts.needed(claude(), Wanted::Chosen), None);

        // Once the daemon goes on with the removal, a start waits for the end of that.
        let _taken = accounts.unfinished();
        assert_eq!(check().is_err(), is_lost);
    }
}

#[tokio::test]
async fn the_next_daemon_finishes_a_removal() {
    for (unfinished, stays, names, signs_out) in [
        (Unfinished::Removing, false, vec!["default*"], true),
        (Unfinished::Removing, true, vec!["default*", "work?"], true),
        (Unfinished::Deleting, true, vec!["default*"], false),
    ] {
        let fixture = Fixture::new();
        let key = fixture.add("work").await;
        fixture.accounts.choose(key).unwrap();
        fixture.accounts.mark(key, Some(unfinished)).unwrap();
        if stays {
            fixture.mark("stays");
        }

        let next = fixture.again();
        let left = next.accounts.unfinished();
        // It is not left over as long as somebody is at it.
        assert_eq!(next.names(), ["default*"]);
        let refused = next.accounts.remove(key, false).await.unwrap_err();
        assert_eq!(text(&refused), "the account is being added or removed");
        next.accounts.clone().finish(left).await;

        assert_eq!(next.names(), names, "{unfinished:?}");
        assert_eq!(next.home_of(key).exists(), names.len() == 2);
        assert_eq!(next.calls().len() == 2, signs_out, "{unfinished:?}");
    }
}

#[tokio::test]
async fn what_is_left_over_can_only_be_removed_and_goes_although_nobody_can_sign_out() {
    for (unfinished, without_sign_out, calls) in [
        (Unfinished::Adding, false, 2),
        (Unfinished::Removing, false, 2),
        (Unfinished::Removing, true, 1),
        // Somebody has signed out already, or did not want that.
        (Unfinished::Deleting, false, 1),
    ] {
        let fixture = Fixture::new();
        let key = fixture.add("work").await;
        fixture.accounts.mark(key, Some(unfinished)).unwrap();
        fixture.mark("stays");
        let fixture = fixture.again();
        assert_eq!(fixture.names(), ["default*", "work?"]);
        assert!(!fixture.accounts.may_have_news(), "there is no choice");
        let why = "adding or removing the account \"work\" did not come to its end; it can only \
                   be removed";
        for refused in [
            fixture.accounts.choose(key),
            fixture.accounts.rename(key, name("own")),
        ] {
            assert_eq!(text(&refused.unwrap_err()), why);
        }

        let removed = fixture.accounts.remove(key, without_sign_out).await;

        removed.unwrap();
        assert_eq!(fixture.names(), ["default*"]);
        assert_eq!(fixture.homes(), 0);
        assert_eq!(fixture.calls().len(), calls, "{unfinished:?}");
    }
}

#[tokio::test]
async fn a_removal_without_signing_out_stays_one_until_the_home_is_gone() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    // As a daemon that was killed leaves it.
    drop(fixture.accounts.begin_removal(key, true).unwrap());
    assert_eq!(fixture.names(), ["default*", "work?"]);

    let next = fixture.again();
    let left = next.accounts.unfinished();
    next.accounts.clone().finish(left).await;

    assert_eq!(next.names(), ["default*"]);
    assert_eq!(next.homes(), 0);
    assert_eq!(next.calls().len(), 1, "nobody signed out");
}

#[tokio::test]
async fn an_account_is_forgotten_without_its_home_and_stays_if_that_cannot_be_deleted() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    let home = fixture.home_of(key);
    fs::remove_dir_all(&home).unwrap();

    // Something that is no directory is not what Nook made.
    fs::write(&home, "").unwrap();
    let error = text(&fixture.accounts.delete(key).unwrap_err());
    assert!(error.contains("could not delete"), "{error}");
    assert!(home.exists());
    assert_eq!(fixture.accounts.unfinished().len(), 1);

    fs::remove_file(&home).unwrap();
    fixture.accounts.delete(key).unwrap();
    assert_eq!(fixture.names(), ["default*"]);
    assert_eq!(fixture.accounts.unfinished().len(), 0);
}

#[tokio::test]
async fn an_account_that_cannot_be_written_down_is_none_and_what_is_left_can_be_removed() {
    let fixture = Fixture::new();
    let size = TerminalSize::DEFAULT;
    let begun = fixture.accounts.sign_in(claude(), name("work"), size);
    let (signing_in, sign_in) = begun.unwrap();
    let file = fixture.nook.accounts_file();
    let good = fs::read(&file).unwrap();
    fs::write(&file, "account = 7").unwrap();
    let SigningIn {
        attachment,
        outcome,
    } = signing_in;
    attachment.keyboard.send("yes\n".into()).await;

    let supervisor = Supervisor::new();
    let ((), added) = tokio::join!(sign_in.run(&supervisor), outcome.added());

    let error = text(&added.unwrap_err().error);
    assert!(error.contains("something of it is left"), "{error}");
    assert_eq!(fixture.calls().len(), 2, "the agent signed out again");
    fs::write(&file, good).unwrap();
    let list = fixture.accounts.look_again().unwrap();
    assert_eq!(fixture.names(), ["default*", "work?"]);
    let left = list.of(claude()).nth(1).unwrap().key;
    fixture.accounts.remove(left, false).await.unwrap();
    fixture.add("work").await;
}

fn asker(fixture: &Fixture) -> Asker {
    Asker {
        nook: fixture.nook.clone(),
        accounts: fixture.accounts.clone(),
    }
}

/// How the agent was started after the first `begun` calls: the variable that names its home, a
/// key, and what the project says.
fn asked(fixture: &Fixture, begun: usize) -> Vec<String> {
    let calls = fixture.calls().into_iter().skip(begun);
    let parts = |call: String| {
        call.split('|')
            .skip(1)
            .take(3)
            .collect::<Vec<_>>()
            .join("|")
    };
    calls.map(parts).collect()
}

#[tokio::test]
async fn an_account_is_asked_for_its_usage_where_nothing_else_decides_about_the_login() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    let home = fixture.home_of(key).display().to_string();
    let asker = asker(&fixture);
    let env = "ANTHROPIC_API_KEY = \"key\"\nFROM_PROJECT = \"app\"";
    fixture.register("app", "claude-code", "claude", env);

    // Something else decides in every project, so the numbers would be those of another login.
    let finding = asker.ask(key, || panic!("nothing is asked")).await;
    let Finding::Unavailable { reason, .. } = finding else {
        panic!("{finding:?}");
    };
    assert!(reason.contains("ANTHROPIC_API_KEY"), "{reason}");
    assert_eq!(asked(&fixture, 1), [""; 0]);

    // A script may choose the login itself, but there is nothing better than these two. They were
    // added at the same time, so the names say which is first.
    let script = another_agent(&fixture, ".", "claude-2");
    for project in ["blog", "shop"] {
        let env = format!("FROM_PROJECT = \"{project}\"");
        fixture.register(project, "claude-code", &script, &env);
    }
    let begun = fixture.calls().len();
    asker.ask(key, || {}).await;
    assert_eq!(asked(&fixture, begun), [format!("{home}||blog")]);

    fixture.register("web", "claude-code", "claude", "FROM_PROJECT = \"web\"");
    fixture.register("zoo", "claude-code", "claude", "FROM_PROJECT = \"zoo\"");
    for (key, expected) in [
        (key, format!("{home}||web")),
        (claude().into(), "|key|app".to_owned()),
    ] {
        let begun = fixture.calls().len();
        asker.ask(key, || {}).await;
        assert_eq!(asked(&fixture, begun), [expected]);
    }
}

#[tokio::test]
async fn the_usage_follows_the_accounts_that_there_are() {
    let fixture = Fixture::new();
    fixture.register("app", "claude-code", "claude", "");
    let meter = Arc::new(Meter::new([claude()]));
    let mut watcher = meter.watch(&fixture.accounts);
    let client = async {
        // Waits until exactly these accounts of Claude Code are there, each with an answer or not.
        let mut until = async |expected: &[(AccountKey, bool)]| {
            loop {
                let (usages, list) = watcher.next().await;
                let of_kind = usages.iter().filter(|usage| usage.kind == claude());
                let answered = of_kind.map(|usage| (usage.key(), usage.answer.is_some()));
                let listed = list.of(claude()).map(|account| account.key);
                if answered.eq(expected.iter().copied())
                    && listed.eq(expected.iter().map(|(key, _)| *key))
                {
                    break;
                }
            }
        };
        let default = AccountKey::from(claude());
        until(&[(default, true)]).await;
        let key = fixture.add("work").await;
        until(&[(default, true), (key, false)]).await;
        fixture.accounts.choose(key).unwrap();
        until(&[(default, true), (key, true)]).await;
        fixture.accounts.remove(key, false).await.unwrap();
        until(&[(default, true)]).await;
    };
    tokio::select! {
        () = Arc::clone(&meter).run_all(asker(&fixture)) => {}
        () = client => {}
    }
}

#[tokio::test]
async fn an_account_without_its_home_says_so() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    fs::remove_dir_all(fixture.home_of(key)).unwrap();
    let begun = fixture
        .accounts
        .begin(claude(), Wanted::Chosen, &fixture.environment);
    let error = text(&begun.await.unwrap_err());
    assert!(error.contains("the home of the account is gone"), "{error}");
}
