//! The accounts of `OpenCode`, whose home has one file with the logins and the conversations.

use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

use nook_test_support::{kill_process_group, stay_after, wait_until_written};
use rustix::fs::OFlags;

use super::*;
use crate::run::account::LOOK_LIMIT;
use crate::run::account::sign_in::SignIn;

/// Signs in as [`AGENT`] does, and tells the version in the file `version`. A new database takes
/// over the logins of version 1, as that of the real one does. These files change what it does:
///
/// - `hangs`: it never tells the version.
/// - `leaves`: something that has its output goes on after it has told the version.
/// - `escapes`: the same in a session of its own, where nobody ends it.
/// - `moves`: no project is registered anymore once it has told the version.
/// - `forgets`: it says that the sign-in worked, but makes no database.
/// - `blocks`: the settings of Nook are a pipe after the sign-in, so that reading them waits.
const OPENCODE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$*|$OPENCODE_DB|$XDG_DATA_HOME|$XDG_STATE_HOME" >> "$dir/calls"
hang() {
    echo $$ > "$dir/pid"
    {hang}
}
case "$*" in
--version)
    if [ -e "$dir/hangs" ]; then hang; fi
    if [ -e "$dir/leaves" ]; then hang & fi
    if [ -e "$dir/escapes" ]; then
        {escape} "$0" escaped &
        {wait}
    fi
    if [ -e "$dir/moves" ]; then rm "$dir/../.nook/projects.toml"; fi
    cat "$dir/version" ;;
"auth login --standalone")
    if [ -e "$dir/forgets" ]; then exit 0; fi
    old="${XDG_DATA_HOME:-$HOME/.local/share}/opencode/auth.json"
    if [ -e "$old" ]; then cat "$old" > "$OPENCODE_DB"; else : > "$OPENCODE_DB"; fi
    printf 's3cret, yes? '
    read -r answer
    [ "$answer" = yes ] || exit 3
    if [ -e "$dir/blocks" ]; then mkfifo "$dir/.nook/nook.toml"; fi
    echo s3cret >> "$OPENCODE_DB" ;;
escaped)
    hang ;;
*) exit 5 ;;
esac
"#;

fn opencode() -> Kind {
    "opencode".parse().unwrap()
}

/// A user who has this version of `OpenCode`.
fn with_version(version: &str) -> Fixture {
    let fixture = Fixture::new();
    let agent = OPENCODE.replace("{hang}", &run_until_stopped());
    let agent = agent.replace("{escape}", &stay_after("setsid run"));
    let agent = agent.replace("{wait}", &wait_until_written("\"$dir/pid\""));
    write_executable(&fixture.home.path().join("opencode"), &agent);
    install(&fixture, version);
    fixture
}

fn install(fixture: &Fixture, version: &str) {
    fs::write(fixture.home.path().join("version"), version).unwrap();
}

fn begin(fixture: &Fixture) -> (SigningIn, SignIn) {
    let size = TerminalSize::DEFAULT;
    let begun = { &fixture.accounts }.sign_in(opencode(), name("work"), size);
    begun.unwrap()
}

/// Adds the account `account`, whose user answers `answer`.
async fn sign_in(fixture: &Fixture, account: &str, answer: &str) -> Result<AccountKey, Error> {
    let size = TerminalSize::DEFAULT;
    let begun = { &fixture.accounts }.sign_in(opencode(), name(account), size);
    let (signing_in, sign_in) = begun?;
    let SigningIn {
        attachment,
        outcome,
    } = signing_in;
    attachment.keyboard.send(format!("{answer}\n").into()).await;
    let supervisor = Supervisor::new();
    let ((), added) = tokio::join!(sign_in.run(&supervisor), outcome.added());
    { added.map(|account| account.key) }.map_err(|it| it.error)
}

async fn add(fixture: &Fixture, account: &str) -> AccountKey {
    sign_in(fixture, account, "yes").await.unwrap()
}

