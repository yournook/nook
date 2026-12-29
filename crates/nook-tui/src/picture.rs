//! Pictures of screens, to compare them with those of the design. No test needs
//! them. This writes them into the directory of the build:
//!
//! ```text
//! cargo test -p nook-tui write_pictures -- --ignored --nocapture
//! ```

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use nook_core::config::OnFail;
use nook_core::event::PullRequest;
use nook_core::protocol::Response;
use nook_core::pull_request::{PullRequestCheckOutcome, ReviewVerdict};
use nook_core::task::{Task, TaskId};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::Event;
use ratatui::style::{Color, Modifier};

use crate::app::{App, Bottom};
use crate::fixtures::*;
use crate::parts::control;
use crate::reader::{Results, Source};
use crate::session::What;
use crate::text::width;
use crate::theme::Scheme;

/// The size of a cell, and the space around the screen.
const CELL: (u16, u16) = (9, 20);
const MARGIN: (u16, u16) = (18, 14);

/// The picture of the details in the highest terminal that has no row of buttons.
const SHORT: &str = "look-at-25-rows";

/// The first 8 colors of a terminal, which an agent in a picture can use, and the gray
/// after them.
const ANSI: [&str; 9] = [
    "#45475a", "#e0607e", "#5fae5a", "#c79a3c", "#5b8def", "#b57bea", "#4fb3a6", "#a6adc8",
    "#7f849c",
];

/// The screen as an SVG. A color of the terminal itself, which a screen without
/// colors has, is `ink` or `paper`.
fn svg(buffer: &Buffer, ink: &str, paper: &str) -> String {
    let area = buffer.area;
    let (w, h) = (
        area.width * CELL.0 + 2 * MARGIN.0,
        area.height * CELL.1 + 2 * MARGIN.1,
    );
    let color = |color: Color, default: &str| match color {
        Color::Rgb(red, green, blue) => format!("#{red:02x}{green:02x}{blue:02x}"),
        // Some that a terminal could have.
        Color::Indexed(index) => ANSI.get(usize::from(index)).unwrap_or(&default).to_string(),
        _ => default.to_owned(),
    };
    let around = color(buffer[(0, 1)].bg, paper);
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" \
         font-family=\"JetBrains Mono, Menlo, monospace\" font-size=\"15\">\n\
         <rect width=\"{w}\" height=\"{h}\" fill=\"{around}\"/>\n"
    );
    // The backgrounds first, so that they cover no part of a character.
    let mut texts = String::new();
    for y in 0..area.height {
        let top = MARGIN.1 + y * CELL.1;
        for x in 0..area.width {
            let cell = &buffer[(x, y)];
            let left = MARGIN.0 + x * CELL.0;
            let (mut fg, mut bg) = (color(cell.fg, ink), color(cell.bg, paper));
            if cell.modifier.contains(Modifier::REVERSED) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if bg != around {
                // A little wider than the cell, so that no line is left between two.
                let wide = f32::from(CELL.0) + if x + 1 < area.width { 0.5 } else { 0.0 };
                let _ = writeln!(
                    out,
                    "<rect x=\"{left}\" y=\"{top}\" width=\"{wide}\" height=\"{}\" fill=\"{bg}\"/>",
                    CELL.1
                );
            }
            let symbol = cell.symbol();
            if symbol.trim().is_empty() || width(symbol) == 0 {
                continue;
            }
            let symbol = symbol
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let bold = if cell.modifier.contains(Modifier::BOLD) {
                " font-weight=\"bold\""
            } else {
                ""
            };
            let dim = if cell.modifier.contains(Modifier::DIM) {
                " opacity=\"0.55\""
            } else {
                ""
            };
            let _ = writeln!(
                texts,
                "<text x=\"{left}\" y=\"{}\" fill=\"{fg}\"{bold}{dim}>{symbol}</text>",
                top + 15
            );
            if cell.modifier.contains(Modifier::UNDERLINED) {
                // A line of its own, so that it has no gap between two characters.
                let _ = writeln!(
                    texts,
                    "<rect x=\"{left}\" y=\"{}\" width=\"{}\" height=\"1\" fill=\"{fg}\"{dim}/>",
                    top + 17,
                    CELL.0
                );
            }
        }
    }
    out + &texts + "</svg>\n"
}

