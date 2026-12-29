use nook_core::config::OnFail;
use nook_core::event::CheckStarted;
use nook_core::protocol::{Response, Snapshot};
use nook_core::pull_request::{PullRequestCheckOutcome, ReviewVerdict};
use nook_core::status::UnfinishedState;
use nook_core::task::{Task, TaskState};

use ratatui::crossterm::event::{Event, KeyCode, MouseEventKind};
use ratatui::style::{Color, Modifier};

use super::column_widths;
use crate::app::{App, Update};
use crate::details::Pane;
use crate::fixtures::*;
use crate::reader::Results;
use crate::theme::Scheme;
use crate::ui::Does;

fn lines(app: &mut App, width: u16, height: u16) -> Vec<String> {
    text(&render(app, width, height))
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_head_counts_what_needs_the_user_what_runs_what_waits_and_what_is_closed() {
    let mut app = app(
        Scheme::Plain,
        vec![
            task(1, TaskState::Queued, "waits", 1),
            task(2, TaskState::Running, "started", 1),
            task(3, TaskState::Failed, "failed", 1),
            task(4, TaskState::Error, "error", 1),
            task(5, TaskState::Cleaned, "removed", 1),
            task(6, TaskState::Cleaned, "removed", 1),
        ],
    );

    let head = lines(&mut app, 100, 30).remove(0);

    assert!(
        head.ends_with("2 need you  1/4 running  1 queued  2 closed"),
        "{head:?}"
    );
    assert!(head.starts_with(" nook app"), "{head:?}");
}

#[test]
fn the_head_leaves_out_what_is_zero_but_not_the_running_and_says_4_running_without_a_limit() {
    let mut app = blank_app(Scheme::Plain);
    from_daemon(
        &mut app,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 1,
            tasks: vec![task(1, TaskState::Passed, "ok", 1)],
        })),
    );

    let head = lines(&mut app, 100, 30).remove(0);

    assert!(head.ends_with("0 running"), "{head:?}");
    assert!(!head.contains("need you"), "{head:?}");
    assert!(!head.contains("queued"), "{head:?}");
    assert!(!head.contains("closed"), "{head:?}");

    let mut working = blank_app(Scheme::Plain);
    from_daemon(
        &mut working,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 1,
            tasks: vec![
                task(1, TaskState::Running, "started", 1),
                task(2, TaskState::Preparing, "started", 1),
                task(3, TaskState::Verifying, "started", 1),
                task(4, TaskState::Running, "started", 1),
            ],
        })),
    );
    let head = lines(&mut working, 100, 30).remove(0);
    assert!(head.ends_with("4 running"), "{head:?}");
}

#[test]
fn a_lost_connection_is_told_with_its_reason_and_that_the_tasks_may_be_out_of_date() {
    let mut app = app(
        Scheme::Plain,
        vec![task(1, TaskState::Running, "started", 1)],
    );
    assert_eq!(lines(&mut app, 100, 30)[1], "");

    from_daemon(
        &mut app,
        Update::Lost("the daemon closed the connection".to_owned()),
    );
    let notice = lines(&mut app, 100, 30).remove(1);

    assert!(notice.contains("Connection lost"), "{notice:?}");
    assert!(
        notice.contains("the daemon closed the connection"),
        "{notice:?}"
    );
    assert!(notice.contains("may be out of date"), "{notice:?}");

    from_daemon(
        &mut app,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 2,
            tasks: vec![task(1, TaskState::Running, "started", 1)],
        })),
    );
    assert_eq!(
        lines(&mut app, 100, 30)[1],
        "",
        "a snapshot ends the notice"
    );
}

#[test]
fn another_version_of_the_daemon_says_that_nook_was_updated_and_has_to_be_opened_again() {
    let mut app = app(Scheme::Plain, vec![]);

    from_daemon(&mut app, Update::OtherVersion);
    let notice = lines(&mut app, 100, 30).remove(1);

    assert!(notice.contains("nook was updated"), "{notice:?}");
    assert!(notice.contains("Open nook again"), "{notice:?}");
}