/// The writing end of the pipe that the settings of Nook are, once somebody waits while reading
/// them. That goes on when the end is dropped.
async fn while_read(fixture: &Fixture) -> fs::File {
    let settings = fixture.nook.config_file();
    let opened = spawn_blocking(move || {
        wait_until(LONG, || {
            // Without a reader, this fails instead of waiting for one.
            let nonblocking = OFlags::NONBLOCK.bits().cast_signed();
            let mut options = fs::OpenOptions::new();
            { options.write(true).custom_flags(nonblocking) }.open(&settings)
        })
    });
    opened.await.unwrap()
}

/// The process group of the program that hangs, once it does.
async fn hanging(fixture: &Fixture) -> u32 {
    let pid = fixture.home.path().join("pid");
    let group = spawn_blocking(move || {
        wait_until(LONG, || {
            let pid = fs::read_to_string(&pid).unwrap_or_default();
            pid.trim().parse::<u32>()
        })
    });
    group.await.unwrap()
}

/// Waits until nothing of `group` is left. What is dropped is killed at once, and a task waits
/// until it is gone.
async fn until_gone(group: u32) {
    let gone = spawn_blocking(move || {
        wait_until(LONG, || {
            let left = live_processes_in_group(group);
            if left.is_empty() { Ok(()) } else { Err(left) }
        });
    });
    gone.await.unwrap();
}

/// The arguments with which it was started each time.
fn args(fixture: &Fixture) -> Vec<String> {
    let calls = fixture.calls().into_iter();
    calls
        .map(|call| call.split('|').next().unwrap().to_owned())
        .collect()
}

/// The names of its accounts, with a `?` at one that is left over.
fn names(fixture: &Fixture) -> Vec<String> {
    let list = fixture.accounts.watch().borrow().clone();
    let of = list.of(opencode());
    of.map(|it| format!("{}{}", it.name, if it.is_left_over { "?" } else { "" }))
        .collect()
}

#[tokio::test]
async fn a_sign_in_gets_directories_of_its_own_and_an_agent_only_the_database() {
    let fixture = with_version("2.6.7");
    let of_user = ["XDG_DATA_HOME", "XDG_STATE_HOME"];
    let of_user = of_user.map(|name| (name.to_owned(), "/of/the/user".to_owned()));
    let environment = fixture.environment.with_overrides(&of_user.into());
    let fixture = Fixture {
        environment,
        ..fixture
    };
    let fixture = fixture.again();

    let key = add(&fixture, "work").await;

    let home = fixture.home_of(key);
    let database = home.join("opencode.db");
    let (data, state) = (home.join("data"), home.join("state"));
    let own = [&database, &data, &state].map(|path| path.display().to_string());
    let own = own.join("|");
    let expected = ["--version", "auth login --standalone"];
    assert_eq!(
        fixture.calls(),
        expected.map(|args| format!("{args}|{own}"))
    );
    assert_eq!(fs::read_to_string(&database).unwrap(), "s3cret\n");

    fixture.accounts.choose(key).unwrap();
    let begun = { &fixture.accounts }.begin(opencode(), Wanted::Chosen, &fixture.environment);
    let in_use = begun.await.unwrap();
    let database = database.display().to_string();
    let expected = BTreeMap::from([("OPENCODE_DB".to_owned(), database)]);
    assert_eq!(in_use.variables, expected);
    let expected = Home {
        own: home,
        default: PathBuf::from("/of/the/user/opencode"),
        shared: &[],
    };
    assert_eq!(in_use.home, Some(expected));
}

#[tokio::test]
async fn an_account_does_not_get_the_logins_that_the_user_has_from_version_1() {
    for moved in [None, Some("moved")] {
        let fixture = with_version("2.6.7");
        let user = fixture.home.path();
        let data = user.join(moved.unwrap_or(".local/share"));
        let old = data.join("opencode/auth.json");
        fs::create_dir_all(data.join("opencode")).unwrap();
        fs::write(&old, "of the user\n").unwrap();
        let moved = moved.map(|_| ("XDG_DATA_HOME".to_owned(), data.display().to_string()));
        let environment = fixture
            .environment
            .with_overrides(&moved.into_iter().collect());
        let fixture = Fixture {
            environment,
            ..fixture
        };
        let fixture = fixture.again();

        let key = add(&fixture, "work").await;

        let database = fs::read_to_string(fixture.home_of(key).join("opencode.db"));
        assert_eq!(database.unwrap(), "s3cret\n");
        assert_eq!(fs::read_to_string(&old).unwrap(), "of the user\n");
    }
}