/// The board with task 18 chosen, as in the pictures of the design.
fn board(scheme: Scheme, size: (u16, u16)) -> App {
    let (tasks, results) = like_the_design();
    let chosen = results.details.task.id;
    let mut app = app(scheme, tasks);
    app.spaces.shown_mut().select(chosen);
    app.settle_details();
    render(&mut app, size.0, size.1);
    give_results(&mut app, results);
    app
}

fn details(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = board(scheme, size);
    let (_, results) = like_the_design();
    open(&mut app, results, &text_like_the_design);
    app
}

fn after(mut app: App, keys: &str) -> App {
    press_keys(&mut app, keys);
    app
}

/// The details of task 11, which has a pull request.
fn with_pull_request(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = chosen(scheme, size, 11);
    let mut overview = app.spaces.shown().selected_task().unwrap().clone();
    overview.pull_request = Some(PullRequest {
        title: "Use the new logger in the mailer".to_owned(),
        ..pull_request(11)
    });
    put(&mut app, overview.clone());
    let files = [
        ("src/mailer.rs", Some((12, 5))),
        ("src/log.rs", Some((3, 0))),
    ];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    let results = checked(results, "test", 0, OnFail::Fail);
    open(&mut app, results, &text_like_the_design);
    app
}

/// The board of [`like_the_design_with_pull_requests`].
fn with_pull_requests(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = app(scheme, like_the_design_with_pull_requests());
    render(&mut app, size.0, size.1);
    app
}

/// The board of [`like_the_design_and_run_again`].
fn with_runs(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = app(scheme, like_the_design_and_run_again());
    render(&mut app, size.0, size.1);
    app
}

/// The pictures of what GitHub says about the pull request of a task, but for those of
/// [`pull_request_screens`].
fn pull_request_pictures(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let details = |name, status| (name, review_details(scheme, size, status));
    let fix = |status, keys| after(review_details(scheme, size, status), keys);
    let approved = || {
        let passed = with_check(github(), "test", PullRequestCheckOutcome::Passed);
        with_review(passed, "mika", ReviewVerdict::Approved, false)
    };
    vec![
        ("pull-request-retry", pull_request_of_a_retry(scheme, size)),
        ("board-pull-request", with_pull_requests(scheme, size)),
        ("board-ready-pull-requests", {
            let mut app = app(scheme, ready_pull_requests());
            render(&mut app, size.0, size.1);
            app
        }),
        details("details-pull-request-ready", approved()),
        details("details-pull-request-running", {
            let running = PullRequestCheckOutcome::Running;
            with_check(github(), "test", running)
        }),
        (
            "details-pull-request-other-commits-merge",
            fix(other_commits(), "m"),
        ),
        ("merge", fix(approved(), "m")),
        ("close", fix(approved(), "XAnother way is better.")),
        ("show-pull-request", fix(approved(), "P")),
        ("show-issue", after(board(scheme, size), "P")),
        (
            "closed-merged",
            after(with_pull_requests(scheme, size), "v"),
        ),
    ]
}

/// The pictures of the usage of Claude Code alone. [`usage_of_two_screens`] has those with
/// Codex.
fn usage_pictures(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let with = |usage, keys| {
        let mut app = board(scheme, size);
        app.usage = Some(usage);
        after(app, keys)
    };
    let mut with_message = with(usage([5, 49]), "");
    with_message.bottom = Bottom::done("The project is now called api.");
    let failed = failed_after(Duration::from_mins(12), [5, 49]);
    vec![
        ("usage-board", with(usage([5, 49]), "")),
        ("usage-board-near", with(usage([85, 49]), "")),
        ("usage-board-first-try", with(first_try(), "")),
        ("usage-board-message", with_message),
        ("usage", with(usage([5, 49]), "u")),
        ("usage-near", with(usage([85, 49]), "u")),
        ("usage-failed", with(failed, "u")),
        ("usage-unavailable", with(no_plan(), "u")),
    ]
}