#[test]
fn before_the_first_snapshot_the_board_says_it_connects_and_not_that_there_is_no_task() {
    let mut app = blank_app(Scheme::Plain);

    let screen = lines(&mut app, 100, 10).join("\n");

    assert!(screen.contains("Connecting"), "{screen}");
    assert!(!screen.contains("No open tasks"), "{screen}");
}

#[test]
fn with_no_task_the_board_says_how_to_start_one() {
    let mut app = app(Scheme::Plain, vec![]);

    let screen = lines(&mut app, 100, 10).join("\n");

    assert!(
        screen.contains("No open tasks.") && screen.contains(" n new task"),
        "{screen}"
    );
}

#[test]
fn the_bottom_line_shows_only_the_keys_that_work_now() {
    let bottom = |app: &mut App, width| lines(app, width, 24).pop().unwrap();

    let mut empty = app(Scheme::Plain, vec![]);
    assert_eq!(
        bottom(&mut empty, 100).trim(),
        "space keys   i talk…   n new"
    );

    let mut running = app(Scheme::Plain, vec![task(1, TaskState::Running, "", 1)]);
    let line = bottom(&mut running, 100);
    assert!(
        line.contains("enter open   i talk…   s stop   n new"),
        "{line:?}"
    );
    assert!(line.ends_with("n new   o task"), "{line:?}");

    let overview = task(1, TaskState::Failed, "", 1);
    let results = results(&overview);
    let mut failed = answered(Scheme::Plain, overview, results);
    let line = bottom(&mut failed, 100);
    assert!(
        line.contains(
            "enter open   f fix   i talk…   t resume   T retry   c recheck   D drop   n new"
        ),
        "{line:?}"
    );

    let list = bottom(&mut failed, 80);
    assert!(list.ends_with("T retry   c recheck"), "{list:?}");
    assert!(!list.contains("move"), "{list:?}");
}

#[test]
fn the_chosen_card_has_a_thick_border_and_the_others_a_thin_one() {
    let mut app = app(
        Scheme::Plain,
        vec![
            task(1, TaskState::Failed, "a", 1),
            task(2, TaskState::Failed, "b", 1),
        ],
    );

    let screen = lines(&mut app, 100, 30).join("\n");

    assert_eq!(screen.matches('┏').count(), 1, "{screen}");
    assert_eq!(
        screen.matches('╭').count(),
        1 + 1,
        "the detail box has one too"
    );
}

/// The rows inside the box under the board.
fn boxed(app: &mut App, width: u16) -> Vec<String> {
    let rows = lines(app, width, 34);
    let inside = rows[27..31].iter();
    inside
        .map(|row| row.trim_matches(['│', ' ']).to_owned())
        .collect()
}

#[test]
fn the_box_under_the_board_shows_the_reason_until_the_results_were_read() {
    let mut chosen = task(9, TaskState::Failed, "gate lint failed: exit code 101", 90);
    chosen.prompt = Some("Add rate limiting\nto the login endpoint".to_owned());
    let results = checked(results(&chosen), "lint", 101, OnFail::Fail);
    let mut app = app(Scheme::Plain, vec![chosen]);

    let before = boxed(&mut app, 120);
    give_results(&mut app, results);
    let after = boxed(&mut app, 120);

    let (reason, asked) = (
        "gate lint failed: exit code 101",
        "Add rate limiting to the login endpoint",
    );
    assert_eq!(before, [reason, "", "", asked]);
    assert_eq!(after[0], format!("look at  ● a gate did not pass {reason}"));
    assert_eq!(after[1], "");
    assert!(after[2].starts_with("gates  ✗ lint  "), "{after:?}");
    assert!(after[2].ends_with("no changes yet"), "{after:?}");
    assert_eq!(after[3], asked);
}