#[tokio::test]
async fn a_sign_in_without_a_database_adds_no_account() {
    // An agent would make the database, with the old logins of the user in it.
    let fixture = with_version("2.6.7");
    fixture.mark("forgets");
    let error = text(&sign_in(&fixture, "work", "yes").await.unwrap_err());
    let start = "no account was added: `opencode auth login --standalone`: ";
    assert!(error.starts_with(start), "{error}");
    let end = "/opencode.db with its logins is not there";
    assert!(error.ends_with(end), "{error}");
    assert_eq!(names(&fixture), ["default"]);
    assert_eq!(fixture.homes(), 0);
}

#[tokio::test]
async fn only_a_program_that_says_it_is_version_2_signs_in() {
    let long = format!("{} 2.6.7", "s3cret ".repeat(300));
    for (version, why) in [
        (
            Some("1.19.6"),
            "keeps accounts apart, and this is version 1",
        ),
        (Some("s3cret"), "does not say its version"),
        (Some(long.as_str()), "does not say its version"),
        (None, "`opencode --version` exited with code 1"),
    ] {
        let fixture = with_version(version.unwrap_or_default());
        if version.is_none() {
            fs::remove_file(fixture.home.path().join("version")).unwrap();
        }

        let error = text(&sign_in(&fixture, "work", "yes").await.unwrap_err());

        assert!(error.starts_with("no account was added: "), "{error}");
        assert!(error.ends_with(why), "{error}");
        assert!(!error.contains("s3cret"), "{error}");
        assert!(args(&fixture).iter().all(|args| args == "--version"));
        assert_eq!(names(&fixture), ["default"]);
        assert_eq!(fixture.homes(), 0);
    }
}

#[tokio::test]
async fn nobody_waits_for_a_program_that_does_not_say_its_version() {
    for stops in [false, true] {
        let fixture = with_version("2.6.7");
        fixture.mark("hangs");
        let (signing_in, sign_in) = begin(&fixture);
        let supervisor = Supervisor::new();
        let leaves = async {
            let group = hanging(&fixture).await;
            if stops {
                supervisor.shutdown_after(async {}).await.unwrap();
                signing_in.outcome.added().await.unwrap_err();
            } else {
                drop(signing_in);
            }
            group
        };

        let both = async { tokio::join!(sign_in.run(&supervisor), leaves) };
        let ((), group) = timeout(LONG, both).await.unwrap();

        until_gone(group).await;
        // The next daemon tidies up if this one stops.
        assert_eq!(fixture.homes(), usize::from(stops));
        assert_eq!(names(&fixture).len(), 1 + usize::from(stops));
        assert_eq!(args(&fixture), ["--version"]);
    }
}

#[tokio::test]
async fn something_that_the_program_leaves_running_does_not_hide_its_version() {
    let fixture = with_version("2.6.7");
    fixture.mark("leaves");
    let key = add(&fixture, "work").await;
    assert!(fixture.home_of(key).join("opencode.db").exists());
}

/// It waits for the 5 seconds that reading may take.
#[tokio::test]
async fn something_that_keeps_the_output_open_elsewhere_holds_nobody_up() {
    let fixture = with_version("2.6.7");
    fixture.mark("escapes");

    let signed_in = timeout(LONG, sign_in(&fixture, "work", "yes")).await;

    kill_process_group(hanging(&fixture).await);
    let error = text(&signed_in.unwrap().unwrap_err());
    let why = "no account was added: could not read what `opencode --version` says";
    assert!(error.starts_with(why), "{error}");
    assert_eq!(names(&fixture), ["default"]);
}

#[tokio::test]
async fn a_sign_in_that_fails_leaves_no_database() {
    let fixture = with_version("2.6.7");
    let error = text(&sign_in(&fixture, "work", "no").await.unwrap_err());
    let why = "no account was added: `opencode auth login --standalone` exited with code 3";
    assert_eq!(error, why);
    // It cannot sign out, so nothing more is asked of it.
    assert_eq!(args(&fixture), ["--version", "auth login --standalone"]);
    assert_eq!(names(&fixture), ["default"]);
    assert_eq!(fixture.homes(), 0);
}