/// The pictures of what runs: a gate under the board and in the details, where the one
/// after it is also chosen, the same for a task whose later gates did not run and for a
/// gate that waits for that of another task, and the board while the motion is off. Also
/// the board with what is quiet and an agent that waits for the user, and the details of
/// that one. The marks are those of the time of every drawing here.
fn running_pictures(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let gate = |(overview, results): (Task, Results)| {
        let mut app = board(scheme, size);
        let id = overview.id;
        put(&mut app, overview);
        app.spaces.shown_mut().select(id);
        app.settle_details();
        (app, results)
    };
    let with_results = |(mut app, results)| {
        give_results(&mut app, results);
        app
    };
    let under_the_board = with_results(gate(third_gate_runs()));
    let waits = |of| with_results(gate(last_gate_waits(of)));
    let (mut waits_in_the_details, results) = gate(last_gate_waits(Some("web")));
    open(&mut waits_in_the_details, results, &|_| {
        [String::new(), String::new()]
    });
    let (mut in_the_details, results) = gate(third_gate_runs());
    let log = "running 212 tests\ntest date::a_leap_year ... ok\ntest date::a_week ... ok\n";
    let read = |_: &Source| [log.to_owned(), String::new()];
    open(&mut in_the_details, results, &read);
    // The gate below the one that runs has not run yet.
    let (mut to_come, results) = gate(third_gate_runs());
    open(&mut to_come, results, &read);
    press_keys(&mut to_come, "j");
    let (mut did_not_run, results) = gate(second_gate_failed());
    let log = "warning: unused variable: `quote`\nerror: could not compile `export`\n";
    let read = |_: &Source| [log.to_owned(), String::new()];
    open(&mut did_not_run, results, &read);
    let mut still = board(scheme, size);
    still.has_motion = false;
    let mut quiet = app(scheme, like_the_design_and_quiet());
    render(&mut quiet, size.0, size.1);
    let (mut waits_for_you, results) = {
        let overview = waits_for_the_user(18);
        let results = crate::fixtures::results(&overview);
        gate((overview, results))
    };
    open(&mut waits_for_you, results, &|_| {
        [String::new(), String::new()]
    });
    vec![
        ("board-quiet", quiet),
        ("details-waits", waits_for_you),
        ("board-gate-runs", under_the_board),
        ("details-gate-runs", in_the_details),
        ("details-gate-to-come", to_come),
        (
            "board-gates-did-not-run",
            with_results(gate(second_gate_failed())),
        ),
        ("details-gates-did-not-run", did_not_run),
        ("board-gate-waits", waits(None)),
        ("board-gate-waits-elsewhere", waits(Some("web"))),
        ("details-gate-waits-elsewhere", waits_in_the_details),
        ("board-motion-off", still),
    ]
}

/// The details of task 21, whose gate `mutants` did not finish, among the tasks of the
/// design.
fn did_not_finish_details(scheme: Scheme, size: (u16, u16)) -> App {
    let (mut tasks, _) = like_the_design();
    let (overview, results) = did_not_finish();
    tasks.retain(|other| other.id != overview.id);
    tasks.push(overview.clone());
    let mut app = app(scheme, tasks);
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(overview.id);
    open(&mut app, results, &text_like_the_design);
    app
}

/// The board with the task `id` chosen.
fn chosen(scheme: Scheme, size: (u16, u16), id: u64) -> App {
    let mut app = board(scheme, size);
    app.spaces.shown_mut().select(TaskId::new(id).unwrap());
    app
}

