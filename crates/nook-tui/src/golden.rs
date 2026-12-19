//! The screen at three sizes, in the dark and plain themes and in the light
//! one, as text and as the spans of cells that have a style. Run with
//! `UPDATE_GOLDEN=1` to write the files again.

use std::fmt::Write as _;

use nook_core::config::OnFail;
use nook_core::event::{Decider, Decision, Verdict};
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use nook_test_support::assert_golden;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::App;
use crate::canvas::Canvas;
use crate::fixtures::{
    LANGUAGES, app, changed, checked, named, open, render, results, several_signals, task, text,
    verifying,
};
use crate::reader::Results;
use crate::theme::{Scheme, Theme};

const SIZES: [(u16, u16); 3] = [(80, 24), (100, 30), (132, 40)];

/// One task in each state.
fn each_state() -> Vec<TaskOverview> {
    vec![
        task(1, TaskState::Queued, "waits for a slot", 40),
        task(2, TaskState::Preparing, "a slot became free", 3),
        task(3, TaskState::Running, "setup finished", 480),
        verifying(4, (2, 4, "lint"), 70),
        task(5, TaskState::Passed, "all checks passed", 5 * 3600),
        task(6, TaskState::Failed, "test: exit code 101", 25 * 60),
        TaskOverview {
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
fn many() -> Vec<TaskOverview> {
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

/// The text of the screen, and the spans of cells that have a style.
fn describe(buffer: &Buffer) -> String {
    let mut out = text(buffer);
    out.push_str("\n--- styles\n");
    for y in 0..buffer.area.height {
        let mut run: Option<(u16, u16, String)> = None;
        let flush = |run: &mut Option<(u16, u16, String)>, out: &mut String| {
            if let Some((from, to, style)) = run.take() {
                let _ = writeln!(out, "{y}:{from}-{to} {style}");
            }
        };
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            let mut style = String::new();
            let visible = cell.symbol() != " "
                || cell.bg != Color::Reset
                || cell.modifier.contains(Modifier::REVERSED);
            if visible {
                match cell.fg {
                    Color::Reset => {}
                    Color::Indexed(index) => {
                        let _ = write!(style, "fg={index} ");
                    }
                    other => {
                        let _ = write!(style, "fg={other:?} ");
                    }
                }
                if cell.bg != Color::Reset {
                    let _ = write!(style, "bg={:?} ", cell.bg);
                }
                let modifiers = format!("{:?}", cell.modifier);
                if !cell.modifier.is_empty() {
                    let _ = write!(style, "{}", modifiers.to_lowercase());
                }
            }
            let style = style.trim().to_owned();
            if !visible {
                continue;
            }
            // A run goes on over one blank cell, as between two words.
            match &mut run {
                Some((_, to, current)) if *current == style && x - *to <= 2 => *to = x,
                _ => {
                    flush(&mut run, &mut out);
                    if !style.is_empty() {
                        run = Some((x, x, style));
                    }
                }
            }
        }
        flush(&mut run, &mut out);
    }
    out
}

fn golden(name: &str, scheme: Scheme, tasks: &[TaskOverview], moves: usize, size: (u16, u16)) {
    let mut app = app(scheme, tasks.to_vec());
    // The first drawing tells the app how it is laid out.
    render(&mut app, size.0, size.1);
    app.step(isize::try_from(moves).unwrap());
    golden_of(name, scheme, &mut app, size);
}

fn golden_of(name: &str, scheme: Scheme, app: &mut App, size: (u16, u16)) {
    let buffer = render(app, size.0, size.1);
    let theme = format!("{scheme:?}").to_lowercase();
    let file = format!(
        "{}/tests/golden/{name}-{}x{}-{theme}.txt",
        env!("CARGO_MANIFEST_DIR"),
        size.0,
        size.1
    );
    assert_golden(&file, &describe(&buffer));
}

#[test]
fn a_board_with_no_task_says_how_to_start_one() {
    for scheme in [Scheme::Dark, Scheme::Plain] {
        for size in SIZES {
            golden("no-task", scheme, &[], 0, size);
        }
    }
}

#[test]
fn a_task_in_each_state_is_in_its_group_with_its_mark() {
    for scheme in [Scheme::Dark, Scheme::Plain] {
        for size in SIZES {
            golden("each-state", scheme, &each_state(), 0, size);
        }
    }
    golden("each-state", Scheme::Light, &each_state(), 0, (100, 30));
}

#[test]
fn more_tasks_than_rows_scroll_to_the_chosen_one_and_count_the_rest() {
    for scheme in [Scheme::Dark, Scheme::Plain] {
        for size in SIZES {
            golden("many-tasks", scheme, &many(), 7, size);
        }
    }
}

/// One task for each language, with its text as the prompt and the reason.
fn languages() -> Vec<TaskOverview> {
    LANGUAGES
        .iter()
        .zip(1..)
        .map(|((_, text), id)| TaskOverview {
            prompt: Some([*text; 4].join(" ")),
            ..task(id, TaskState::Failed, text, 60)
        })
        .collect()
}

#[test]
fn text_of_every_language_is_cut_and_wrapped_on_the_board() {
    for size in SIZES {
        golden("languages", Scheme::Plain, &languages(), 0, size);
    }
    // The box under the board wraps the prompt of the chosen task. The newest
    // task, which has the last language, is the first.
    for (moves, (language, _)) in LANGUAGES.iter().rev().enumerate() {
        let name = format!("wrapped-{}", language.to_lowercase().replace(' ', "-"));
        golden(&name, Scheme::Plain, &languages(), moves, (100, 24));
    }
}

/// The details of one task at each size, over a board with other tasks.
fn details_golden(name: &str, overview: &TaskOverview, results: &Results) {
    for scheme in [Scheme::Dark, Scheme::Plain] {
        for size in SIZES {
            let mut tasks = each_state();
            tasks.retain(|other| other.task.id != overview.task.id);
            tasks.push(overview.clone());
            let mut app = app(scheme, tasks);
            render(&mut app, size.0, size.1);
            app.select(overview.task.id);
            open(&mut app, results.clone(), &named);
            golden_of(name, scheme, &mut app, size);
        }
    }
}

#[test]
fn the_details_of_a_task_that_needs_review_begin_with_its_first_signal() {
    let (overview, results) = several_signals();
    details_golden("details-needs-review", &overview, &results);
}

#[test]
fn the_details_of_a_failed_task_begin_with_the_log_of_the_gate() {
    let overview = TaskOverview {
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
    details_golden("details-failed", &overview, &results);
}

#[test]
fn the_details_of_a_task_that_stopped_begin_with_the_reason() {
    let overview = TaskOverview {
        previous_state: Some(TaskState::Running),
        ..task(22, TaskState::Error, "agent: exit code 1", 3700)
    };
    details_golden("details-error", &overview, &results(&overview));
}

#[test]
fn the_details_of_an_approved_task_show_the_decision() {
    let (mut overview, mut results) = several_signals();
    overview.task.state = TaskState::Passed;
    overview.task.reason = "The tests were wrong".to_owned();
    overview.previous_state = Some(TaskState::NeedsReview);
    results.details.task = overview.task.clone();
    results.details.decision = Some(Decision {
        by: Decider::User,
        commit: "c0de".to_owned(),
        verdict: Verdict::Approved {
            reason: Some("The tests were wrong".to_owned()),
        },
    });
    details_golden("details-approved", &overview, &results);
}

#[test]
fn the_state_line_names_each_state_and_the_keys_that_come_next() {
    let (undecided, signals) = several_signals();
    let rejected = TaskOverview {
        previous_state: Some(TaskState::NeedsReview),
        ..task(31, TaskState::Failed, "Keep the old limit", 60)
    };
    let approved = TaskOverview {
        previous_state: Some(TaskState::NeedsReview),
        ..task(32, TaskState::Passed, "approved by the user", 60)
    };
    let mut tasks = each_state();
    tasks.retain(|task| task.task.state != TaskState::NeedsReview);
    tasks.extend([undecided.clone(), rejected, approved]);
    let mut lines = String::new();
    for size in SIZES {
        let _ = writeln!(lines, "--- {}x{}", size.0, size.1);
        for overview in &tasks {
            let mut app = app(
                Scheme::Plain,
                vec![task(90, TaskState::Failed, "", 1), overview.clone()],
            );
            render(&mut app, size.0, size.1);
            app.select(overview.task.id);
            let results = if overview.task.id == undecided.task.id {
                signals.clone()
            } else {
                results(overview)
            };
            open(&mut app, results, &named);
            let screen = text(&render(&mut app, size.0, size.1));
            let top = app.hits.dialog.as_ref().unwrap().frame.y;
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
    let mut field = app(Scheme::Plain, vec![]).lines_field();
    field.insert(text);
    let area = Rect::new(1, 0, width - 2, height);
    field.draw(&mut canvas, area, &Theme::new(Scheme::Plain));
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