#[tokio::test]
async fn a_project_that_cannot_be_read_keeps_nobody_from_a_new_account() {
    for is_removed in [false, true] {
        let fixture = with_version("2.6.7");
        fixture.register("web", "opencode", "opencode", "");
        fixture.mark("blocks");
        let (signing_in, sign_in) = begin(&fixture);
        let SigningIn {
            attachment,
            outcome,
        } = signing_in;
        attachment.keyboard.send("yes\n".into()).await;
        let supervisor = Supervisor::new();
        let meanwhile = async {
            let pipe = while_read(&fixture).await;
            assert_eq!(names(&fixture), ["default", "work"]);
            if is_removed {
                let list = fixture.accounts.watch().borrow().clone();
                let key = list.of(opencode()).last().unwrap().key;
                fixture.accounts.remove(key, false).await.unwrap();
            }
            pause();
            advance(LOOK_LIMIT).await;
            resume();
            let added = outcome.added().await;
            fs::remove_file(fixture.nook.config_file()).unwrap();
            drop(pipe);
            added
        };

        let both = async { tokio::join!(sign_in.run(&supervisor), meanwhile) };
        let ((), added) = timeout(LONG, both).await.unwrap();

        assert_eq!(added.is_err(), is_removed);
    }
}

#[tokio::test]
async fn the_program_that_said_its_version_signs_in_although_the_settings_change() {
    let fixture = with_version("2.6.7");
    let own = fixture.home.path().join("own");
    fs::create_dir(&own).unwrap();
    let program = own.join("opencode");
    let agent = OPENCODE.replace("{hang}", "exit 5").replace("{wait}", ":");
    write_executable(&program, &agent);
    fs::write(own.join("version"), "2.6.7").unwrap();
    fs::write(own.join("moves"), "").unwrap();
    fixture.register("app", "opencode", &program.display().to_string(), "");

    add(&fixture, "work").await;

    let calls = calls_in(&fixture, "own").into_iter();
    let calls: Vec<_> = calls
        .map(|call| call.split('|').next().unwrap().to_owned())
        .collect();
    assert_eq!(calls, ["--version", "auth login --standalone"]);
    assert_eq!(fixture.calls(), [""; 0]);
}

#[tokio::test]
async fn an_agent_works_with_an_added_account_only_if_it_keeps_to_its_home() {
    let fixture = with_version("2.6.7");
    let dir = fixture.home.path();
    let script = dir.join("opencode-2").display().to_string();
    let gone = dir.join("gone/opencode").display().to_string();
    let key = add(&fixture, "work").await;
    let standalone = ["run", "--standalone", "--", "{prompt}"].as_slice();
    // What comes after `--` is the prompt.
    let shared = ["run", "--", "--standalone"].as_slice();
    let missing = "`--standalone` is missing in its args";
    for (is_added, version, command, args, why) in [
        (true, "2.6.7", "opencode", standalone, None),
        (true, "2.6.7", "opencode", shared, Some(missing)),
        (
            true,
            "1.19.6",
            "opencode",
            standalone,
            Some("this is version 1"),
        ),
        (true, "2.6.7", &gone, standalone, Some("could not start `")),
        // Nobody knows what a script does, but its arguments are known.
        (true, "1.19.6", &script, standalone, None),
        (true, "1.19.6", &script, shared, Some(missing)),
        // Nothing changes for who has only one account.
        (false, "1.19.6", "opencode", shared, None),
    ] {
        install(&fixture, version);
        let chosen = if is_added { key } else { opencode().into() };
        fixture.accounts.choose(chosen).unwrap();
        let environment = &fixture.environment;
        let begun = { &fixture.accounts }.begin(opencode(), Wanted::Chosen, environment);
        let in_use = begun.await.unwrap();
        let before = fixture.calls().len();
        let args: Vec<_> = args.iter().map(|&arg| arg.to_owned()).collect();

        let checked = in_use.check(command, &args, environment, dir).await;

        let case = format!("{version} {command} {args:?}");
        match (why, checked) {
            (None, checked) => checked.unwrap(),
            (Some(why), checked) => {
                let error = text(&checked.expect_err(&case));
                let start = "the agent cannot use the account \"work\": ";
                assert!(error.starts_with(start), "{case}: {error}");
                assert!(error.contains(why), "{case}: {error}");
            }
        }
        // It is asked with the home that the agent gets, and without what a sign-in gets.
        let database = fixture.home_of(key).join("opencode.db");
        let asks = is_added && command == "opencode" && why != Some(missing);
        let expected = asks.then(|| format!("--version|{}||", database.display()));
        assert_eq!(
            fixture.calls()[before..],
            Vec::from_iter(expected),
            "{case}"
        );
    }
}