#[test]
#[ignore = "it writes pictures and checks nothing"]
#[expect(clippy::too_many_lines, reason = "it is a list of screens")]
fn write_pictures() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pictures");
    std::fs::create_dir_all(&target).unwrap();
    for (scheme, ink, paper) in [
        (Scheme::Dark, "", ""),
        (Scheme::Light, "", ""),
        (Scheme::Plain, "#dddddd", "#000000"),
    ] {
        for size in [(120, 34), (80, 24)] {
            let pictures = vec![
                ("board", board(scheme, size)),
                ("board-run-again", with_runs(scheme, size)),
                ("details", details(scheme, size)),
                ("approve", after(details(scheme, size), "a")),
                (
                    "reject",
                    after(details(scheme, size), "rThe old limit has to stay."),
                ),
                (
                    "new-task",
                    after(
                        board(scheme, size),
                        "nShow a warning when the trial ends in 3 days",
                    ),
                ),
                (
                    "new-task-long",
                    after(board(scheme, size), &format!("n{LONG_PROMPT}")),
                ),
                ("new-task-issues", after(board(scheme, size), "n\u{14}")),
                (
                    "new-task-from-issue",
                    after(after(board(scheme, size), "n\u{14}"), "\n"),
                ),
                ("asked-from-issue", after(details(scheme, size), "o")),
                ("keys", after(board(scheme, size), " ")),
                ("help", after(board(scheme, size), "?")),
                ("help-card", after(board(scheme, size), "?jjj")),
                ("help-decisions", after(details(scheme, size), "?")),
                ("help-keys", after(board(scheme, size), "?k")),
                ("keys-details", after(details(scheme, size), " ")),
                ("details-failed", {
                    let mut app = chosen(scheme, size, 17);
                    let overview = app.spaces.shown().selected_task().unwrap().clone();
                    let results = changed(
                        results(&overview),
                        &["Export the customer list"],
                        &[("src/export.rs", Some((48, 3)))],
                    );
                    let results = checked(results, "lint", 0, OnFail::Fail);
                    let log = "running 12 tests\ntest export::quotes_a_comma ... FAILED\n";
                    let read = |_: &Source| [log.to_owned(), String::new()];
                    open(&mut app, checked(results, "test", 101, OnFail::Fail), &read);
                    app
                }),
                ("recheck", {
                    let mut app = after(board(scheme, size), "c");
                    give_results(&mut app, like_the_design().1);
                    app
                }),
                (
                    "details-did-not-finish",
                    did_not_finish_details(scheme, size),
                ),
                (
                    "more-time",
                    after(did_not_finish_details(scheme, size), "c"),
                ),
                ("drop", after(board(scheme, size), "D")),
                ("closed", after(board(scheme, size), "v")),
                ("closed-keys", after(board(scheme, size), "v ")),
                ("closed-resume", after(board(scheme, size), "vt")),
                ("no-closed", after(app(scheme, vec![]), "v")),
                ("fix", after(chosen(scheme, size, 17), "f")),
                ("retry", after(chosen(scheme, size, 17), "T")),
                ("stop", after(chosen(scheme, size, 20), "s")),
                ("pull-request", after(chosen(scheme, size, 11), "p")),
                ("details-pull-request", with_pull_request(scheme, size)),
                ("no-task", app(scheme, vec![])),
                ("talk", talking_like_the_design(scheme, size)),
                ("talk-decided", {
                    let mut app = talking_like_the_design(scheme, size);
                    app.event(Event::Key(control('g')));
                    after(app, "a")
                }),
                ("talk-keys", {
                    let mut app = talking_like_the_design(scheme, size);
                    app.event(Event::Key(control('g')));
                    after(app, " ")
                }),
                ("talk-changes", {
                    let mut app = talking_like_the_design(scheme, size);
                    app.event(Event::Key(control('g')));
                    after(app, if size.0 < 100 { "d" } else { "" })
                }),
                ("talk-checks", {
                    let mut app = talking_like_the_design(scheme, size);
                    tell(&mut app, What::Message(Response::SessionEnded));
                    let running = app
                        .spaces
                        .shown()
                        .live
                        .task(TaskId::new(18).unwrap())
                        .unwrap();
                    let checks = Task {
                        prompt: running.prompt.clone(),
                        interactive: true,
                        ..verifying(18, (2, 4, "lint"), 4)
                    };
                    put(&mut app, checks);
                    app
                }),
                (
                    "new-task-talk",
                    after(
                        board(scheme, size),
                        "nShow a warning when the trial ends in 3 days\t\t ",
                    ),
                ),
            ];
            let more = [
                // One line for each feature.
                pull_request_pictures(scheme, size),
                pull_request_screens(scheme, size),
                usage_pictures(scheme, size),
                usage_of_two_screens(scheme, size),
                accounts_screens(scheme, size),
                running_pictures(scheme, size),
                asked_screens(scheme, size),
                behind_screens(scheme, size),
                closing_screens(scheme, size),
                conflicts_screens(scheme, size),
                disk_screens(scheme, size),
                history_screens(scheme, size),
                lead_screens(scheme, size),
                left_screens(scheme, size),
                limit_wait_screens(scheme, size),
                pulled_screens(scheme, size),
                made_screens(scheme, size),
                by_hand_screens(scheme, size),
                new_project_screens(scheme, size),
                note_screens(scheme, size),
                operations_screens(scheme, size),
                prompt_screens(scheme, size),
                queue_screens(scheme, size),
                reach_screens(scheme, size),
                relations_screens(scheme, size),
                resume_screens(scheme, size),
                retry_stop_screens(scheme, size),
                room_screens(scheme, size),
                earlier_screens(scheme, size),
                stop_screens(scheme, size),
                sync_screens(scheme, size),
                schedule_screens(scheme, size),
                review_screens(scheme, size),
                waits_screens(scheme, size),
                machine_screens(scheme, size),
                group_screens(scheme, size),
                project_key_screens(scheme, size),
                rerun_ci_screens(scheme, size),
                look_at_screens(scheme, size),
                below_screens(scheme, size),
                vec![(SHORT, six_reasons(scheme))],
            ];
            for (name, mut app) in pictures.into_iter().chain(more.into_iter().flatten()) {
                let scheme = format!("{scheme:?}").to_lowercase();
                let file = target.join(format!("{name}-{}-{scheme}.svg", size.0));
                let height = if name == SHORT { 25 } else { size.1 };
                let picture = svg(&render(&mut app, size.0, height), ink, paper);
                std::fs::write(&file, picture).unwrap();
                println!("{}", file.display());
            }
        }
    }
}