#[test]
fn the_box_shows_the_signals_the_gates_and_how_much_changed() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    // The list of projects takes 22 columns, and the box has the rest.
    render(&mut app, 142, 34);
    give_results(&mut app, results);

    let [first, second, gates, _] = &boxed(&mut app, 142)[..] else {
        panic!()
    };

    assert!(
        first.starts_with("look at  ● protected file changed tests/login.rs   ● high risk …"),
        "{first}"
    );
    assert!(
        second.starts_with("● gate not passed lint   ● no gate"),
        "{second}"
    );
    assert!(gates.starts_with("gates  ✓ test  ✗ lint  "), "{gates}");
    assert!(gates.ends_with("2 commits, 3 files"), "{gates}");
}

#[test]
fn signals_and_gates_that_do_not_fit_in_the_box_are_not_lost_without_a_word() {
    let (overview, mut results) = several_signals();
    let again = results.details.signals.clone();
    results.details.signals.extend(again);
    for number in 0..20 {
        results = checked(results, &format!("a-gate-{number}"), 0, OnFail::Fail);
    }
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);

    let rows = boxed(&mut app, 100);

    assert!(rows[1].ends_with('…'), "{rows:?}");
    assert!(rows[2].contains("✗ lint"), "what failed stays: {rows:?}");
    assert!(rows[2].contains(" more  "), "{rows:?}");
}

/// The row of the gates in the box of the only task, on a screen without colors that
/// is `width` columns wide.
fn gates_in_the_box((overview, results): (Task, Results), width: u16) -> String {
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, width, 34);
    app.settle_details();
    give_results(&mut app, results);
    boxed(&mut app, width).remove(2)
}

#[test]
fn the_box_names_the_gates_that_have_not_run_with_marks_of_their_own() {
    let runs = gates_in_the_box(third_gate_runs(), 120);
    let all = "gates  ✓ format  ✓ lint  ⠋ test 1m 20s  · mutants  ";
    assert!(runs.starts_with(all), "{runs}");

    let failed = gates_in_the_box(second_gate_failed(), 120);
    let all = "gates  ✓ format  ✗ lint  - mutants did not run  - coverage did not run  ";
    assert!(failed.starts_with(all), "{failed}");

    // One that waits for another task is not one that only has not run yet.
    let waits = gates_in_the_box(last_gate_waits(None), 120);
    let all = "gates  ✓ format  ✓ lint  ✓ test  · mutants waits  ";
    assert!(waits.starts_with(all), "{waits}");
    assert_eq!(waits.matches("mutants").count(), 1, "{waits}");
}

#[test]
fn the_box_shows_only_the_gates_after_the_one_that_runs_as_still_to_come() {
    // The results are those from before the third gate began.
    let (overview, results) = third_gate_runs();
    let gates = ["test", "mutants", "coverage"].map(|name| (name, UnfinishedState::ToCome));
    let results = unfinished(results, &gates);
    let runs = gates_in_the_box((overview, results.clone()), 120);
    let all = "gates  ✓ format  ✓ lint  ⠋ test 1m 20s  · mutants  · coverage  ";
    assert!(runs.starts_with(all), "{runs}");

    // Between two gates, all of them are still to come.
    let between = Task {
        running_check: None,
        ..third_gate_runs().0
    };
    let row = gates_in_the_box((between, results), 120);
    let all = "gates  ✓ format  ✓ lint  · test  · mutants  · coverage  ";
    assert!(row.starts_with(all), "{row}");
}

#[test]
fn the_box_shows_only_the_gates_of_the_last_run() {
    let (overview, results) = third_gate_runs();
    let mut results = unfinished(results, &[("old", UnfinishedState::DidNotRun)]);
    let old = results.details.unfinished_checks.clone();
    results.details.runs = 2;
    let mut results = unfinished(results, &[("new", UnfinishedState::ToCome)]);
    results.details.unfinished_checks.extend(old);
    let between = Task {
        running_check: None,
        ..overview
    };

    let row = gates_in_the_box((between, results), 120);

    assert!(row.starts_with("gates  · new   "), "{row}");
    assert!(!row.contains("old"), "{row}");
}