#[tokio::test]
async fn an_agent_never_makes_the_database_of_an_account() {
    // The real one would put the old logins of the user in it.
    let fixture = with_version("2.6.7");
    let key = add(&fixture, "work").await;
    let database = fixture.home_of(key).join("opencode.db");
    fs::remove_file(&database).unwrap();
    let args = ["--standalone".to_owned()];
    for (is_loop, why) in [
        (false, "with its logins is not there"),
        (true, "could not look for "),
    ] {
        if is_loop {
            symlink(&database, &database).unwrap();
        }
        // A script is no exception.
        for command in ["opencode", "/of/the/user/opencode-2"] {
            fixture.accounts.choose(key).unwrap();
            let environment = &fixture.environment;
            let begun = { &fixture.accounts }.begin(opencode(), Wanted::Chosen, environment);
            let in_use = begun.await.unwrap();
            let checked = in_use.check(command, &args, environment, fixture.home.path());
            let error = text(&checked.await.unwrap_err());
            let start = "the agent cannot use the account \"work\": ";
            assert!(error.starts_with(start), "{error}");
            assert!(error.contains(why), "{error}");
        }
    }
}

#[tokio::test]
async fn an_agent_of_another_kind_is_asked_nothing() {
    let fixture = Fixture::new();
    let key = fixture.add("work").await;
    fixture.accounts.choose(key).unwrap();
    let environment = &fixture.environment;
    let begun = { &fixture.accounts }.begin(claude(), Wanted::Chosen, environment);
    let in_use = begun.await.unwrap();
    let before = fixture.calls();
    let checked = in_use.check("claude", &[], environment, fixture.home.path());
    checked.await.unwrap();
    assert_eq!(fixture.calls(), before);
}

#[tokio::test]
async fn a_conversation_stays_in_its_database_after_a_switch() {
    let fixture = with_version("2.6.7");
    let first = add(&fixture, "work").await;
    let second = add(&fixture, "private").await;
    fixture.accounts.choose(second).unwrap();
    let before = Conversation {
        kind: Some(opencode()),
        ..conversation(None)
    };
    let of_first = Conversation {
        account: Some(used(first, "work")),
        ..before.clone()
    };
    let database = |key| {
        let file = fixture.home_of(key).join("opencode.db");
        Some(file.display().to_string())
    };
    for (wanted, expected) in [
        (Wanted::Chosen, database(second)),
        (Wanted::Of(&of_first), database(first)),
        // It began before there were accounts, so it is where the user has theirs.
        (Wanted::Of(&before), None),
    ] {
        let begun = { &fixture.accounts }.begin(opencode(), wanted, &fixture.environment);
        let in_use = begun.await.unwrap();
        let named = in_use.variables.get("OPENCODE_DB").cloned();
        assert_eq!(named, expected, "{wanted:?}");
    }
    // Nook cannot resume it, so a retry never waits for what becomes of the account.
    let check = |fixture: &Fixture| fixture.accounts.check(Some(&of_first), &BTreeMap::new());
    { fixture.accounts.mark(first, Some(Unfinished::Removing)) }.unwrap();
    assert_eq!(names(&fixture), ["default", "work?", "private"]);
    assert_eq!(check(&fixture), Ok(()));
    fixture.accounts.remove(first, false).await.unwrap();
    assert_eq!(check(&fixture), Ok(()));
}