/// The board in the widths that [`write_pictures`] does not have, in dark and light
/// colors, to see how the columns share the room. They are beside the others, in the same
/// directory.
#[test]
#[ignore = "it writes pictures and checks nothing"]
fn write_pictures_of_the_columns() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pictures");
    std::fs::create_dir_all(&target).unwrap();
    for scheme in [Scheme::Dark, Scheme::Light] {
        for size in [(100, 30), (160, 40)] {
            for name in [
                "board",
                "board-run-again",
                "board-pull-request",
                "board-ready-pull-requests",
            ] {
                let mut app = match name {
                    "board" => board(scheme, size),
                    "board-run-again" => with_runs(scheme, size),
                    "board-pull-request" => with_pull_requests(scheme, size),
                    _ => app(scheme, ready_pull_requests()),
                };
                let scheme = format!("{scheme:?}").to_lowercase();
                let file = target.join(format!("{name}-{}-{scheme}.svg", size.0));
                let picture = svg(&render(&mut app, size.0, size.1), "", "");
                std::fs::write(&file, picture).unwrap();
                println!("{}", file.display());
            }
        }
    }
}

/// The screens of the list of projects, in dark and light colors, to compare them
/// with those of the design. They are beside the others, in the same directory.
#[test]
#[ignore = "it writes pictures and checks nothing"]
fn write_pictures_of_the_projects() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pictures");
    std::fs::create_dir_all(&target).unwrap();
    for scheme in [Scheme::Dark, Scheme::Light] {
        let screens = [
            ("projects-list-keys", (118, 34), "\u{10}j"),
            ("projects-board-keys", (118, 34), ""),
            ("projects-80-head", (80, 24), ""),
            ("projects-80-overlay", (80, 24), "\u{10}"),
            ("projects-none", (118, 34), ""),
            ("add-a-project", (118, 34), "\u{10}n"),
            ("add-a-project", (80, 24), "\u{10}n"),
            ("rename-a-project", (118, 34), "\u{10}e"),
            ("rename-a-project", (80, 24), "\u{10}e"),
            ("remove-a-project", (118, 34), "\u{10}D"),
            ("remove-a-project", (80, 24), "\u{10}D"),
        ];
        for (name, size, keys) in screens {
            let mut app = if name == "projects-none" {
                no_project(scheme)
            } else {
                managing(scheme)
            };
            press_keys(&mut app, keys);
            let scheme = format!("{scheme:?}").to_lowercase();
            let file = target.join(format!("{name}-{}-{scheme}.svg", size.0));
            std::fs::write(&file, svg(&render(&mut app, size.0, size.1), "", "")).unwrap();
            println!("{}", file.display());
        }
    }
}

#[test]
fn a_picture_has_the_colors_and_the_text_of_the_screen() {
    let buffer = render(&mut board(Scheme::Dark, (80, 24)), 80, 24);

    let picture = svg(&buffer, "", "");

    // The background, the one of the first row, and the first letter of `nook`.
    assert!(picture.contains("height=\"508\" fill=\"#1e1e2e\""));
    assert!(
        picture.contains("<rect x=\"18\" y=\"14\" width=\"9.5\" height=\"20\" fill=\"#181825\"")
    );
    let letter = "<text x=\"27\" y=\"29\" fill=\"#cba6f7\" font-weight=\"bold\">n</text>";
    assert!(picture.contains(letter), "{picture}");
}
