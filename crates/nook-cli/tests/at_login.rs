//! The service that starts the daemon when the person logs in. No test gives one to the real launchd
//! or systemd: the home is that of the test, and `systemctl` is a script.

mod common;

use std::path::PathBuf;
use std::process::{Command, Output};

use common::{StopDaemon, fail, pid_in_lock, succeed};
use nook_protocol::protocol::PROTOCOL_VERSION;
use nook_test_support::{TempHome, write_executable};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

/// As an installed one, in a home whose systemd makes and removes the link of a unit.
fn nook(home: &TempHome) -> Command {
    let bin = home.path().join("bin");
    let script = "#!/bin/sh\ncd \"$XDG_CONFIG_HOME/systemd/user\" || exit 1\n\
                  mkdir -p default.target.wants\n\
                  case \"$2\" in\n\
                  enable) ln -sf \"../$3\" \"default.target.wants/$3\" ;;\n\
                  disable) rm \"default.target.wants/$3\" ;;\n\
                  *) exit 1 ;;\n\
                  esac\n";
    if !bin.exists() {
        std::fs::create_dir(&bin).expect("the directory should be created");
        write_executable(&bin.join("systemctl"), script);
    }
    let path = std::env::var("PATH").expect("there is a PATH");
    let build = PathBuf::from(NOOK).canonicalize().expect("nook is built");
    let mut nook = home.command(NOOK);
    nook.env("PATH", format!("{}:{path}", bin.display()))
        .env("NOOK_TEST_REPLACES_BUILD", build)
        .env_remove("NOOK_TASK_ID");
    nook
}

fn daemon(home: &TempHome, action: &str) -> Output {
    { nook(home).args(["daemon", action]).output() }.expect("nook should run")
}

fn service(home: &TempHome) -> PathBuf {
    home.path().join(if cfg!(target_os = "macos") {
        "Library/LaunchAgents/dev.yournook.nook.daemon.plist"
    } else {
        ".config/systemd/user/nook.service"
    })
}

/// What the system would run at the login.
fn at_login(home: &TempHome) -> Vec<String> {
    let text = std::fs::read_to_string(service(home)).expect("the service should be there");
    if cfg!(target_os = "macos") {
        let (_, arguments) = text.split_once("<array>").expect("there are arguments");
        let (arguments, _) = arguments.split_once("</array>").expect("they end");
        let arguments = arguments.split("<string>").skip(1);
        let arguments = arguments.filter_map(|it| it.split_once("</string>"));
        arguments.map(|it| it.0.to_owned()).collect()
    } else {
        let start = text
            .lines()
            .find_map(|line| line.strip_prefix("ExecStart="));
        let start = start.expect("the unit should start something");
        start
            .split(' ')
            .map(|it| it.trim_matches('"').to_owned())
            .collect()
    }
}

#[test]
fn the_service_starts_one_daemon_and_goes_on_with_one_that_runs() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let none = "No nook daemon runs. The next command that needs one starts it.\n";
    let off = "It does not start when you log in. `nook daemon install` changes that.\n";
    assert_eq!(succeed(&daemon(&home, "status")), format!("{none}{off}"));

    let installed = succeed(&daemon(&home, "install"));
    let first = "The nook daemon starts when you log in, from the next time on.\n";
    assert!(installed.starts_with(first), "{installed}");
    assert_eq!(
        installed.contains("enable-linger"),
        cfg!(target_os = "linux")
    );
    // It changes nothing now.
    let on = "It starts when you log in.\n";
    assert_eq!(succeed(&daemon(&home, "status")), format!("{none}{on}"));

    let arguments = at_login(&home);
    let log_in = || {
        let mut started = nook(&home);
        // The system knows no variable of a shell.
        started.env_remove("PATH").env("PATH", "/usr/bin:/bin");
        let build = PathBuf::from(NOOK).canonicalize().expect("nook is built");
        assert_eq!(arguments[0], build.display().to_string());
        let started = started.args(&arguments[1..]).output();
        succeed(&started.expect("nook should run"));
        pid_in_lock(&home).expect("a daemon should run")
    };
    let pid = log_in();
    let runs = format!(
        "The nook daemon runs (process {pid}, protocol {PROTOCOL_VERSION}), with 0 active task(s) \
         or lead(s).\n"
    );
    assert_eq!(succeed(&daemon(&home, "status")), format!("{runs}{on}"));
    assert_eq!(
        log_in(),
        pid,
        "the second login finds the daemon of the first"
    );

    let uninstalled = succeed(&daemon(&home, "uninstall"));
    assert_eq!(
        uninstalled,
        "The nook daemon does not start when you log in.\n"
    );
    assert!(!service(&home).exists());
    assert_eq!(succeed(&daemon(&home, "status")), format!("{runs}{off}"));
}

#[test]
fn the_service_of_another_nook_is_named_and_replaced() {
    let home = TempHome::new();
    succeed(&daemon(&home, "install"));
    let text = std::fs::read_to_string(service(&home)).unwrap();
    std::fs::write(service(&home), text.replace(NOOK, "/opt/old/nook")).unwrap();
    let says = succeed(&daemon(&home, "status"));
    let other = format!(
        "Another nook starts when you log in, or this one with other data: {}. `nook daemon \
         install` puts this one in its place.\n",
        service(&home).display()
    );
    assert!(says.ends_with(&other), "{says}");
    succeed(&daemon(&home, "install"));
    assert_eq!(std::fs::read_to_string(service(&home)).unwrap(), text);
}

#[test]
fn neither_a_task_nor_a_build_for_developers_changes_it() {
    let home = TempHome::new();
    for action in ["install", "uninstall"] {
        let mut in_task = nook(&home);
        in_task.args(["daemon", action]).env("NOOK_TASK_ID", "1");
        let why = fail(&in_task.output().expect("nook should run"));
        assert!(why.contains("A person has to do that"), "{why}");
        let mut build = nook(&home);
        build
            .args(["daemon", action])
            .env_remove("NOOK_TEST_REPLACES_BUILD");
        let why = fail(&build.output().expect("nook should run"));
        assert!(why.contains("a build for developers"), "{why}");
    }
    assert!(!service(&home).exists());
}

/// A daemon that has the lock and no socket yet, as in the first moments.
#[test]
fn a_daemon_that_does_not_listen_is_starting_or_stopping() {
    let home = TempHome::new();
    std::fs::create_dir(home.nook_dir()).unwrap();
    let lock = std::fs::File::create(home.nook_dir().join("daemon.lock")).unwrap();
    lock.lock().unwrap();
    let says = succeed(&daemon(&home, "status"));
    let first = "The nook daemon is starting or stopping.\n";
    assert!(says.starts_with(first), "{says}");
}
