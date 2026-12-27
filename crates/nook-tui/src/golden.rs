//! The screen at two sizes, in dark and light colors, in 256 colors, and without
//! color, as text and as the spans of cells with their colors. Run with
//! `UPDATE_GOLDEN=1` to write the files again.

use std::fmt::Write as _;
use std::time::Duration;

use nook_core::config::OnFail;
use nook_core::dependency::Holder;
use nook_core::event::{Decider, Decision, Verdict};
use nook_core::protocol::Response;
use nook_core::pull_request::{PullRequestCheckOutcome, ReviewVerdict};
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::usage::LimitKind;
use nook_test_support::assert_golden;
use ratatui::buffer::{Buffer, Cell};
use ratatui::crossterm::event::{Event, KeyCode, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::App;
use crate::canvas::Canvas;
use crate::field::Field;
use crate::fixtures::*;
use crate::help::Topic;
use crate::parts::control;
use crate::project_form::Change;
use crate::reader::Results;
use crate::select::Place;
use crate::session::What;
use crate::theme::{Depth, Hue, Scheme, Theme};

const SIZES: [(u16, u16); 2] = [(80, 24), (120, 34)];

/// The sizes of the screens with the list of projects: too narrow to have it
/// beside the board, the narrowest that has it, and a wide one.
const PROJECT_SIZES: [(u16, u16); 3] = [(80, 24), (118, 34), (160, 40)];

/// One task in each state.
fn each_state() -> Vec<Task> {
    vec![
        task(1, TaskState::Queued, "waits for a slot", 40),
        task(2, TaskState::Preparing, "a slot became free", 3),
        task(3, TaskState::Running, "setup finished", 480),
        verifying(4, (2, 4, "lint"), 70),
        task(5, TaskState::Passed, "all checks passed", 5 * 3600),
        task(6, TaskState::Failed, "test: exit code 101", 25 * 60),
        Task {
            previous_state: Some(TaskState::Running),
            ..task(7, TaskState::Error, "agent: exit code 1", 3700)
        },
        task(8, TaskState::Cleaned, "removed the worktree", 3 * 86400),
        task(
            9,
            TaskState::NeedsReview,
            "the task changed nothing",
            12 * 60,
        ),
    ]
}

/// More tasks than rows, in every group.
fn many() -> Vec<Task> {
    let states = [
        TaskState::Failed,
        TaskState::Running,
        TaskState::Passed,
        TaskState::Queued,
        TaskState::Error,
    ];
    (1..=40)
        .map(|id| {
            let state = states[usize::try_from(id % 5).unwrap()];
            task(id, state, "because of the test", id * 97)
        })
        .collect()
}

/// The four ways a terminal can show the colors.
const THEMES: [(&str, Scheme, Depth); 4] = [
    ("dark", Scheme::Dark, Depth::Exact),
    ("light", Scheme::Light, Depth::Exact),
    ("256", Scheme::Dark, Depth::Fixed),
    ("plain", Scheme::Plain, Depth::Exact),
];

/// The text of the screen, and the spans of cells that do not look like text on
/// the ground, with the names of their colors.
fn describe(buffer: &Buffer, theme: Theme) -> String {
    let mut usual = [Cell::EMPTY];
    usual[0].set_style(theme.ground(Hue::Ground));
    theme.fit(&mut usual);
    let [usual] = usual;
    let look_of = |cell: &Cell| {
        let mut look = Vec::new();
        // The color of a blank cell cannot be seen.
        if cell.symbol() != " " && cell.fg != usual.fg {
            look.push(theme.name(cell.fg));
        }
        if cell.bg != usual.bg {
            look.push(format!("on {}", theme.name(cell.bg)));
        }
        let modifier = if cell.symbol() == " " {
            cell.modifier & Modifier::REVERSED
        } else {
            cell.modifier
        };
        if !modifier.is_empty() {
            look.push(format!("{modifier:?}").to_lowercase());
        }
        look.join(" ")
    };
    let mut out = text(buffer);
    out.push_str("\n--- styles\n");
    for y in 0..buffer.area.height {
        let mut spans: Vec<(u16, u16, String)> = Vec::new();
        for x in 0..buffer.area.width {
            let look = look_of(&buffer[(x, y)]);
            match spans.last_mut() {
                Some((_, to, last)) if *last == look => *to = x,
                _ => spans.push((x, x, look)),
            }
        }
        for (from, to, look) in spans {
            if !look.is_empty() {
                let _ = writeln!(out, "{y}:{from}-{to} {look}");
            }
        }
    }
    out
}

fn golden(name: &str, themes: &[&str], tasks: &[Task], moves: usize, size: (u16, u16)) {
    golden_of(name, themes, size, || {
        let mut app = app(Scheme::Dark, tasks.to_vec());
        // The first drawing tells the app how it is laid out.
        render(&mut app, size.0, size.1);
        app.step(isize::try_from(moves).unwrap());
        app
    });
}

/// The screen of the app that `make` gives, in some of the [`THEMES`].
pub(crate) fn golden_of(name: &str, themes: &[&str], size: (u16, u16), make: impl Fn() -> App) {
    for theme in THEMES {
        if themes.contains(&theme.0) {
            golden_in(name, theme, size, make());
        }
    }
}

/// The screen of `app` in one of the [`THEMES`].
fn golden_in(
    name: &str,
    (theme_name, scheme, depth): (&str, Scheme, Depth),
    size: (u16, u16),
    mut app: App,
) {
    app.theme = Theme::new(scheme, depth);
    let buffer = render(&mut app, size.0, size.1);
    let file = format!(
        "{}/tests/golden/{name}-{}x{}-{theme_name}.txt",
        env!("CARGO_MANIFEST_DIR"),
        size.0,
        size.1
    );
    assert_golden(&file, &describe(&buffer, app.theme));
}

/// The screens that a feature gives by name, for these files and for the pictures, in
/// some of the [`THEMES`]. The test that calls this can be next to the screens.
pub(crate) fn golden_screens(
    themes: &[&str],
    screens: impl Fn(Scheme, (u16, u16)) -> Vec<(&'static str, App)>,
) {
    for size in SIZES {
        for theme in THEMES {
            if themes.contains(&theme.0) {
                for (name, app) in screens(Scheme::Dark, size) {
                    golden_in(name, theme, size, app);
                }
            }
        }
    }
}

/// What has to be looked at in every theme, and what in one with colors and in the
/// one without.
pub(crate) const ALL: [&str; 4] = ["dark", "light", "256", "plain"];
pub(crate) const TWO: [&str; 2] = ["dark", "plain"];

#[test]
fn a_board_with_no_task_says_how_to_start_one() {
    for size in SIZES {
        golden("no-task", &TWO, &[], 0, size);
    }
}

#[test]
fn a_task_in_each_state_is_in_its_group_with_its_mark() {
    for size in SIZES {
        golden("each-state", &ALL, &each_state(), 0, size);
    }
}

#[test]
fn a_task_that_waits_for_others_says_on_its_card_what_holds_it_back() {
    let failed = task(6, TaskState::Failed, "test: exit code 101", 25 * 60);
    let waiting = Task {
        after: vec![failed.id],
        held_back_by: vec![Holder {
            task: failed.id,
            state: failed.state,
        }],
        ..task(
            7,
            TaskState::Waiting,
            "a task that it needs is not done",
            40,
        )
    };
    for size in SIZES {
        golden("waiting", &TWO, &[failed.clone(), waiting.clone()], 0, size);
    }
}

#[test]
fn more_tasks_than_rows_scroll_to_the_chosen_one_and_count_the_rest() {
    for size in SIZES {
        golden("many-tasks", &TWO, &many(), 7, size);
    }
}

/// The board that the pictures show, with the results of the chosen task.
fn like_the_pictures(size: (u16, u16)) -> App {
    let (tasks, results) = like_the_design();
    let mut app = app(Scheme::Dark, tasks);
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(&mut app, size.0, size.1);
    give_results(&mut app, results);
    app
}

fn with_usage(size: (u16, u16), shares: [u32; 2]) -> App {
    let mut app = like_the_pictures(size);
    app.usage = Some(usage(shares));
    app
}

#[test]
fn the_board_of_the_pictures_has_the_results_of_the_chosen_task_below() {
    for size in SIZES {
        golden_of("like-the-design", &ALL, size, || like_the_pictures(size));
    }
}

#[test]
fn the_details_of_the_pictures_point_at_the_line_that_matters() {
    for size in SIZES {
        golden_of("details-like-the-design", &ALL, size, || {
            let mut app = like_the_pictures(size);
            let (_, results) = like_the_design();
            open(&mut app, results, &text_like_the_design);
            app
        });
    }
}

/// The screen of `make` after `keys`, with the agents of a `nook.toml`.
fn after_keys(name: &str, themes: &[&str], make: impl Fn((u16, u16)) -> App, keys: &str) {
    for size in SIZES {
        golden_of(name, themes, size, || {
            let mut app = make(size);
            press_keys(&mut app, keys);
            if name == "new-task-from-issue" {
                press_keys(&mut app, "\n");
            }
            app
        });
    }
}

#[test]
fn each_dialog_says_what_it_does_and_lists_what_there_is_to_know() {
    let open_task = |size| {
        let mut app = like_the_pictures(size);
        let (_, results) = like_the_design();
        open(&mut app, results, &text_like_the_design);
        app
    };
    let with_chosen = |id: u64| {
        move |size| {
            let mut app = like_the_pictures(size);
            app.spaces.shown_mut().select(TaskId::new(id).unwrap());
            app.settle_details();
            app
        }
    };
    after_keys("approve", &ALL, open_task, "a");
    after_keys("reject", &TWO, open_task, "rKeep the limit");
    after_keys("new-task", &ALL, like_the_pictures, "nFix it");
    let long = format!("n{LONG_PROMPT}");
    after_keys("new-task-long", &ALL, like_the_pictures, &long);
    after_keys("new-task-issues", &ALL, like_the_pictures, "n\u{14}");
    after_keys("new-task-from-issue", &ALL, like_the_pictures, "n\u{14}");
    after_keys("asked-from-issue", &ALL, open_task, "o");
    let rechecking = |size| {
        let mut app = like_the_pictures(size);
        press_keys(&mut app, "c");
        give_results(&mut app, like_the_design().1);
        app
    };
    after_keys("recheck", &TWO, rechecking, "");
    after_keys("drop", &TWO, like_the_pictures, "D");
    after_keys("stop", &TWO, with_chosen(20), "s");
    after_keys("fix", &ALL, with_chosen(17), "f");
    after_keys("retry", &TWO, with_chosen(17), "T");
    after_keys("cancel", &TWO, with_chosen(23), "D");
    after_keys("pull-request", &ALL, with_chosen(11), "p");
    let of_a_retry = |size| pull_request_of_a_retry(Scheme::Dark, size);
    after_keys("pull-request-retry", &TWO, of_a_retry, "");
}

/// Confirms the open dialog, which the daemon refuses.
fn refuse(app: &mut App) {
    let why = "the task was changed by another client while this dialog was open, so nothing \
               was done; close it with esc, look at the task again in its details, and then \
               decide whether you still want to do this, because the answer may be another one";
    app.event(Event::Key(KeyCode::Enter.into()));
    let form = app.form.as_ref().expect("a dialog is open");
    assert!(form.sending, "{:?}", form.error);
    app.answered(answers::done(
        form.number,
        app.spaces.shown().project.clone(),
        form.purpose,
        Err(why.to_owned()),
    ));
    // A dialog with a plan asks for it again.
    press_keys(app, "");
}

#[test]
fn in_60_columns_each_dialog_shows_an_error_above_its_buttons() {
    let size = (60, 24);
    let board = || like_the_pictures(size);
    let review = || {
        let mut app = board();
        open(&mut app, like_the_design().1, &named);
        app
    };
    let failed = || {
        let (overview, results) = did_not_finish();
        let mut app = app(Scheme::Dark, vec![overview]);
        render(&mut app, size.0, size.1);
        app.spaces.shown_mut().select(results.details.task.id);
        open(&mut app, results, &named);
        app
    };
    let passed = || {
        let mut app = board();
        app.spaces.shown_mut().select(TaskId::new(11).unwrap());
        app.settle_details();
        app
    };
    let ready = || {
        let status = with_review(github(), "mika", ReviewVerdict::Approved, false);
        review_details(Scheme::Dark, size, status)
    };
    let dialogs: [(&str, &dyn Fn() -> App, &str); 11] = [
        ("approve", &review, "a"),
        ("reject", &review, "rToo slow"),
        ("new-task", &board, "nFix it"),
        ("drop", &board, "D"),
        ("more-time", &failed, "c"),
        ("fix", &failed, "f"),
        ("resume", &failed, "t"),
        ("retry", &failed, "TTry again"),
        ("pull-request", &passed, "p"),
        ("merge", &ready, "m"),
        ("close", &ready, "X"),
    ];
    for (name, make, keys) in dialogs {
        golden_of(&format!("refused-{name}"), &["dark"], size, || {
            let mut app = make();
            press_keys(&mut app, keys);
            // What was not shown cannot be confirmed.
            render(&mut app, size.0, size.1);
            refuse(&mut app);
            app
        });
    }
    golden_of("new-task-issues", &["dark"], size, || {
        let mut app = board();
        press_keys(&mut app, "n\u{14}");
        app
    });
}

#[test]
fn a_long_reason_why_there_is_no_plan_is_whole() {
    let why = "the branch nook/11 cannot be pushed, because the repository has no remote that \
               git may push to; add one with `git remote add origin <url>`, or choose one with \
               `git config remote.pushDefault <name>`, log in with `gh auth login` if it is on \
               GitHub, and then open this dialog again";
    for size in [(60, 24), (80, 24)] {
        golden_of("pull-request-no-plan", &["dark"], size, || {
            let mut app = like_the_pictures(size);
            app.spaces.shown_mut().select(TaskId::new(11).unwrap());
            app.settle_details();
            app.event(Event::Key(KeyCode::Char('p').into()));
            let form = app.form.as_ref().expect("a dialog is open").number;
            app.answered(answers::plan(form, Err(why.to_owned())));
            app
        });
    }
}

#[test]
fn what_was_asked_has_every_run_and_what_nook_added() {
    golden_screens(&ALL, asked_screens);
    let narrow = (60, 24);
    golden_of("asked-resumed", &["dark"], narrow, || {
        let mut screens = asked_screens(Scheme::Dark, narrow).into_iter();
        screens
            .find(|(name, _)| *name == "asked-resumed")
            .unwrap()
            .1
    });
}

#[test]
fn a_note_of_the_agent_is_on_the_card_in_the_details_and_in_the_question() {
    golden_screens(&ALL, note_screens);
}

#[test]
fn the_conversation_of_the_pictures_has_the_screen_of_the_agent_in_it() {
    let talking = |size| talking_like_the_design(Scheme::Dark, size);
    after_keys("talk", &ALL, talking, "");
    for size in SIZES {
        golden_of("talk-decided", &TWO, size, || {
            let mut app = talking(size);
            app.event(Event::Key(control('g')));
            press_keys(&mut app, "a");
            app
        });
        golden_of("talk-keys", &TWO, size, || {
            let mut app = talking(size);
            app.event(Event::Key(control('g')));
            press_keys(&mut app, " ");
            app
        });
        // On a narrow screen, they take the place of the agent.
        golden_of("talk-changes", &ALL, size, || {
            let mut app = talking(size);
            app.event(Event::Key(control('g')));
            if size.0 < 100 {
                press_keys(&mut app, "d");
            }
            app
        });
        golden_of("talk-ended", &TWO, size, || {
            let mut app = talking(size);
            tell(&mut app, What::Message(Response::SessionEnded));
            let checks = Task {
                interactive: true,
                ..verifying(18, (2, 4, "lint"), 4)
            };
            put(&mut app, checks);
            app
        });
    }
    after_keys("new-task-talk", &TWO, like_the_pictures, "nFix it\t\t ");
}

#[test]
fn what_an_agent_draws_keeps_its_colors_its_wide_characters_and_its_place() {
    // Colors of each kind, every attribute, wide characters, a cluster that is wider
    // than the agent expects, and a cursor that was moved.
    let output = "\x1b[2J\x1b[H\x1b[31mred\x1b[m \x1b[94mbright\x1b[m \x1b[38;5;208morange\x1b[m \
                  \x1b[38;2;1;2;3;48;2;250;240;230mexact\x1b[m\
                  \x1b[2;1H\x1b[1mbold\x1b[m \x1b[2mdim\x1b[m \x1b[3mitalic\x1b[m \
                  \x1b[4munder\x1b[m \x1b[7mreversed\x1b[m \x1b[44m  \x1b[m\
                  \x1b[3;5H検索結果, 한국어 and ｶﾞ\x1b[4;1H|👨\u{200d}👩\u{200d}👧|\
                  \x1b[6;3Hdone\x1b[6;3H";
    let running = Task {
        interactive: true,
        ..task(3, TaskState::Running, "setup finished", 480)
    };
    for size in SIZES {
        let make = || {
            let mut app = app(Scheme::Dark, vec![running.clone()]);
            render(&mut app, size.0, size.1);
            talk_to(&mut app, 3, size, output.as_bytes());
            app
        };
        golden_of("talk-screen", &ALL, size, make);
        let mut app = make();
        let mut terminal = render_at(&mut app, now(), size);
        let area = app.hits.text(Place::Agent).unwrap();
        let cursor = Position::new(area.x + 2, area.y + 5);
        terminal.backend_mut().assert_cursor_position(cursor);
    }
}

#[test]
fn the_closed_tasks_are_a_list_over_the_board() {
    after_keys("closed", &ALL, like_the_pictures, "v");
    after_keys("closed-keys", &TWO, like_the_pictures, "v ");
    after_keys("closed-resume", &TWO, like_the_pictures, "vt");
    after_keys("closed-retry", &TWO, like_the_pictures, "vT");
    after_keys("no-closed", &TWO, |_| app(Scheme::Dark, vec![]), "v");
}

#[test]
fn a_board_shows_which_pull_requests_need_the_user_and_which_do_not() {
    for size in SIZES {
        golden(
            "board-pull-request",
            &TWO,
            &like_the_design_with_pull_requests(),
            0,
            size,
        );
    }
}

#[test]
fn the_cards_say_whether_each_pull_request_can_be_merged() {
    for size in [SIZES[0], (100, 30), SIZES[1], (160, 40)] {
        golden(
            "board-ready-pull-requests",
            &["dark", "light", "plain"],
            &ready_pull_requests(),
            0,
            size,
        );
    }
}

#[test]
fn the_details_of_a_pull_request_say_what_github_says_and_what_waits_for_the_user() {
    golden_screens(&TWO, pull_request_screens);
    let cases = [
        (
            "details-pull-request-running",
            with_check(github(), "lint", PullRequestCheckOutcome::Running),
        ),
        (
            "details-pull-request-approved",
            with_review(github(), "mika", ReviewVerdict::Approved, false),
        ),
    ];
    let ready = with_review(github(), "mika", ReviewVerdict::Approved, false);
    let make = |size| review_details(Scheme::Dark, size, ready.clone());
    after_keys("merge", &ALL, make, "m");
    after_keys("close", &TWO, make, "X");
    after_keys("show-pull-request", &ALL, make, "P");
    after_keys("show-issue", &ALL, like_the_pictures, "P");
    for (name, status) in cases {
        for size in SIZES {
            golden_of(name, &TWO, size, || {
                review_details(Scheme::Dark, size, status.clone())
            });
        }
    }
}

#[test]
fn the_closed_tasks_have_the_merged_ones() {
    let make = |size: (u16, u16)| {
        let mut app = app(Scheme::Dark, like_the_design_with_pull_requests());
        render(&mut app, size.0, size.1);
        app
    };
    after_keys("closed-merged", &TWO, make, "v");
}

#[test]
fn the_usage_is_in_the_last_row_and_stands_out_from_80_percent_on() {
    for (name, shares) in [("usage-low", [5, 49]), ("usage-high", [85, 49])] {
        for size in [(80, 24), (100, 30), (118, 34), (160, 40)] {
            golden_of(name, &TWO, size, || with_usage(size, shares));
        }
    }
}

#[test]
fn a_limit_is_in_the_last_row_and_the_dialogs_that_run_the_agent_again_warn_of_it() {
    let make = |size: (u16, u16)| {
        let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
        let mut app = app(Scheme::Dark, vec![stopped]);
        app.usage = Some(usage([97, 49]));
        render(&mut app, size.0, size.1);
        app
    };
    after_keys("usage-limit", &TWO, make, "");
    after_keys("usage-limit-resume", &TWO, make, "t");
    after_keys("usage-limit-retry", &TWO, make, "T");
}

#[test]
fn a_resume_says_what_is_kept_and_why_a_task_cannot_be_resumed() {
    golden_screens(&TWO, resume_screens);
    let narrow = (60, 24);
    for (at, (name, _)) in resume_screens(Scheme::Dark, narrow).iter().enumerate() {
        golden_of(name, &["dark"], narrow, || {
            resume_screens(Scheme::Dark, narrow).swap_remove(at).1
        });
    }
    // The dialogs at a limit have one text more.
    let at_limit = || {
        let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
        let mut app = app(Scheme::Dark, vec![stopped]);
        render(&mut app, narrow.0, narrow.1);
        type_keys(&mut app, "t");
        app
    };
    golden_of("usage-limit-resume", &["dark"], narrow, || {
        let mut app = at_limit();
        give_resume(&mut app, None);
        app
    });
    golden_of("usage-limit-resume-gone", &["dark"], narrow, || {
        let mut app = at_limit();
        give_resume(&mut app, Some(GONE));
        app
    });
}

#[test]
fn a_task_that_reads_other_projects_says_so_in_the_top_row() {
    golden_screens(&TWO, reach_screens);
}

#[test]
fn a_hyphen_is_in_the_place_of_the_usage_before_the_first_answer() {
    for size in SIZES {
        golden_of("usage-first-try", &TWO, size, || {
            let mut app = like_the_pictures(size);
            app.usage = Some(first_try());
            app
        });
    }
}

#[test]
fn the_dialog_of_the_usage_has_a_bar_for_each_limit_or_says_why_there_is_none() {
    for size in SIZES {
        golden_of("usage", &ALL, size, || {
            let mut app = with_usage(size, [5, 85]);
            press_keys(&mut app, "u");
            app
        });
        golden_of("usage-unavailable", &TWO, size, || {
            let mut app = like_the_pictures(size);
            app.usage = Some(no_plan());
            press_keys(&mut app, "u");
            app
        });
        golden_of("usage-failed", &TWO, size, || {
            let mut app = like_the_pictures(size);
            app.usage = Some(failed_after(Duration::from_mins(12), [5, 85]));
            press_keys(&mut app, "u");
            app
        });
    }
}

#[test]
fn the_list_of_keys_is_over_the_last_rows() {
    after_keys("keys", &ALL, like_the_pictures, " ");
}

#[test]
fn the_help_explains_each_topic_over_the_screen() {
    for topic in Topic::ALL {
        let name = format!("help-{topic:?}").to_lowercase();
        let themes: &[&str] = if topic == Topic::Card { &ALL } else { &TWO };
        for size in SIZES {
            golden_of(&name, themes, size, || {
                let mut app = like_the_pictures(size);
                app.help = Some(topic);
                app
            });
        }
    }
}

#[test]
fn a_log_shows_failures_and_what_was_found() {
    let overview = Task {
        previous_state: Some(TaskState::Verifying),
        ..task(17, TaskState::Failed, "test: exit code 101", 25 * 60)
    };
    let results = checked(results(&overview), "test", 101, OnFail::Fail);
    for size in SIZES {
        golden_of("details-log-search", &ALL, size, || {
            let mut app = app(Scheme::Dark, vec![overview.clone()]);
            render(&mut app, size.0, size.1);
            open(&mut app, results.clone(), &text_like_the_design);
            render(&mut app, size.0, size.1);
            assert!(app.details.as_mut().unwrap().find("LOGIN"));
            app
        });
    }
}

/// One task for each language, with its text as the prompt and the reason.
fn languages() -> Vec<Task> {
    LANGUAGES
        .iter()
        .zip(1..)
        .map(|((_, text), id)| Task {
            prompt: Some([*text; 4].join(" ")),
            ..task(id, TaskState::Failed, text, 60)
        })
        .collect()
}

#[test]
fn text_of_every_language_is_cut_and_wrapped_on_the_board() {
    for size in SIZES {
        golden("languages", &["plain"], &languages(), 0, size);
    }
    // The box under the board wraps the prompt of the chosen task. The newest
    // task, which has the last language, is the first.
    for (moves, (language, _)) in LANGUAGES.iter().rev().enumerate() {
        let name = format!("wrapped-{}", language.to_lowercase().replace(' ', "-"));
        golden(&name, &["plain"], &languages(), moves, (100, 24));
    }
}

/// The details of one task at each size, over a board with other tasks.
fn details_golden(name: &str, themes: &[&str], overview: &Task, results: &Results) {
    for size in SIZES {
        golden_of(name, themes, size, || {
            let mut tasks = each_state();
            tasks.retain(|other| other.id != overview.id);
            tasks.push(overview.clone());
            let mut app = app(Scheme::Dark, tasks);
            render(&mut app, size.0, size.1);
            app.spaces.shown_mut().select(overview.id);
            open(&mut app, results.clone(), &named);
            app
        });
    }
}

#[test]
fn what_is_selected_is_marked_in_the_text_and_on_the_screen_of_the_agent() {
    let size = (120, 34);
    // From the fourth column of the second row to the middle of the fourth one.
    let select = |mut app: App, area: fn(&App) -> Rect| {
        app.clipboard.copies = true;
        render(&mut app, size.0, size.1);
        let area = area(&app);
        for (kind, column, row) in [
            (MouseEventKind::Down(MouseButton::Left), 3, 1),
            (MouseEventKind::Drag(MouseButton::Left), 20, 3),
        ] {
            mouse(&mut app, kind, (area.x + column, area.y + row));
        }
        app
    };
    golden_of("select-diff", &ALL, size, || {
        let mut app = like_the_pictures(size);
        let (_, results) = like_the_design();
        open(&mut app, results, &text_like_the_design);
        select(app, |app| app.hits.text(Place::Text).unwrap())
    });
    golden_of("select-agent", &ALL, size, || {
        let app = talking_like_the_design(Scheme::Dark, size);
        select(app, |app| app.hits.text(Place::Agent).unwrap())
    });
}

#[test]
fn the_details_of_a_task_that_needs_review_begin_with_its_first_signal() {
    let (overview, results) = several_signals();
    details_golden("details-needs-review", &ALL, &overview, &results);
}

#[test]
fn the_details_of_a_failed_task_begin_with_the_log_of_the_gate() {
    let overview = Task {
        previous_state: Some(TaskState::Verifying),
        ..task(21, TaskState::Failed, "test: exit code 101", 25 * 60)
    };
    let results = changed(
        results(&overview),
        &["Sort the results"],
        &[("src/search.rs", Some((12, 4)))],
    );
    let results = checked(results, "lint", 1, OnFail::Review);
    let results = checked(results, "test", 101, OnFail::Fail);
    details_golden("details-failed", &ALL, &overview, &results);
}

#[test]
fn a_gate_that_did_not_finish_says_so_and_the_question_offers_more_time() {
    let (overview, results) = did_not_finish();
    details_golden("details-did-not-finish", &ALL, &overview, &results);
    for size in SIZES {
        golden_of("more-time", &ALL, size, || {
            let mut app = app(Scheme::Dark, vec![overview.clone()]);
            render(&mut app, size.0, size.1);
            app.spaces.shown_mut().select(overview.id);
            open(&mut app, results.clone(), &named);
            press_keys(&mut app, "c");
            app
        });
    }
}

#[test]
fn the_gate_that_runs_shows_how_long_in_the_details_and_under_the_board() {
    let (overview, running) = third_gate_runs();
    details_golden("details-gate-runs", &ALL, &overview, &running);
    golden_of("board-gate-runs", &ALL, (120, 34), || {
        let mut app = app(Scheme::Dark, vec![overview.clone()]);
        render(&mut app, 120, 34);
        app.settle_details();
        give_results(&mut app, running.clone());
        app
    });
}

#[test]
fn after_a_gate_that_failed_the_later_ones_did_not_run_in_the_details_and_under_the_board() {
    let (overview, failed) = second_gate_failed();
    details_golden("details-gates-did-not-run", &ALL, &overview, &failed);
    golden_of("board-gates-did-not-run", &ALL, (120, 34), || {
        let mut app = app(Scheme::Dark, vec![overview.clone()]);
        render(&mut app, 120, 34);
        app.settle_details();
        give_results(&mut app, failed.clone());
        app
    });
}

#[test]
fn a_gate_that_waits_says_for_which_task_in_the_details_and_on_the_board() {
    for (name, of) in [("gate-waits", None), ("gate-waits-elsewhere", Some("web"))] {
        let (overview, results) = last_gate_waits(of);
        details_golden(&format!("details-{name}"), &ALL, &overview, &results);
        for size in SIZES {
            golden_of(&format!("board-{name}"), &ALL, size, || {
                let mut app = app(Scheme::Dark, vec![overview.clone()]);
                render(&mut app, size.0, size.1);
                app.settle_details();
                give_results(&mut app, results.clone());
                app
            });
        }
    }
}

#[test]
fn a_gate_that_waits_for_memory_says_in_the_details_when_it_starts() {
    let (overview, results) = last_gate_waits_for_memory();
    for size in SIZES {
        golden_of("details-gate-waits-memory", &TWO, size, || {
            let mut app = app(Scheme::Dark, vec![overview.clone()]);
            render(&mut app, size.0, size.1);
            open(&mut app, results.clone(), &named);
            // The gate comes after what was asked and three others.
            press_keys(&mut app, "jjjj");
            app
        });
    }
}

#[test]
fn the_board_shows_what_is_quiet_and_which_agent_waits_for_the_user() {
    for size in SIZES {
        golden("board-quiet", &ALL, &like_the_design_and_quiet(), 0, size);
    }
}

#[test]
fn the_cards_say_how_often_a_task_ran_if_it_ran_again() {
    for size in [SIZES[1], (160, 40)] {
        let tasks = like_the_design_and_run_again();
        golden(
            "board-run-again",
            &["dark", "light", "plain"],
            &tasks,
            0,
            size,
        );
    }
}

#[test]
fn the_details_say_that_the_agent_waits_and_how_long_it_has_been_quiet() {
    let overview = waits_for_the_user(21);
    details_golden("details-waits", &ALL, &overview, &results(&overview));
}

#[test]
fn the_details_of_a_task_that_stopped_begin_with_the_reason() {
    let overview = Task {
        previous_state: Some(TaskState::Running),
        ..task(22, TaskState::Error, "agent: exit code 1", 3700)
    };
    details_golden("details-error", &TWO, &overview, &results(&overview));
}

#[test]
fn the_details_of_an_approved_task_show_the_decision() {
    let (mut overview, mut results) = several_signals();
    overview.state = TaskState::Passed;
    overview.reason = "The tests were wrong".to_owned();
    overview.previous_state = Some(TaskState::NeedsReview);
    results.details.task = overview.clone().into();
    results.details.decision = Some(Decision {
        by: Decider::User,
        commit: "c0de".to_owned(),
        verdict: Verdict::Approved {
            reason: Some("The tests were wrong".to_owned()),
        },
    });
    details_golden("details-approved", &TWO, &overview, &results);
}

#[test]
fn the_details_of_a_task_with_a_pull_request_show_it() {
    let mut overview = task(11, TaskState::Passed, "every check passed", 300);
    overview.pull_request = Some(pull_request(11));
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    details_golden("details-pull-request", &TWO, &overview, &results);
}

#[test]
fn after_a_conversation_that_changed_nothing_the_approval_and_the_gates_are_still_there() {
    let (mut overview, mut results) = several_signals();
    overview.state = TaskState::Passed;
    overview.reason =
        "nothing changed in the conversation: the agent exited with code 0".to_owned();
    overview.previous_state = Some(TaskState::Running);
    overview.interactive = true;
    results.details.task = overview.clone().into();
    (results.details.runs, results.details.interactive) = (2, true);
    results.details.settled_in_run = Some(1);
    results.details.decision = Some(Decision {
        by: Decider::User,
        commit: "c0de".to_owned(),
        verdict: Verdict::Approved { reason: None },
    });
    details_golden("details-after-talk", &TWO, &overview, &results);
}

#[test]
fn the_state_line_names_each_state_and_the_keys_that_come_next() {
    let (undecided, signals) = several_signals();
    let rejected = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..task(31, TaskState::Failed, "Keep the old limit", 60)
    };
    let approved = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..task(32, TaskState::Passed, "approved by the user", 60)
    };
    let mut tasks = each_state();
    tasks.retain(|task| task.state != TaskState::NeedsReview);
    let with_pull_request = |id, commit: &str| Task {
        commit: Some(commit.to_owned()),
        pull_request: Some(pull_request(id)),
        ..task(id, TaskState::Passed, "every check passed", 60)
    };
    let pushed = with_pull_request(33, "c0de");
    let behind = with_pull_request(34, "1a7e");
    tasks.extend([undecided.clone(), rejected, approved, pushed, behind]);
    let mut lines = String::new();
    for size in SIZES {
        let _ = writeln!(lines, "--- {}x{}", size.0, size.1);
        for overview in &tasks {
            let mut app = app(
                Scheme::Plain,
                vec![task(90, TaskState::Failed, "", 1), overview.clone()],
            );
            render(&mut app, size.0, size.1);
            app.spaces.shown_mut().select(overview.id);
            let results = if overview.id == undecided.id {
                signals.clone()
            } else {
                results(overview)
            };
            open(&mut app, results, &named);
            let screen = text(&render(&mut app, size.0, size.1));
            let top = app.hits.window().0.y;
            let line = screen.lines().nth(usize::from(top) + 2).unwrap();
            let inside = line.split('┃').nth(1).unwrap().trim_end();
            let _ = writeln!(lines, "{inside}");
        }
    }
    let file = format!(
        "{}/tests/golden/state-lines.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    assert_golden(&file, lines.trim_end());
}

/// A field for several lines with `text` in it, in a border.
fn field(text: &str, width: u16, height: u16) -> Buffer {
    let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
    let mut canvas = Canvas::new(&mut buffer);
    for y in 0..height {
        canvas.put(0, y, "│", Style::new());
        canvas.put(width - 1, y, "│", Style::new());
    }
    let mut field = Field::lines();
    field.insert(text);
    let area = Rect::new(1, 0, width - 2, height);
    field.draw(&mut canvas, area, &Theme::new(Scheme::Plain, Depth::Exact));
    buffer
}

#[test]
fn a_field_wraps_every_language_inside_its_border() {
    let all: Vec<&str> = LANGUAGES.iter().map(|(_, text)| *text).collect();
    let file = format!(
        "{}/tests/golden/field-30x32-plain.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    assert_golden(&file, &text(&field(&all.join("\n"), 30, 32)));

    for (language, text) in LANGUAGES {
        for width in 6..40 {
            let buffer = field(text, width, 40);
            // The same rows as in the details, beside the border and the last column.
            let rows = crate::text::wrap_between_words(text, usize::from(width) - 3, 40);
            let shown = crate::fixtures::text(&buffer);
            for (line, row) in shown.lines().zip(&rows) {
                let inside = line.trim_matches('│').trim_end();
                assert_eq!(inside, row.trim_end(), "{language} in {width}");
            }
            let mut drawn = String::new();
            for y in 0..39 {
                for x in [0, width - 1] {
                    assert_eq!(buffer[(x, y)].symbol(), "│", "{language} in {width}");
                }
                let mut x = 1;
                while x < width - 1 {
                    let symbol = buffer[(x, y)].symbol();
                    assert_eq!(symbol.graphemes(true).count(), 1, "{language} in {width}");
                    drawn.push_str(symbol);
                    x += u16::try_from(crate::text::width(symbol)).unwrap();
                }
            }
            let without_spaces = |text: &str| text.replace(' ', "");
            assert_eq!(
                without_spaces(&drawn),
                without_spaces(text),
                "{language} in {width}"
            );
        }
    }
}

#[test]
fn without_a_project_the_board_says_so_and_the_list_has_the_keys() {
    for size in PROJECT_SIZES {
        golden_of("no-project", &TWO, size, || no_project(Scheme::Dark));
    }
}

#[test]
fn a_repository_that_is_not_registered_is_named_with_the_keys_that_add_it() {
    for size in PROJECT_SIZES {
        for (name, make) in [
            ("unregistered", four_projects as fn(Scheme) -> App),
            ("unregistered-no-project", no_project),
        ] {
            golden_of(name, &TWO, size, || {
                let mut app = make(Scheme::Dark);
                app.started_in_unregistered("/home/dev/code/shop".into());
                app
            });
        }
    }
}

#[test]
fn one_project_is_a_list_of_one_beside_a_board_that_keeps_its_columns() {
    for size in PROJECT_SIZES {
        golden_of("one-project", &TWO, size, || {
            app(Scheme::Dark, each_state())
        });
    }
}

#[test]
fn more_projects_than_fit_scroll_to_the_shown_one_and_count_the_rest() {
    for size in PROJECT_SIZES {
        golden_of("many-projects", &TWO, size, || {
            let mut app = many_projects(Scheme::Dark, 12, 8);
            // Where the list is not beside the board, it is only seen with the keys.
            if size.0 < 118 {
                press_keys(&mut app, "\u{10}");
            }
            app
        });
    }
}

#[test]
fn the_list_with_the_keys_has_a_yellow_edge_and_the_board_fades_and_loses_its_thick_frame() {
    golden_of("projects-list-keys", &ALL, (118, 34), || {
        let mut app = four_projects(Scheme::Dark);
        // The board of `api` is shown, `app` is where the user was.
        press_keys(&mut app, "\u{10}j");
        app
    });
}

#[test]
fn the_board_with_the_keys_has_a_gray_edge_beside_it() {
    golden_of("projects-board-keys", &ALL, (118, 34), || {
        four_projects(Scheme::Dark)
    });
}

#[test]
fn in_80_columns_the_list_is_over_the_board_while_it_has_the_keys() {
    golden_of("projects-80-columns", &ALL, (80, 24), || {
        let mut app = four_projects(Scheme::Dark);
        press_keys(&mut app, "\u{10}");
        app
    });
}

#[test]
fn in_80_columns_the_head_says_how_many_need_you_elsewhere_and_that_one_began_to() {
    golden_of("projects-80-head", &TWO, (80, 24), || {
        four_projects(Scheme::Dark)
    });
}

/// The list of projects, which has the keys, with a dialog about the project that
/// is shown open over it: the keys that open it are `n`, `e`, or `D`.
fn about_a_project(key: char) -> App {
    let mut app = managing(Scheme::Dark);
    press_keys(&mut app, &format!("\u{10}{key}"));
    app
}

#[test]
fn the_dialogs_that_add_rename_and_remove_a_project_say_what_they_do() {
    for size in SIZES {
        golden_of("add-a-project", &ALL, size, || about_a_project('n'));
        golden_of("rename-a-project", &ALL, size, || about_a_project('e'));
        golden_of("remove-a-project", &ALL, size, || about_a_project('D'));
    }
}

#[test]
fn a_dialog_about_a_project_shows_why_the_daemon_refused() {
    let refused = "the project was not removed, because task 21 is running, task 23 is queued, \
                   task 25 is being pushed; wait until every task has ended and every push is \
                   done, stop an active task with `nook task stop <task-id>`, or cancel one \
                   that has not started with `nook task drop <task-id>`";
    for size in SIZES {
        golden_of("remove-a-project-refused", &ALL, size, || {
            let mut app = about_a_project('D');
            press_keys(&mut app, "\n");
            let form = app.project_form.as_ref().map(|form| form.number);
            let project = app.spaces.shown().project.clone();
            app.answered(answers::project_changed(
                form.unwrap_or_default(),
                Change::Remove(project),
                Err(refused.to_owned()),
            ));
            app
        });
    }
}

#[test]
fn the_dialog_that_adds_a_project_says_when_nothing_is_found_and_when_it_still_looks() {
    for size in SIZES {
        golden_of("add-a-project-nothing-found", &ALL, size, || {
            let mut app = managing(Scheme::Dark);
            press_keys(&mut app, "\u{10}");
            app.open_project_form(Change::Add);
            let form = app.project_form.as_ref().map(|form| form.number);
            let found = Ok(Vec::new());
            app.answered(answers::repositories(form.unwrap_or_default(), found));
            app
        });
    }
    golden_of("add-a-project-looking", &TWO, (80, 24), || {
        let mut app = managing(Scheme::Dark);
        press_keys(&mut app, "\u{10}");
        app.open_project_form(Change::Add);
        app
    });
}

/// The narrowest screens on which a dialog has all of its columns, and one that takes
/// some of them.
const DIALOG_SIZES: [(u16, u16); 2] = [(60, 24), (80, 24)];

#[test]
fn every_dialog_has_its_place_on_a_small_screen() {
    for size in DIALOG_SIZES {
        for (name, make) in dialogs() {
            golden_of(&format!("dialog-{name}"), &["dark"], size, || make(size));
        }
    }
}

#[test]
fn a_long_error_has_rows_of_the_list_of_issues() {
    for size in DIALOG_SIZES {
        golden_of("dialog-error-new-task-issues", &["dark"], size, || {
            let (_, make) = dialogs()
                .into_iter()
                .find(|(name, _)| *name == "new-task-issues")
                .unwrap();
            let mut app = make(size);
            app.form.as_mut().unwrap().error = Some(REFUSED.to_owned());
            app
        });
    }
}

#[test]
fn every_dialog_says_why_the_daemon_refused() {
    for size in DIALOG_SIZES {
        for (name, make) in refused_dialogs() {
            let name = format!("dialog-refused-{name}");
            golden_of(&name, &["dark"], size, || make(size));
        }
    }
}