#[test]
fn without_room_the_gates_that_passed_leave_the_box_first_and_then_those_to_come() {
    let long = |word: &str| format!("{word} of the gates with a name");
    let gates = ["one", "two", "bad", "now", "next", "final"];
    let (mut overview, _) = third_gate_runs();
    overview.running_check = verifying(19, (4, 6, &long("now")), 1).running_check;
    let mut all = results(&overview);
    for (name, code) in [("one", 0), ("two", 0), ("bad", 1)] {
        all = checked(all, &long(name), code, OnFail::Fail);
    }
    let to_come = ["next", "final"].map(long);
    let to_come = to_come.each_ref();
    let to_come = to_come.map(|name| (name.as_str(), UnfinishedState::ToCome));
    // The one that runs is in the overview.
    let runs = long("now");
    let runs = [(runs.as_str(), UnfinishedState::Running)];
    let all = unfinished(all, &[&runs[..], &to_come[..]].concat());

    let mut shown: Vec<String> = Vec::new();
    for width in (118..=260).rev() {
        let row = gates_in_the_box((overview.clone(), all.clone()), width);
        let names = gates.iter().filter(|name| row.contains(&long(name)));
        let mut names = names.copied().collect::<Vec<_>>().join(" ");
        if let Some((_, more)) = row.split_once('+') {
            names = format!("{names} +{}", more.split(' ').next().unwrap());
        }
        if shown.last() != Some(&names) {
            shown.push(names);
        }
    }

    assert_eq!(
        shown,
        [
            "one two bad now next final",
            "one bad now next final +1",
            "bad now next final +2",
            "bad now next +3",
            "bad now +4",
            "bad +5",
        ]
    );
}

#[test]
fn the_box_is_left_out_when_the_height_has_no_room_for_it_and_one_card() {
    let tasks = vec![task(1, TaskState::Failed, "a", 1)];
    let mut app = app(Scheme::Plain, tasks);
    let mut with_box = |height| {
        let screen = lines(&mut app, 100, height).join("\n");
        screen.contains("─ task 1  Task number 1")
    };

    // Above the cards, a card, the box with its border, and the last two rows.
    assert!(with_box(4 + 4 + 6 + 2));
    assert!(!with_box(4 + 4 + 6 + 2 - 1));
    assert!(!with_box(10));
}

#[test]
fn the_columns_take_the_shares_of_the_design_and_ready_33_cells_where_there_is_room() {
    for (total, with_a_queue, folded) in [
        // Beside the list of projects in 118, 120, and 160 columns.
        (96, [19, 20, 28, 29], [11, 24, 28, 33]),
        (98, [19, 20, 28, 31], [11, 25, 29, 33]),
        (138, [27, 35, 43, 33], [11, 36, 57, 34]),
        // Without the list.
        (100, [20, 20, 28, 32], [11, 25, 31, 33]),
        (101, [20, 20, 28, 33], [11, 26, 31, 33]),
        (103, [20, 22, 28, 33], [11, 26, 33, 33]),
        (117, [23, 30, 31, 33], [11, 30, 43, 33]),
        // The shares alone are enough.
        (178, [35, 46, 56, 41], [11, 48, 75, 44]),
    ] {
        assert_eq!(column_widths(total, false), with_a_queue, "{total}");
        assert_eq!(column_widths(total, true), folded, "{total}");
    }
}

