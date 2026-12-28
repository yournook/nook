//! The accounts of `OpenCode`, whose home has one file with the logins and the conversations.

use std::os::unix::fs::OpenOptionsExt;
use std::process::Command;

use nook_test_support::{kill_process_group, wait_until_written};
use rustix::fs::OFlags;

use super::*;

/// Signs in as [`AGENT`] does, which leaves a server running, and tells the version in the file
/// `version`. These files change what it does:
///
/// - `hangs`: it never tells the version.
/// - `leaves`: something that has its output goes on after it has told the version.
/// - `escapes`: the same in a session of its own, where nobody ends it.
/// - `moves`: no project is registered anymore once it has told the version.
/// - `keeps`: it cannot end its server.
/// - `stumbles`: the same, but it does not know the server anymore.
/// - `stalls`: ending its server never ends.
const OPENCODE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$*|$OPENCODE_DB|$XDG_STATE_HOME" >> "$dir/calls"
hang() {
    echo $$ > "$dir/pid"
    {hang}
}
case "$*" in
--version)
    if [ -e "$dir/hangs" ]; then hang; fi
    if [ -e "$dir/leaves" ]; then hang & fi
    if [ -e "$dir/escapes" ]; then
        perl -e 'use POSIX; setsid(); exec @ARGV' "$0" escaped &
        {wait}
    fi
    if [ -e "$dir/moves" ]; then rm "$dir/../.nook/projects.toml"; fi
    cat "$dir/version" ;;
"auth login")
    mkdir -p "$XDG_STATE_HOME/opencode"
    echo s3cret > "$XDG_STATE_HOME/opencode/service.json"
    printf 's3cret, yes? '
    read -r answer
    [ "$answer" = yes ] || exit 3
    echo s3cret > "$OPENCODE_DB" ;;
escaped)
    hang ;;
"service stop")
    cat "$dir/.nook/accounts.toml" > "$dir/seen"
    echo s3cret
    if [ -e "$dir/stalls" ]; then hang; fi
    [ ! -e "$dir/keeps" ] || exit 1
    rm "$XDG_STATE_HOME/opencode/service.json"
    [ ! -e "$dir/stumbles" ] || exit 1 ;;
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