#[tokio::test]
async fn removing_deletes_the_database_and_asks_nothing_of_the_program() {
    for without_sign_out in [false, true] {
        let fixture = with_version("2.6.7");
        let key = add(&fixture, "work").await;
        let before = fixture.calls();
        fixture
            .accounts
            .remove(key, without_sign_out)
            .await
            .unwrap();
        assert_eq!(fixture.calls(), before);
        assert_eq!(names(&fixture), ["default"]);
        assert_eq!(fixture.homes(), 0);
    }
}

#[tokio::test]
async fn the_next_daemon_deletes_what_is_not_complete() {
    for unfinished in [
        Unfinished::Adding,
        Unfinished::Removing,
        Unfinished::Deleting,
    ] {
        let fixture = with_version("2.6.7");
        let key = add(&fixture, "work").await;
        fixture.accounts.mark(key, Some(unfinished)).unwrap();
        let before = fixture.calls();

        let next = fixture.again();
        let left = next.accounts.unfinished();
        next.accounts.clone().finish(left).await;

        assert_eq!(next.calls(), before, "{unfinished:?}");
        assert_eq!(names(&next), ["default"], "{unfinished:?}");
        assert_eq!(next.homes(), 0);
    }
}

#[tokio::test]
async fn the_logins_of_the_user_are_closed_to_an_agent_where_they_are() {
    let fixture = with_version("2.6.7");
    let key = add(&fixture, "work").await;
    fixture.accounts.choose(key).unwrap();
    let moved = BTreeMap::from([("XDG_DATA_HOME".to_owned(), "/of/the/user".to_owned())]);
    let usual = fixture.home.path().join(".local/share/opencode");
    for (variables, expected) in [
        (BTreeMap::new(), usual),
        (moved, PathBuf::from("/of/the/user/opencode")),
    ] {
        let environment = fixture.environment.with_overrides(&variables);
        let begun = { &fixture.accounts }.begin(opencode(), Wanted::Chosen, &environment);
        let home = begun.await.unwrap().home.clone().unwrap();
        assert_eq!(home.default, expected);
    }
}

#[test]
fn the_list_names_a_kind_that_a_project_uses_and_that_cannot_tell_its_usage() {
    let fixture = Fixture::new();
    fixture.register("app", "claude-code", "claude", "");
    let without_usage = || fixture.accounts.look_again().unwrap().without_usage;
    assert_eq!(without_usage(), []);
    fixture.register("web", "opencode", "opencode", "");
    fixture.register("shop", "opencode", "opencode", "");
    assert_eq!(without_usage(), [opencode()]);
}

/// The settings are a pipe, so that the first look waits in the middle of reading them.
#[tokio::test]
async fn who_asks_while_a_disk_does_not_answer_blocks_no_thread_and_hears_of_it_later() {
    let fixture = Fixture::new();
    fixture.register("app", "claude-code", "claude", "");
    let settings = fixture.nook.config_file();
    let made = crate::system::spawn::output(Command::new("mkfifo").arg(&settings)).unwrap();
    assert!(made.status.success());
    // Each thread that looks has them too.
    let holders = || Arc::strong_count(&fixture.accounts.0);
    let before = holders();
    let ask = || fixture.accounts.look_again_in_time();
    let meanwhile = async {
        let pipe = while_read(&fixture).await;
        // The look that hangs does not know this project.
        fixture.register("web", "opencode", "opencode", "");
        let time_passes = async {
            pause();
            advance(LOOK_LIMIT).await;
            resume();
        };
        let (second, third, ()) = tokio::join!(ask(), ask(), time_passes);
        (pipe, [second, third])
    };

    let both = async { tokio::join!(ask(), meanwhile) };
    let (first, (pipe, later)) = timeout(LONG, both).await.unwrap();

    for list in later.into_iter().chain([first]) {
        assert_eq!(list.unwrap().without_usage, []);
    }
    wait_until(LONG, || match holders() - before {
        1 => Ok(()),
        looking => Err(looking),
    });
    // The disk answers. Nobody asks again.
    let mut list = fixture.accounts.watch();
    fs::remove_file(&settings).unwrap();
    drop(pipe);
    let seen = list.wait_for(|list| list.without_usage == [opencode()]);
    timeout(LONG, seen).await.unwrap().unwrap();
}