#[test]
fn in_120_columns_a_ready_card_says_whether_its_pull_request_can_be_merged() {
    let queued = task(40, TaskState::Queued, "waits for a slot", 1);
    let needs_you = task(41, TaskState::Failed, "test: exit code 1", 1);
    for (more, expected) in [
        (
            vec![],
            [
                "│ has other commits, ✓ checks… │",
                "│ ✓ checks passed, needs an a… │",
                "│ ✓ checks passed, draft       │",
                "│ ▸ waits for GitHub           │",
                "╰ ✓agent ✓gates -you ▸PR #214 ─╯",
                "│ ▸ checks run                 │",
                "│ ✓ ready to merge             │",
            ],
        ),
        (
            vec![queued, needs_you],
            [
                "│ PR #217 has other commits… │",
                "│ PR #216 ✓ checks passed, … │",
                "│ PR #215 ✓ checks passed, … │",
                "│ PR #214 ▸ waits for GitHub │",
                "╰ ✓agent ✓gates -you ▸PR ────╯",
                "│ PR #213 ▸ checks run       │",
                "│ PR #212 ✓ ready to merge   │",
            ],
        ),
    ] {
        let mut app = app(Scheme::Plain, [ready_pull_requests(), more].concat());
        let screen = lines(&mut app, 120, 60).join("\n");
        for row in expected {
            assert!(screen.contains(row), "{row}\n{screen}");
        }
    }
}

#[test]
fn a_card_of_every_column_has_room_for_14_cells_of_its_title_in_every_width() {
    let states = [
        TaskState::Queued,
        TaskState::Running,
        TaskState::Failed,
        TaskState::Passed,
    ];
    let titled = |(id, state)| Task {
        prompt: Some("Fix the crash!".to_owned()),
        ..task(id, state, "recorded", 1)
    };
    let all: Vec<Task> = (1..).zip(states).map(titled).collect();
    for width in 100..=160 {
        // With a queue, and with that column folded.
        for tasks in [&all[..], &all[1..]] {
            let mut app = app(Scheme::Plain, tasks.to_vec());
            let screen = lines(&mut app, width, 14).join("\n");
            let whole = screen.matches(" Fix the crash! ").count();
            assert_eq!(whole, tasks.len(), "{width}\n{screen}");
        }
    }
}

#[test]
fn the_columns_keep_their_widths_when_a_task_moves_to_a_column_that_was_empty() {
    let columns_with = |states: [TaskState; 2]| {
        let tasks = (1..)
            .zip(states)
            .map(|(id, state)| task(id, state, "", 1))
            .collect();
        let mut app = app(Scheme::Plain, tasks);
        render(&mut app, 120, 34);
        let places = app.hits.places.into_iter();
        let columns = places.filter(|(_, does)| matches!(does, Does::Column(_)));
        columns.collect::<Vec<_>>()
    };
    let (runs, failed, passed) = (TaskState::Running, TaskState::Failed, TaskState::Passed);

    let before = columns_with([runs, runs]);

    assert_eq!(before.len(), 4);
    for states in [
        [runs, failed],
        [runs, passed],
        [failed, passed],
        [passed, passed],
    ] {
        assert_eq!(columns_with(states), before, "{states:?}");
    }
}

