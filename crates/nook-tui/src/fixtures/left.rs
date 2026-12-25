//! Processes that a step left running.

use nook_core::config::OnFail;
use nook_core::event::LeftProcess;
use nook_core::status::LeftRunning;
use nook_core::task::Task;

use super::*;
use crate::app::App;
use crate::reader::Results;
use crate::theme::Scheme;

/// Task 11 of [`like_the_design`], which passed. Its setup left something that could not be
/// found, and its gate a daemon of a build tool and a program whose arguments try to control
/// the terminal.
fn with_processes_left() -> (Task, Results) {
    let (mut tasks, _) = like_the_design();
    let overview = by_id(&mut tasks, 11).clone();
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    let left = |step: &str, name: &str, processes: &[(u32, &str)]| LeftRunning {
        step: step.to_owned(),
        run: 1,
        name: name.to_owned(),
        processes: { processes.iter() }
            .map(|&(pid, command)| LeftProcess {
                pid,
                command: command.to_owned(),
                started: None,
            })
            .collect(),
    };
    let of_test = [
        (4242, "/usr/bin/java -Xmx512m org.gradle.launcher.Daemon"),
        (4250, "node server.js\n--title=\u{1b}[31mred"),
    ];
    results.details.left_running = vec![
        left("setup", "setup", &[]),
        left("check-1", "test", &of_test),
    ];
    (overview, results)
}

/// The screens of [`with_processes_left`], by the name of the picture: what the gate left,
/// and what the setup left.
pub(crate) fn left_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let details = |keys| {
        let (overview, results) = with_processes_left();
        let (tasks, _) = like_the_design();
        let mut app = app(scheme, tasks);
        put(&mut app, overview);
        app.spaces.shown_mut().select(results.details.task.id);
        app.settle_details();
        render(&mut app, size.0, size.1);
        open(&mut app, results, &text_like_the_design);
        press_keys(&mut app, keys);
        app
    };
    // Below what was asked is the gate.
    vec![
        ("details-left-running", details("jj")),
        ("details-left-not-found", details("jjj")),
    ]
}

#[test]
fn what_a_gate_and_the_setup_left_running_is_in_the_details() {
    crate::golden::golden_screens(&crate::golden::TWO, left_screens);
}