/// The file through which the server of the account `key` is found.
fn server_of(fixture: &Fixture, key: AccountKey) -> PathBuf {
    fixture.home_of(key).join("state/opencode/service.json")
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
async fn a_sign_in_gets_a_database_and_a_state_of_its_own_and_an_agent_only_the_database() {
    // What a sign-in needs is never where the server of the user is found.
    let fixture = with_version("2.6.7");
    let own = BTreeMap::from([("XDG_STATE_HOME".to_owned(), "/of/the/user".to_owned())]);
    let environment = fixture.environment.with_overrides(&own);
    let fixture = Fixture {
        environment,
        ..fixture
    };
    let fixture = fixture.again();

    let key = add(&fixture, "work").await;

    let home = fixture.home_of(key);
    let (database, state) = (home.join("opencode.db"), home.join("state"));
    let own = format!("|{}|{}", database.display(), state.display());
    let expected = ["--version", "auth login", "--version", "service stop"];
    assert_eq!(fixture.calls(), expected.map(|args| format!("{args}{own}")));
    assert_eq!(fs::read_to_string(&database).unwrap(), "s3cret\n");
    // A daemon that is killed while the server ends must not lose the account.
    let seen = fs::read_to_string(fixture.home.path().join("seen")).unwrap();
    assert!(seen.contains("work"), "{seen}");
    assert!(!seen.contains("unfinished"), "{seen}");

    fixture.accounts.choose(key).unwrap();
    let begun = { &fixture.accounts }.begin(opencode(), Wanted::Chosen, &fixture.environment);
    let in_use = begun.await.unwrap();
    let database = database.display().to_string();
    let expected = BTreeMap::from([("OPENCODE_DB".to_owned(), database)]);
    assert_eq!(in_use.variables, expected);
    let expected = Home {
        own: home,
        default: fixture.home.path().join(".local/share/opencode"),
        shared: &[],
    };
    assert_eq!(in_use.home, Some(expected));
}

#[tokio::test]
async fn only_a_program_that_says_it_is_version_2_signs_in_or_is_told_to_end_its_server() {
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
        // Nobody has signed in, so there is no server, and it is not asked again to end one.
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
async fn a_sign_in_that_fails_stays_in_the_list_only_if_its_server_does_not_end() {
    for problem in [None, Some("keeps"), Some("stumbles")] {
        let fixture = with_version("2.6.7");
        if let Some(problem) = problem {
            fixture.mark(problem);
        }
        let keeps = problem.is_some();

        let error = text(&sign_in(&fixture, "work", "no").await.unwrap_err());

        let expected = ["--version", "auth login", "--version", "service stop"];
        assert_eq!(args(&fixture), expected);
        assert!(!error.contains("s3cret"), "{error}");
        let left = "something of it is left: its server did not end: `opencode service stop` \
                    exited with code 1; `nook account remove --without-sign-out`";
        assert_eq!(error.contains(left), keeps, "{error}");
        if keeps {
            assert_eq!(names(&fixture), ["default", "work?"]);
            assert_eq!(fixture.homes(), 1);
        } else {
            assert_eq!(names(&fixture), ["default"]);
            assert_eq!(fixture.homes(), 0);
        }
    }
}

#[tokio::test]
async fn a_server_that_cannot_be_looked_for_can_be_there() {
    let fixture = with_version("2.6.7");
    let key = add(&fixture, "work").await;
    let server = server_of(&fixture, key);
    // It leads to itself, so that following it fails.
    symlink(&server, &server).unwrap();
    let before = fixture.calls().len();
    fixture.accounts.remove(key, false).await.unwrap();
    assert_eq!(args(&fixture)[before..], ["--version", "service stop"]);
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
    assert_eq!(calls, ["--version", "auth login"]);
    // The project is gone by now, so the one in the `PATH` ends the server.
    assert_eq!(args(&fixture), ["--version", "service stop"]);
}

#[tokio::test]
async fn who_adds_an_account_does_not_wait_for_the_end_of_the_server() {
    let fixture = with_version("2.6.7");
    fixture.mark("stalls");
    let (signing_in, sign_in) = begin(&fixture);
    let SigningIn {
        attachment,
        outcome,
    } = signing_in;
    attachment.keyboard.send("yes\n".into()).await;
    let supervisor = Supervisor::new();
    let seen = async {
        let key = outcome.added().await.unwrap().key;
        let group = hanging(&fixture).await;
        assert_eq!(names(&fixture), ["default", "work"]);
        // Its home is still needed.
        let refused = fixture.accounts.remove(key, true).await.unwrap_err();
        assert_eq!(text(&refused), "the account is being added or removed");
        supervisor.shutdown_after(async {}).await.unwrap();
        (key, group)
    };

    let both = async { tokio::join!(sign_in.run(&supervisor), seen) };
    let ((), (key, group)) = timeout(LONG, both).await.unwrap();

    until_gone(group).await;
    fs::remove_file(fixture.home.path().join("stalls")).unwrap();
    // The daemon has stopped. The account is there all the same, and its server ends with it.
    let next = fixture.again();
    assert_eq!(next.accounts.unfinished().len(), 0);
    assert_eq!(names(&next), ["default", "work"]);
    assert!(server_of(&next, key).exists());
    let before = next.calls().len();
    next.accounts.remove(key, false).await.unwrap();
    assert_eq!(args(&next)[before..], ["--version", "service stop"]);
    assert_eq!(next.homes(), 0);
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
        // It is asked with the home that the agent gets, and without the state of a sign-in.
        let database = fixture.home_of(key).join("opencode.db");
        let asks = is_added && command == "opencode" && why != Some(missing);
        let expected = asks.then(|| format!("--version|{}|", database.display()));
        assert_eq!(
            fixture.calls()[before..],
            Vec::from_iter(expected),
            "{case}"
        );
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
async fn removing_deletes_the_database_unless_a_server_stays_that_nobody_would_find_then() {
    let version = "--version".to_owned();
    let both = vec![version.clone(), "service stop".to_owned()];
    let fails = "`opencode service stop` exited with code 1";
    for (has_server, keeps, installed, without_sign_out, calls, stays) in [
        (true, false, "2.6.7", false, both.clone(), None),
        (true, true, "2.6.7", false, both, Some(fails)),
        // It would take the arguments for something else.
        (
            true,
            false,
            "1.19.6",
            false,
            vec![version],
            Some("this is version 1"),
        ),
        (true, true, "2.6.7", true, vec![], None),
        // There is nothing to end, so it does not matter what is installed.
        (false, true, "1.19.6", false, vec![], None),
    ] {
        let fixture = with_version("2.6.7");
        let key = add(&fixture, "work").await;
        assert!(!server_of(&fixture, key).exists());
        if has_server {
            fs::write(server_of(&fixture, key), "").unwrap();
        }
        install(&fixture, installed);
        if keeps {
            fixture.mark("keeps");
        }
        let before = fixture.calls().len();

        let removed = fixture.accounts.remove(key, without_sign_out).await;

        assert_eq!(args(&fixture)[before..], calls);
        if let Some(why) = stays {
            let error = text(&removed.unwrap_err());
            let start = "the account stays, because signing out failed: its server did not end: ";
            assert!(error.starts_with(start), "{error}");
            assert!(error.contains(why), "{error}");
            assert!(error.contains("--without-sign-out"), "{error}");
            assert!(!error.contains("s3cret"), "{error}");
            assert_eq!(names(&fixture), ["default", "work"]);
            assert!(fixture.home_of(key).join("opencode.db").exists());
        } else {
            removed.unwrap();
            assert_eq!(names(&fixture), ["default"]);
            assert_eq!(fixture.homes(), 0);
        }
    }
}

#[tokio::test]
async fn a_server_that_never_ends_keeps_the_account_after_a_limit() {
    let fixture = with_version("2.6.7");
    let key = add(&fixture, "work").await;
    fs::write(server_of(&fixture, key), "").unwrap();
    fixture.mark("stalls");
    let time_passes = async {
        let group = hanging(&fixture).await;
        pause();
        advance(Duration::from_secs(30)).await;
        resume();
        group
    };

    let (removed, group) = tokio::join!(fixture.accounts.remove(key, false), time_passes);

    let error = text(&removed.unwrap_err());
    assert!(error.contains("within 30s"), "{error}");
    until_gone(group).await;
    assert_eq!(names(&fixture), ["default", "work"]);
}

#[tokio::test]
async fn the_next_daemon_deletes_what_is_not_complete_unless_its_server_does_not_end() {
    for (unfinished, has_server, keeps, calls) in [
        (Unfinished::Adding, true, false, 2),
        // A person decides.
        (Unfinished::Adding, true, true, 2),
        (Unfinished::Adding, false, false, 0),
        (Unfinished::Removing, true, false, 2),
        (Unfinished::Removing, true, true, 2),
        (Unfinished::Deleting, true, false, 0),
    ] {
        let fixture = with_version("2.6.7");
        let key = add(&fixture, "work").await;
        if has_server {
            fs::write(server_of(&fixture, key), "").unwrap();
        }
        if keeps {
            fixture.mark("keeps");
        }
        fixture.accounts.mark(key, Some(unfinished)).unwrap();
        let before = fixture.calls().len();

        let next = fixture.again();
        let left = next.accounts.unfinished();
        next.accounts.clone().finish(left).await;

        assert_eq!(next.calls().len() - before, calls, "{unfinished:?}");
        if keeps {
            // Nobody would find the server without the home.
            for _ in 0..2 {
                assert_eq!(names(&next), ["default", "work?"], "{unfinished:?}");
                assert!(server_of(&next, key).exists());
                let error = text(&next.accounts.remove(key, false).await.unwrap_err());
                let why = "its server did not end: `opencode service stop` exited with code 1";
                assert!(error.starts_with(why), "{error}");
                assert!(error.contains("--without-sign-out"), "{error}");
            }
            next.accounts.remove(key, true).await.unwrap();
        }
        assert_eq!(names(&next), ["default"], "{unfinished:?}");
        assert_eq!(next.homes(), 0);
    }
}

#[tokio::test]
async fn the_logins_of_the_user_are_closed_to_an_agent_also_where_a_variable_has_moved_them() {
    let fixture = with_version("2.6.7");
    let key = add(&fixture, "work").await;
    fixture.accounts.choose(key).unwrap();
    let moved = BTreeMap::from([("XDG_DATA_HOME".to_owned(), "/of/the/user".to_owned())]);
    let environment = fixture.environment.with_overrides(&moved);
    let begun = { &fixture.accounts }.begin(opencode(), Wanted::Chosen, &environment);
    let home = begun.await.unwrap().home.clone().unwrap();
    assert_eq!(home.default, Path::new("/of/the/user/opencode"));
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
async fn a_look_that_a_disk_has_held_up_does_not_replace_what_a_later_one_saw() {
    let fixture = Fixture::new();
    fixture.register("web", "opencode", "opencode", "");
    let settings = fixture.nook.config_file();
    let made = crate::spawn::output(Command::new("mkfifo").arg(&settings)).unwrap();
    assert!(made.status.success());
    let accounts = fixture.accounts.clone();
    let first = spawn_blocking(move || accounts.look_again());
    let of_writer = settings.clone();
    let hangs = spawn_blocking(move || {
        wait_until(LONG, || {
            // Without a reader, this fails instead of waiting for one.
            let nonblocking = OFlags::NONBLOCK.bits().cast_signed();
            let mut options = fs::OpenOptions::new();
            { options.write(true).custom_flags(nonblocking) }.open(&of_writer)
        })
    });
    let pipe = hangs.await.unwrap();

    // The project goes, and then the disk answers.
    fs::remove_file(&settings).unwrap();
    fs::remove_file(fixture.nook.root().join("projects.toml")).unwrap();
    assert_eq!(fixture.accounts.look_again().unwrap().without_usage, []);
    drop(pipe);

    assert_eq!(first.await.unwrap().unwrap().without_usage, []);
    assert_eq!(fixture.accounts.watch().borrow().without_usage, []);
}