#[test]
fn without_color_the_states_the_chosen_task_and_the_part_with_the_keys_can_be_told_apart() {
    let states = || {
        vec![
            task(1, TaskState::Queued, "waits for a slot", 1),
            task(2, TaskState::Preparing, "a slot became free", 1),
            task(3, TaskState::Running, "setup finished", 1),
            verifying(4, (1, 2, "lint"), 1),
            task(5, TaskState::NeedsReview, "nothing changed", 1),
            task(6, TaskState::Failed, "test: exit code 1", 1),
            task(7, TaskState::Error, "agent: exit code 1", 1),
            task(8, TaskState::Passed, "every check passed", 1),
        ]
    };
    for (width, height) in [(80, 24), (200, 40)] {
        let mut app = app(Scheme::Plain, states());
        let buffer = render(&mut app, width, height);
        let plain =
            |cell: &ratatui::buffer::Cell| (cell.fg, cell.bg) == (Color::Reset, Color::Reset);
        assert!(buffer.content.iter().all(plain));

        let mut seen = std::collections::BTreeSet::new();
        let mut chosen = Vec::new();
        let cards = app.hits.tasks();
        assert_eq!(cards.len(), 8);
        for (area, id) in &cards {
            let rows = (area.y..area.bottom()).map(|y| {
                let cells = (area.x..area.right()).map(|x| buffer[(x, y)].symbol());
                cells.collect::<String>()
            });
            let card = rows.collect::<Vec<_>>().join("\n");
            let mark = card.chars().find(|char| "·⠋?✗!✓".contains(*char));
            let overview = app.spaces.shown().live.task(*id).unwrap();
            let why = crate::card::reason(overview, here());
            assert!(card.contains(&why), "{card}");
            assert!(seen.insert((mark.unwrap(), why)), "{card}");
            if card.contains('┏') || card.contains('▌') {
                chosen.push(Some(*id));
            }
        }
        assert_eq!(chosen, [app.spaces.shown().selected]);

        let overview = app.spaces.shown().selected_task().unwrap().clone();
        open(&mut app, results(&overview), &named);
        for (key, pane) in [('h', Pane::List), ('l', Pane::Text)] {
            app.event(Event::Key(KeyCode::Char(key).into()));
            let buffer = render(&mut app, width, height);
            for other in [Pane::List, Pane::Text] {
                let area = app.hits.place(&Does::Pane(other)).unwrap();
                let has_the_keys = pane == other;
                let corner = buffer[(area.x, area.y)].modifier;
                assert_eq!(corner.contains(Modifier::BOLD), has_the_keys);
                assert_eq!(corner.contains(Modifier::DIM), !has_the_keys);
            }
        }
    }
}

#[test]
fn what_is_under_the_pointer_is_lighter() {
    let mut app = app(Scheme::Dark, vec![task(1, TaskState::Running, "", 1)]);
    render(&mut app, 120, 34);
    let &(button, _) = app.hits.buttons().last().unwrap();
    let ground = |app: &mut App, x, y| {
        mouse(app, MouseEventKind::Moved, (x, y));
        let color = render(app, 120, 34)[(button.x, button.y)].bg;
        app.theme.name(color)
    };

    assert_eq!(ground(&mut app, button.x, button.y), "hover");
    assert_eq!(ground(&mut app, button.x, button.y - 1), "surface");
}

#[test]
fn a_column_that_does_not_fit_counts_the_cards_above_and_below() {
    let tasks: Vec<Task> = (1..=12)
        .map(|id| task(id, TaskState::Failed, "a", 1))
        .collect();
    let mut app = app(Scheme::Plain, tasks);
    render(&mut app, 100, 24);

    let screen = lines(&mut app, 100, 24).join("\n");
    assert!(screen.contains("↓ 10 more"), "{screen}");

    for _ in 0..11 {
        app.step(1);
    }
    let screen = lines(&mut app, 100, 24).join("\n");
    assert!(screen.contains("Needs you ↑10 "), "{screen}");
    assert!(!screen.contains('↓'), "{screen}");
    assert!(
        screen.contains("┏━ ✗ 1 ━"),
        "the chosen card is in view: {screen}"
    );
}

#[test]
fn an_empty_queue_folds_to_its_heading_and_the_others_get_its_room() {
    let mut with_queue = app(
        Scheme::Plain,
        vec![
            task(1, TaskState::Queued, "waits", 1),
            task(2, TaskState::Failed, "f", 1),
        ],
    );
    let mut without = app(Scheme::Plain, vec![task(2, TaskState::Failed, "f", 1)]);

    let wide = lines(&mut with_queue, 100, 30);
    let folded = lines(&mut without, 100, 30);

    assert!(folded[2].starts_with(" Queued 0  "), "{:?}", folded[2]);
    let rule = |line: &str| line.chars().filter(|&char| char == '━').count();
    assert!(rule(&folded[3]) > rule(&wide[3]));
}

/// The length of a text that is slow to go through more than once.
const MEGABYTE: usize = 1 << 20;

