//! Tests of the commands that write the registry without the daemon: a terminal UI that is open
//! hears of it.

mod common;

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Output;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use common::{LONG, StopDaemon, repo, running_daemon, succeed};
use nook_client::{Attempt, attempt};
use nook_core::service::protocol::Response;
use nook_core::system::paths::{self, NookDir};
use nook_test_support::TempHome;

fn nook(home: &TempHome, dir: &Path, args: &[&str]) -> Output {
    home.command(env!("CARGO_BIN_EXE_nook"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("nook should run")
}

/// The folders of the projects, as a terminal UI hears of them: now, and after each change.
fn follow(home: &TempHome) -> Receiver<Vec<String>> {
    let Attempt::Ready(connection) = attempt(NookDir::new(home.nook_dir())).unwrap() else {
        panic!("the daemon should run");
    };
    let mut messages = connection.watch_projects().unwrap();
    let (sender, heard) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(Response::Projects(list)) = messages.next() {
            let folders = list.projects.iter().map(|listed| {
                let folder = listed.project.git_dir.parent().unwrap();
                folder.file_name().unwrap().to_string_lossy().into_owned()
            });
            if sender.send(folders.collect()).is_err() {
                return;
            }
        }
    });
    heard
}

/// Waits until the projects have exactly these folders.
#[track_caller]
fn hears(heard: &Receiver<Vec<String>>, folders: &[&str]) {
    loop {
        let now = heard.recv_timeout(LONG);
        if now.expect("nobody told the daemon") == folders {
            return;
        }
    }
}

#[test]
fn a_project_that_init_adds_and_one_that_is_relocated_reach_an_open_terminal_ui() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    succeed(&nook(&home, home.path(), &["daemon", "start"]));
    let heard = follow(&home);
    hears(&heard, &[]);

    let app = repo(&home, "app");
    succeed(&nook(&home, app.path(), &["init"]));
    hears(&heard, &["app"]);

    let moved = home.path().join("moved");
    std::fs::rename(app.path(), &moved).expect("the repository should be moved");
    succeed(&nook(&home, &moved, &["project", "relocate", "app"]));
    hears(&heard, &["moved"]);
}

#[test]
fn a_project_whose_nook_toml_cannot_be_written_is_told_too() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    succeed(&nook(&home, home.path(), &["daemon", "start"]));
    let heard = follow(&home);
    hears(&heard, &[]);
    let app = repo(&home, "app");
    let mut read_only = std::fs::metadata(app.path()).unwrap().permissions();
    let before = read_only.clone();
    std::os::unix::fs::PermissionsExt::set_mode(&mut read_only, 0o500);
    std::fs::set_permissions(app.path(), read_only).unwrap();

    let output = nook(&home, app.path(), &["init"]);

    std::fs::set_permissions(app.path(), before).unwrap();
    assert!(!output.status.success(), "{output:?}");
    hears(&heard, &["app"]);
}

#[test]
fn without_a_daemon_these_commands_start_none() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let app = repo(&home, "app");
    succeed(&nook(&home, app.path(), &["init"]));
    succeed(&nook(&home, app.path(), &["project", "relocate", "app"]));
    assert!(running_daemon(&home.nook_dir()).is_none());
    assert!(!home.nook_dir().join("daemon.lock").exists());
}

/// A handshake with a newer nook would stop an older daemon that is idle.
#[test]
fn an_older_daemon_gets_no_handshake_and_its_refusal_does_not_matter() {
    let home = TempHome::new();
    let app = repo(&home, "app");
    paths::create(&NookDir::new(home.nook_dir())).unwrap();
    let older = UnixListener::bind(NookDir::new(home.nook_dir()).socket()).unwrap();
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for stream in older.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            // The command may have gone on.
            let _ = reader.get_mut().write_all(b"{\"type\":\"of old\"}\n");
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    for args in [&["init"][..], &["project", "relocate", "app"]] {
        succeed(&nook(&home, app.path(), args));
        let line = lines.recv_timeout(LONG).expect("the daemon was not told");
        assert_eq!(line, "{\"type\":\"refresh_projects\"}\n");
    }
}

#[test]
fn a_daemon_that_does_not_answer_does_not_hold_these_commands_up() {
    let home = TempHome::new();
    let app = repo(&home, "app");
    paths::create(&NookDir::new(home.nook_dir())).unwrap();
    // It takes no connection, so nothing is ever answered.
    let silent = UnixListener::bind(NookDir::new(home.nook_dir()).socket()).unwrap();
    for args in [&["init"][..], &["project", "relocate", "app"]] {
        let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(app.path());
        let (sender, ended) = mpsc::channel();
        thread::spawn(move || sender.send(command.output().expect("nook should run")));
        // If it waits, it ends when the test does, which closes the socket.
        succeed(&ended.recv_timeout(LONG).expect("nook waits for the daemon"));
    }
    drop(silent);
}