/// Text that tries to change the screen, and text that is hard to measure, of which one has
/// `length` characters.
fn hostile(length: usize) -> Vec<Task> {
    let escapes =
        "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{7f}\u{85}\u{9b}31m";
    let wide = "検索結果を新しい順に並べ替える 👨\u{200d}👩\u{200d}👧 ที่นี่ हिन्दी e\u{301}";
    let huge = "x".repeat(length);
    let states = [
        TaskState::Queued,
        TaskState::Preparing,
        TaskState::Running,
        TaskState::Verifying,
        TaskState::Passed,
        TaskState::Failed,
        TaskState::Error,
        TaskState::NeedsReview,
        TaskState::Error,
        TaskState::Passed,
        TaskState::Merged,
    ];
    let prompts = [escapes, wide, &huge, "\n\n", escapes];
    let mut all: Vec<Task> = states
        .into_iter()
        .enumerate()
        .map(|(index, state)| {
            let mut overview = task(
                u64::try_from(index).unwrap() + 1,
                state,
                [escapes, wide, &huge][index % 3],
                index as u64 * 4000,
            );
            overview.prompt = Some(prompts[index % prompts.len()].to_owned());
            overview.branch = escapes.to_owned();
            if state == TaskState::Verifying {
                overview.running_check = Some(CheckStarted {
                    name: escapes.to_owned(),
                    number: 1,
                    total: 2,
                });
            }
            overview
        })
        .collect();
    // A pull request with every kind of text that GitHub brings.
    let said = with_check(github(), escapes, PullRequestCheckOutcome::Failed);
    let said = with_review(said, escapes, ReviewVerdict::ChangesRequested, false);
    let mut said = conflicting(said, Some(&[escapes]));
    said.base = escapes.into();
    let mut hostile = with_status(20, said, 4000);
    hostile.prompt = Some(escapes.to_owned());
    all.push(hostile);
    all
}

#[test]
fn escape_sequences_direction_overrides_and_wide_characters_cannot_break_the_screen() {
    let mut cards_checked = 0;
    for width in 1..=140 {
        // On the others it is so long that a `u16` counts no column of it, like a megabyte.
        let length = if width == 140 { MEGABYTE } else { 1 << 16 };
        let tasks = hostile(length);
        for height in [1, 2, 3, 6, 12, 24, 40] {
            let mut app = app(Scheme::Dark, tasks.clone());
            let buffer = render(&mut app, width, height);

            for y in 0..height {
                for x in 0..width {
                    let symbol = buffer[(x, y)].symbol();
                    assert!(
                        !symbol.chars().any(controls),
                        "{width}x{height}: {symbol:?} at {x},{y}"
                    );
                }
            }
            for (area, id) in app.hits.tasks() {
                if app.layout != crate::app::Layout::Columns || area.height != 4 {
                    continue;
                }
                cards_checked += 1;
                let at = |x, y| buffer[(x, y)].symbol().to_owned();
                let (left, right) = (area.x, area.x + area.width - 1);
                let (top, bottom) = (area.y, area.y + 3);
                let chosen = app.spaces.shown().selected == Some(id);
                let (corners, side) = if chosen {
                    (["┏", "┓", "┗", "┛"], "┃")
                } else {
                    (["╭", "╮", "╰", "╯"], "│")
                };
                let found = [
                    at(left, top),
                    at(right, top),
                    at(left, bottom),
                    at(right, bottom),
                ];
                assert_eq!(found, corners, "{width}x{height}: corners of task {id}");
                for row in [top + 1, top + 2] {
                    assert_eq!(
                        [at(left, row), at(right, row)],
                        [side, side],
                        "{width}x{height}: sides of task {id}"
                    );
                }
            }
        }
    }
    assert!(cards_checked > 500, "{cards_checked}");
}

#[test]
fn a_row_drawn_over_wide_characters_leaves_nothing_of_them_on_the_terminal() {
    let size = std::num::NonZeroU16::new;
    let mut screen = vt100::Parser::new(size(24).unwrap(), size(80).unwrap(), 0);
    let wide = |id, seconds| {
        let mut overview = task(id, TaskState::Passed, "ok", seconds);
        overview.prompt = Some("検索結果を新しい順に並べ替える".to_owned());
        overview
    };
    let narrow = |id, seconds| {
        let mut overview = task(id, TaskState::Passed, "ok", seconds);
        overview.prompt = Some("a b c d e f g h i j k l m n o p".to_owned());
        overview
    };
    let options = ratatui::TerminalOptions {
        viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 80, 24)),
    };
    let backend = ratatui::backend::CrosstermBackend::new(&mut screen);
    let mut terminal = ratatui::Terminal::with_options(backend, options).unwrap();
    let mut expected = String::new();
    for tasks in [
        vec![wide(1, 1), narrow(2, 1)],
        vec![narrow(1, 1), wide(2, 1)],
        vec![narrow(1, 1), narrow(2, 1)],
    ] {
        let mut app = app(Scheme::Dark, tasks);
        terminal
            .draw(|frame| super::draw(&mut app, crate::fixtures::now(), frame))
            .unwrap();
        expected = text(&render(&mut app, 80, 24));
    }
    drop(terminal);

    let shown: Vec<String> = screen
        .screen()
        .rows(0, 80)
        .map(|row| row.trim_end().to_owned())
        .collect();
    assert_eq!(shown.join("\n"), expected);
}

#[test]
fn the_list_cuts_what_does_not_fit_on_its_row() {
    let mut app = app(Scheme::Plain, hostile(MEGABYTE));

    for line in lines(&mut app, 60, 30) {
        assert!(crate::text::width(&line) <= 60, "{line:?}");
    }
}

#[test]
fn the_list_leaves_out_the_word_of_a_task_beside_the_selected_one_without_room() {
    let tasks = vec![
        task(1, TaskState::Running, "ready", 40),
        waits_for(2, &[(1, TaskState::Running)], None),
    ];
    let mut app = app(Scheme::Plain, tasks);
    let mut row = |width| {
        let shown = lines(&mut app, width, 12);
        shown.into_iter().find(|row| row.contains("· 2")).unwrap()
    };
    assert_eq!(row(19), "  · 2   Task…after");
    assert_eq!(row(18), "  · 2   Task numb…");
}

#[test]
fn the_list_shows_the_issue_beside_the_number_if_the_title_keeps_some_room() {
    let mut with_issue = task(4, TaskState::Running, "", 180);
    with_issue.issue = Some(issue(52));
    let tasks = vec![with_issue, task(12, TaskState::Running, "", 180)];
    let mut app = app(Scheme::Plain, tasks);

    let mut row = |width, number: &str| {
        let rows = lines(&mut app, width, 24);
        let found = rows.iter().find(|row| row.contains(number));
        found.unwrap_or_else(|| panic!("{rows:#?}")).clone()
    };
    // The reasons and the ages stay in their columns, and the other title too.
    let wide = |start: &str| format!("{start:<42}{:<35}3m", "the agent works");
    assert_eq!(row(80, "⠋ 12"), wide(" ▌⠋ 12  Task number 12"));
    assert_eq!(row(80, "⠋  4"), wide("  ⠋  4 ─ #52 Task number 4"));
    // 8 cells for the title, and one fewer.
    assert_eq!(row(24, "⠋  4"), "  ⠋  4 ─ #52 Task nu…3m");
    assert_eq!(row(23, "⠋  4"), "  ⠋  4  Task number…3m");
}

#[test]
fn the_verifying_card_names_the_gate_that_runs() {
    let mut app = app(Scheme::Plain, vec![verifying(3, (2, 4, "lint"), 5)]);

    let screen = lines(&mut app, 100, 30).join("\n");

    assert!(screen.contains("gate 2 of 4: lint"), "{screen}");
}
