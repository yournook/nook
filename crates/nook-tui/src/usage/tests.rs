use std::time::Duration;

use nook_protocol::account::Override;
use nook_protocol::config::Kind;
use nook_protocol::protocol::{Request, Response, Snapshot};
use nook_protocol::task::{TaskId, TaskState};
use nook_protocol::usage::{Finding, Limit, LimitKind, Report, Usage};

use super::{left, of_account};
use crate::app::{App, Bottom, Update};
use crate::asker::Ask;
use crate::asker::Want;
use crate::fixtures::*;
use crate::theme::Scheme;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode};
use ratatui::layout::Rect;
use ratatui::style::Modifier;

const MINUTE: Duration = Duration::from_mins(1);
const HOUR: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);

/// Too narrow for the list of projects beside the board.
const SIZE: (u16, u16) = (110, 34);

/// A board whose 5 hours and week are used to these shares.
fn board(shares: [u32; 2]) -> App {
    let tasks = vec![task(1, TaskState::Running, "why", 1)];
    let mut app = app(Scheme::Dark, tasks);
    app.here().usage = Some(usage(shares));
    app
}

/// The last row, and the one above it.
fn rows(app: &mut App, (width, height): (u16, u16)) -> [String; 2] {
    let screen = text(&render(app, width, height));
    let rows: Vec<&str> = screen.lines().collect();
    [1, 2].map(|from_below| rows[usize::from(height) - from_below].trim().to_owned())
}

fn row(app: &mut App, size: (u16, u16)) -> String {
    let [last, _] = rows(app, size);
    last
}

/// What the last row says of the usage.
fn said(app: &mut App, size: (u16, u16)) -> String {
    let row = row(app, size);
    row.find("claude").map_or("", |at| &row[at..]).to_owned()
}

/// Where the usage can be clicked.
fn place(app: &App) -> Rect {
    app.hits.button(KeyCode::Char('u')).unwrap()
}

fn no_answer() -> Finding {
    Finding::Unavailable {
        reason: "Claude Code did not answer within 120s.".to_owned(),
        earlier: None,
    }
}

fn unavailable() -> Vec<Usage> {
    found(no_answer())
}

/// A board of a user who has agents of both kinds.
fn board_of_both(claude_code: [u32; 2], in_codex: [u32; 2]) -> App {
    let mut app = board(claude_code);
    app.here().usage = Some(usage_of_both(claude_code, in_codex));
    app
}

/// What the last row says after the buttons.
fn said_of_both(app: &mut App, width: u16) -> String {
    render(app, width, 24);
    let place = place(app);
    let buffer = render(app, width, 24);
    let cells = (place.x..place.right()).map(|x| buffer[(x, 23)].symbol());
    cells.collect()
}

#[test]
fn two_kinds_are_side_by_side_in_fewer_words_the_narrower_the_row_is() {
    for (width, expected) in [
        // It leaves the 52 columns before it to the buttons.
        (
            109,
            "claude  5% 3h41m   49% 1d8h   codex  30% 2h10m   12% 4d3h",
        ),
        (108, "claude  49% 1d8h   codex  30% 2h10m"),
        (87, "claude  49% 1d8h   codex  30% 2h10m"),
        (86, "claude  49%   codex  30%"),
        (76, "claude  49%   codex  30%"),
        (75, "claude  49% 1d8h"),
    ] {
        let mut app = board_of_both([5, 49], [30, 12]);
        assert_eq!(said_of_both(&mut app, width), expected, "{width}");
    }
}

#[test]
fn if_only_one_kind_has_room_it_is_the_one_that_the_user_should_notice_most() {
    for (claude_code, in_codex, expected) in [
        ([5, 49], [30, 12], "claude  49% 1d8h"),
        ([5, 49], [80, 12], "codex  ! 80% 2h10m"),
        ([5, 80], [80, 12], "claude  ! 80% 1d8h"),
        ([5, 99], [100, 12], "codex  ! limit 2h10m"),
        ([5, 100], [100, 12], "claude  ! limit 1d8h"),
    ] {
        let mut app = board_of_both(claude_code, in_codex);
        assert_eq!(said_of_both(&mut app, 70), expected);
    }
}

#[test]
fn a_limit_of_one_kind_is_beside_the_numbers_of_the_other() {
    let mut app = board_of_both([5, 49], [100, 12]);
    for (width, expected) in [
        (
            160,
            "claude  5% 3h41m   49% 1d8h   codex  ! limit until 10:10",
        ),
        (100, "claude  49% 1d8h   codex  ! limit 2h10m"),
        // It does not say that no agent can work, because Claude Code can.
        (80, "codex  ! limit until 10:10"),
    ] {
        assert_eq!(said_of_both(&mut app, width), expected, "{width}");
    }
    press_keys(&mut app, "u");
    let shown = screen(&mut app, SIZE);
    let line = " No agent of Codex can work until 10:10.";
    assert!(shown.contains(line), "{shown}");

    // The same if Codex tells nothing, which the row does not say.
    let mut app = board_of_both([100, 49], [30, 12]);
    app.here().usage.as_mut().unwrap()[1] = found_of(codex(), no_answer());
    assert_eq!(said_of_both(&mut app, 160), "claude  ! limit until 11:41");
}

#[test]
fn a_task_says_only_of_its_own_kind_that_a_limit_is_reached() {
    let at = |kind| at_limit_of(codex(), 1, kind, HOUR);
    let mut app = board_of_both([5, 49], [80, 12]);
    put(&mut app, at(LimitKind::FiveHours));
    let expected = "claude  5% 3h41m   49% 1d8h   codex  ! limit until 09:00";
    assert_eq!(said_of_both(&mut app, 160), expected);

    // Only what Codex says later takes it back.
    let mut app = board_of_both([5, 49], [79, 12]);
    put(&mut app, at(LimitKind::FiveHours));
    let expected = "claude  5% 3h41m   49% 1d8h   codex  79% 2h10m   12% 4d3h";
    assert_eq!(said_of_both(&mut app, 160), expected);

    let mut app = board([5, 49]);
    app.here().usage = None;
    put(&mut app, at(LimitKind::Week));
    let expected = "codex  ! limit reached, no agent can work until 09:00";
    assert_eq!(said_of_both(&mut app, 160), expected);
}

#[test]
fn with_several_accounts_the_board_names_the_one_that_is_used_and_says_only_its_limit() {
    let mut app = board([5, 49]);
    app.here().usage = Some(usage_with_work());
    for (accounts, expected) in [
        (
            no_added_account(),
            "claude  ! limit until 11:41   codex  30% 2h10m   12% 4d3h",
        ),
        (
            with_work(Kind::of_template().into()),
            "claude default  ! limit until 11:41   codex  30% 2h10m   12% 4d3h",
        ),
        (
            with_work(work()),
            "claude work  5% 3h41m   49% 1d8h   codex  30% 2h10m   12% 4d3h",
        ),
    ] {
        app.here().accounts = accounts;
        assert_eq!(said_of_both(&mut app, 160), expected);
    }

    // Alone, it does not say that no agent can work, because one of another account can.
    app.here().usage.as_mut().unwrap().truncate(2);
    app.here().accounts = with_work(Kind::of_template().into());
    let expected = "claude default  ! limit until 11:41";
    assert_eq!(said_of_both(&mut app, 160), expected);
    press_keys(&mut app, "u");
    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains("can work until"), "{shown}");
}

#[test]
fn beside_a_limit_that_is_reached_an_account_says_only_a_week_that_has_something_left() {
    for (shares, expected) in [
        ([5, 49], &["5h    5% 3h41m", "Week   49% 1d8h"][..]),
        ([100, 49], &["! Limit until 11:41", "Week   49% 1d8h"]),
        ([5, 100], &["! Limit until Sat 16:00"]),
        ([100, 100], &["! Limit until Sat 16:00"]),
    ] {
        let mut app = board(shares);
        // The time is that of the last frame.
        render(&mut app, SIZE.0, SIZE.1);
        let says = of_account(&app, Kind::of_template().into());
        let says: Vec<_> = says.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(says, expected, "{shares:?}");
    }
}

#[test]
fn the_board_names_the_login_without_nook_where_a_variable_decides() {
    let mut app = board([5, 49]);
    (app.here().usage, app.here().accounts) = (Some(usage_with_work()), with_work(work()));
    let shown = app.spaces.shown().label.clone();
    let other = "another one".to_owned();
    for (projects, expected) in [
        (None, "claude default"),
        (Some(vec![other.clone(), shown]), "claude default"),
        (Some(vec![other]), "claude work"),
    ] {
        app.here().accounts.overrides = vec![Override {
            kind: Kind::of_template(),
            variable: "A_KEY".to_owned(),
            projects,
            is_from_shell: true,
        }];
        let said = said_of_both(&mut app, 160);
        assert!(said.starts_with(expected), "{said}");
    }
    app.here().accounts.overrides = vec![Override {
        kind: codex(),
        variable: "A_KEY".to_owned(),
        projects: None,
        is_from_shell: true,
    }];
    assert!(said_of_both(&mut app, 160).starts_with("claude work"));
}

#[test]
fn the_limit_of_a_task_is_that_of_the_account_that_it_used() {
    let mut stopped = at_limit(1, LimitKind::FiveHours, HOUR);
    stopped.stopped_at_limit.as_mut().unwrap().account = work().id;
    let mut app = board([5, 49]);
    put(&mut app, stopped);
    app.here().accounts = with_work(Kind::of_template().into());
    assert_eq!(said(&mut app, SIZE), "claude default  5% 3h41m   49% 1d8h");
    app.here().accounts = with_work(work());
    assert_eq!(said(&mut app, SIZE), "claude work  ! limit until 09:00");
    // What the account says later takes it back.
    app.here()
        .usage
        .as_mut()
        .unwrap()
        .push(usage_of_work([6, 49]));
    assert_eq!(said(&mut app, SIZE), "claude work  6% 3h41m   49% 1d8h");
}

#[test]
fn codex_without_numbers_is_only_in_the_dialog() {
    let refused = Finding::Unavailable {
        reason: "Codex did not answer within 120s.".to_owned(),
        earlier: None,
    };
    for (of_codex, why) in [
        (
            first_try_of(codex()),
            " Codex is asked. This can take 2 minutes.",
        ),
        (
            found_of(codex(), refused),
            " Codex did not answer within 120s.",
        ),
    ] {
        let mut app = board([5, 49]);
        app.here().usage.as_mut().unwrap().push(of_codex.clone());
        assert_eq!(said(&mut app, SIZE), "claude  5% 3h41m   49% 1d8h");
        press_keys(&mut app, "u");
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(why) && shown.contains(" 49%"), "{shown}");

        app.shows_usage = None;
        app.here().usage = Some(vec![of_codex]);
        render(&mut app, SIZE.0, SIZE.1);
        assert_eq!(app.hits.button(KeyCode::Char('u')), None);
    }
    let mut app = board([5, 49]);
    app.here().usage = Some(vec![usage_of_codex([30, 12])]);
    assert_eq!(said_of_both(&mut app, 110), "codex  30% 2h10m   12% 4d3h");
    assert_eq!(said_of_both(&mut app, 80), "codex  30% 2h10m");
}

#[test]
fn the_dialog_has_a_section_for_each_kind_that_is_used() {
    let mut app = board_of_both([5, 49], [30, 12]);
    press_keys(&mut app, "u");
    let shown = screen(&mut app, (80, 24));
    let inside = shown.lines().filter_map(|line| line.split('│').nth(1));
    let inside: Vec<&str> = inside.map(str::trim).collect();
    let at = |text: &str| {
        let is_it = |line: &&str| line.starts_with(text);
        inside.iter().position(is_it).expect(&shown)
    };
    let (claude, codex) = (at("Claude Code "), at("Codex "));
    assert_eq!(codex, claude + 8, "{shown}");
    assert_eq!(inside[codex - 1], "", "{shown}");
    assert!(inside[codex + 1].contains("● default"), "{shown}");
    assert!(inside[codex + 2].contains("30%  10:10"), "{shown}");
    assert!(inside[codex + 3].contains("12%  Tue 11:00"), "{shown}");
    assert!(!shown.contains("can work until"), "{shown}");

    app.here().usage.as_mut().unwrap()[1] = found_of("codex".parse().unwrap(), Finding::NotUsed);
    let shown = screen(&mut app, (80, 24));
    assert!(
        shown.contains("Claude Code ") && !shown.contains("Codex"),
        "{shown}"
    );
}

#[test]
fn the_dialog_says_if_there_is_no_kind_to_show() {
    let not_used = found(Finding::NotUsed).remove(0);
    for (usage, expected) in [
        (None, " The daemon is not connected."),
        (
            Some(vec![not_used.clone(), Usage::unknown(codex())]),
            " nook looks for an agent that can tell its usage.",
        ),
        (
            Some(vec![not_used]),
            " No agent of your projects can tell its usage.",
        ),
    ] {
        let mut app = board([5, 49]);
        app.here().usage = usage;
        press_keys(&mut app, "u");
        let shown = screen(&mut app, SIZE);
        let mut rows = shown.lines().skip_while(|row| !row.contains(expected));
        // One empty row is between them, because there is nothing about an account.
        assert!(
            rows.nth(2).is_some_and(|row| row.contains(" esc ")),
            "{shown}"
        );
    }
}

#[test]
fn the_time_that_is_left_has_two_units() {
    let cases = [
        (Duration::ZERO, "<1m"),
        (Duration::from_secs(59), "<1m"),
        (MINUTE * 12, "12m"),
        (HOUR, "1h0m"),
        (HOUR * 3 + MINUTE * 41, "3h41m"),
        (DAY, "1d0h"),
        (DAY + HOUR * 8 + MINUTE * 59, "1d8h"),
    ];
    for (duration, expected) in cases {
        assert_eq!(left(now() + duration, now()), expected);
    }
    assert_eq!(left(now() - HOUR, now()), "<1m");
}

#[test]
fn the_board_shows_both_windows_then_only_the_active_one_and_then_nothing() {
    let mut app = board([5, 49]);
    for width in [100, 118, 160] {
        assert_eq!(said(&mut app, (width, 34)), "claude  5% 3h41m   49% 1d8h");
    }
    for width in [99, 80, 33] {
        assert_eq!(said(&mut app, (width, 24)), "claude  49% 1d8h");
    }
    // The button that lists the others stays as long as anything.
    let narrowest = "space More   claude  49% 1d8h";
    assert_eq!(row(&mut app, (32, 24)), narrowest);
    assert!(row(&mut app, (31, 24)).starts_with("space More"));
    assert_eq!(said(&mut app, (31, 24)), "");
    for (width, height) in [(1, 1), (5, 3), (30, 6), (200, 2)] {
        render(&mut app, width, height);
        app.shows_usage = app.shows_usage.xor(Some(MachineId::FIRST));
        render(&mut app, width, height);
    }
}

#[test]
fn in_a_narrow_window_the_first_limit_stands_for_one_that_is_not_marked_or_over() {
    let narrow = (80, 24);
    let mut unmarked = board([5, 49]);
    let mut over = board([5, 49]);
    let change = |app: &mut App, change: &dyn Fn(&mut Limit)| {
        change_report(app, |report| report.limits.iter_mut().for_each(change));
    };
    change(&mut unmarked, &|limit| limit.is_active = false);
    change(&mut over, &|limit| {
        if limit.is_active {
            limit.resets_at = Some(now());
        }
    });
    assert_eq!(said(&mut unmarked, narrow), "claude  5% 3h41m");
    assert_eq!(said(&mut over, narrow), "claude  5% 3h41m");

    // A limit of another kind is there only if it is the marked one.
    let mut other = board([5, 49]);
    change(&mut other, &|limit| limit.kind = LimitKind::Other);
    for size in [narrow, SIZE] {
        assert_eq!(said(&mut other, size), "claude  49% 1d8h");
    }
    change(&mut other, &|limit| limit.is_active = false);
    for size in [narrow, SIZE] {
        assert_eq!(said(&mut other, size), "claude  -");
    }
}

#[test]
fn it_is_at_the_same_place_whichever_card_is_chosen_and_nothing_is_over_it() {
    let (tasks, results) = like_the_design();
    let many = results.details.task.id;
    let few = TaskId::new(20).unwrap();
    let usages = [
        (first_try(), ["claude  -"; 3]),
        (
            usage([85, 99]),
            [
                "claude  ! 99% 1d8h",
                "claude  ! 85% 3h41m   ! 99% 1d8h",
                "claude  ! 85% 3h41m   ! 99% 1d8h",
            ],
        ),
        (
            usage([85, 100]),
            [
                "claude  ! limit 1d8h",
                "claude  ! limit until Sat 16:00",
                "claude  ! limit reached, no agent can work until Sat 16:00",
            ],
        ),
    ];
    for (usage, [narrow, middle, wide]) in usages {
        for (size, expected) in [
            ((80, 24), narrow),
            ((100, 30), middle),
            ((110, 34), wide),
            ((120, 34), wide),
            ((160, 40), wide),
        ] {
            let mut app = app(Scheme::Dark, tasks.clone());
            app.here().usage = Some(usage.clone());
            let mut counts = Vec::new();
            for id in [many, few] {
                app.spaces.shown_mut().select(id);
                app.settle_details();
                if id == many {
                    give_results(&mut app, results.clone());
                }
                let buffer = render(&mut app, size.0, size.1);
                let last = size.1 - 1;
                let cells = |from: u16, to: u16| -> String {
                    (from..to).map(|x| buffer[(x, last)].symbol()).collect()
                };

                let place = place(&app);
                let width = u16::try_from(expected.len()).unwrap();
                assert_eq!(place, Rect::new(size.0 - 1 - width, last, width, 1));
                assert_eq!(cells(place.x, size.0), format!("{expected} "));

                let mut end = 0;
                let mut texts = Vec::new();
                let hits = app.hits.buttons().into_iter().map(|(area, _)| area);
                for area in hits.filter(|area| area.y == last && *area != place) {
                    assert!(area.x > end && area.right() + 2 <= place.x, "{area:?}");
                    assert_eq!(cells(end, area.x).trim(), "");
                    texts.push(cells(area.x, area.right()).trim().to_owned());
                    end = area.right();
                }
                assert_eq!(cells(end, place.x).trim(), "");
                if id == many {
                    let decisions = ["a Approve", "r Reject"].map(str::to_owned);
                    assert!(decisions.iter().all(|it| texts.contains(it)), "{texts:?}");
                }
                counts.push(texts.len());
            }
            // In a narrower row, more of the short names can fit.
            assert!(size.0 < 160 || counts[0] >= counts[1], "{counts:?}");
        }
    }
}

#[test]
fn it_stands_out_with_a_mark_and_a_color_from_80_percent_on() {
    let mut app = board([79, 80]);
    let buffer = render(&mut app, SIZE.0, SIZE.1);
    let y = SIZE.1 - 1;
    let line: String = (0..SIZE.0).map(|x| buffer[(x, y)].symbol()).collect();
    assert!(line.contains("claude  79% 3h41m   ! 80% 1d8h"), "{line}");
    let at = |text: &str| {
        let before = &line[..line.find(text).unwrap()];
        &buffer[(u16::try_from(before.chars().count()).unwrap(), y)]
    };
    assert_ne!(at("! 80%").fg, at("79%").fg);
    assert!(at("! 80%").modifier.contains(Modifier::BOLD));
    assert!(!at("79%").modifier.contains(Modifier::BOLD));
}

#[test]
fn without_a_number_the_board_has_a_hyphen_if_claude_code_is_asked_and_else_nothing() {
    let asked_again = |mut usages: Vec<Usage>| {
        usages[0].asking = true;
        usages
    };
    let not_used = || found(Finding::NotUsed);
    let all = [
        (None, ""),
        (Some(vec![Usage::unknown(Kind::of_template())]), ""),
        (Some(not_used()), ""),
        (Some(asked_again(not_used())), ""),
        (Some(first_try()), "claude  -"),
        (Some(unavailable()), "claude  -"),
        (Some(asked_again(unavailable())), "claude  -"),
    ];
    for (usage, expected) in all {
        let mut app = board([5, 49]);
        app.here().usage.clone_from(&usage);
        for size in [SIZE, (80, 24)] {
            assert_eq!(said(&mut app, size), expected, "{usage:?}");
        }
        press_keys(&mut app, "u");
        let screen = screen(&mut app, SIZE);
        assert!(screen.contains("─ Usage and accounts ─"), "{screen}");
        assert!(!screen.contains('%'), "{screen}");
    }
}

/// What the wide board says until `time`.
fn reached(time: &str) -> String {
    format!("claude  ! limit reached, no agent can work until {time}")
}

/// Changes what Claude Code has just told.
fn change_report(app: &mut App, change: impl FnOnce(&mut Report)) {
    let answer = app.here().usage.as_mut().unwrap()[0]
        .answer
        .as_mut()
        .unwrap();
    let Finding::Reported(report) = &mut answer.finding else {
        unreachable!()
    };
    change(report);
}

#[test]
fn a_task_that_stopped_at_a_limit_says_it_without_any_answer_until_it_ends() {
    for usage in [
        None,
        Some(first_try()),
        Some(unavailable()),
        Some(found(Finding::NotUsed)),
    ] {
        let mut app = board([5, 49]);
        app.here().usage = usage;
        put(&mut app, at_limit(1, LimitKind::FiveHours, HOUR * 3));
        assert_eq!(said(&mut app, SIZE), reached("11:00"));
        assert_eq!(said(&mut app, (80, 24)), "claude  ! limit until 11:00");
        press_keys(&mut app, "u");
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(" No agent can work until 11:00."), "{shown}");
    }

    let mut app = board([5, 49]);
    app.here().usage = None;
    put(&mut app, at_limit(1, LimitKind::FiveHours, HOUR * 3));
    let mut at = |after| text(render_at(&mut app, now() + after, SIZE).backend().buffer());
    let shown = at(MINUTE * 179);
    assert!(shown.ends_with(&reached("11:00")), "{shown}");
    let shown = at(HOUR * 3);
    assert!(!shown.contains("Limit reached"), "{shown}");
}

#[test]
fn the_limit_that_ends_last_counts_and_that_of_one_model_does_not() {
    let mut app = board([5, 49]);
    app.here().usage = None;
    put(&mut app, at_limit(1, LimitKind::Other, DAY * 3));
    assert_eq!(said(&mut app, SIZE), "");
    put(&mut app, at_limit(2, LimitKind::Week, DAY));
    put(&mut app, at_limit(3, LimitKind::FiveHours, HOUR));
    assert_eq!(said(&mut app, SIZE), reached("Sat 08:00"));
}

#[test]
fn a_task_of_another_project_says_it_too() {
    let mut app = managing(Scheme::Dark);
    app.here().usage = None;
    let shown = app.spaces.shown().number;
    let other = app.spaces.iter().map(|space| space.number);
    let other = other.into_iter().find(|number| *number != shown).unwrap();
    let tasks = vec![at_limit(1, LimitKind::FiveHours, HOUR * 3)];
    let snapshot = Response::Snapshot(Snapshot { seq: 9, tasks });
    app.daemon(other, Update::Message(snapshot));
    assert_eq!(said(&mut app, SIZE), reached("11:00"));
}

#[test]
fn only_a_later_answer_that_is_clear_takes_a_limit_back() {
    let numbers = "claude  79% 3h41m   49% 1d8h";
    let stopped = |share, answered_before: bool| {
        let mut app = board([share, 49]);
        let mut task = at_limit(1, LimitKind::FiveHours, HOUR * 3);
        if answered_before {
            task.stopped_at_limit.as_mut().unwrap().at = now();
        }
        put(&mut app, task);
        app
    };
    assert_eq!(said(&mut stopped(79, false), SIZE), numbers);
    assert_eq!(said(&mut stopped(79, true), SIZE), reached("11:00"));
    // The numbers can lag behind.
    assert_eq!(said(&mut stopped(80, false), SIZE), reached("11:00"));

    let mut paid = stopped(80, false);
    change_report(&mut paid, |report| report.credits = Some(true));
    assert!(said(&mut paid, SIZE).starts_with("claude  ! 80%"));
}

#[test]
fn a_report_says_a_limit_only_at_100_percent_if_no_credits_pay_and_it_has_an_end() {
    let numbers = "claude  ! 100% 3h41m   49% 1d8h";
    assert_eq!(said(&mut board([100, 49]), SIZE), reached("11:41"));
    assert!(said(&mut board([99, 49]), SIZE).starts_with("claude  ! 99%"));

    let mut paid = board([100, 49]);
    change_report(&mut paid, |report| report.credits = Some(true));
    assert_eq!(said(&mut paid, SIZE), numbers);

    let mut endless = board([100, 49]);
    change_report(&mut endless, |report| report.limits[0].resets_at = None);
    assert_eq!(said(&mut endless, SIZE), "claude  ! 100%   49% 1d8h");

    let mut over = board([100, 49]);
    change_report(&mut over, |report| report.limits[0].resets_at = Some(now()));
    assert_eq!(said(&mut over, SIZE), "claude  49% 1d8h");

    let mut of_a_model = board([5, 49]);
    change_report(&mut of_a_model, |report| report.limits[2].percent = 100);
    assert_eq!(said(&mut of_a_model, SIZE), "claude  5% 3h41m   49% 1d8h");
}

#[test]
fn a_failure_keeps_the_numbers_on_the_board_and_the_dialog_says_both() {
    let mut app = board([5, 49]);
    let before = said(&mut app, SIZE);
    app.here().usage = Some(failed_after(MINUTE * 12, [5, 49]));

    assert_eq!(said(&mut app, SIZE), before);
    app.shows_usage = Some(MachineId::FIRST);
    for size in [SIZE, (80, 24)] {
        let terminal = render_at(&mut app, now() + MINUTE, size);
        let shown = text(terminal.backend().buffer());
        for line in [
            "Claude Code                                     Updated 13m ago",
            "  Week             ▓▓▓▓▓▓▓░░░░░░░    49%  Sat 16:00",
            "  Credits          Off",
            " Last try failed 1m ago ",
            " Claude Code did not answer within 120s. ",
            " r Ask again   esc Close",
        ] {
            assert!(shown.contains(line), "{line}\n{shown}");
        }
        assert!(!shown.to_lowercase().contains("unavailable"), "{shown}");
    }
    app.here().usage.as_mut().unwrap()[0].asking = true;
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains(" Updated 12m ago, asking… "), "{shown}");
    assert!(shown.contains("Last try failed"), "{shown}");
}

#[test]
fn numbers_that_are_too_old_are_gone() {
    for (usage, why) in [
        (
            failed_after(Duration::ZERO, [5, 49]),
            "did not answer within 120s.",
        ),
        (usage([5, 49]), "The last numbers are too old to be true."),
    ] {
        let mut app = board([5, 49]);
        app.here().usage = Some(usage);
        let mut at = |after, shows_usage: bool| {
            app.shows_usage = shows_usage.then_some(MachineId::FIRST);
            text(render_at(&mut app, now() + after, SIZE).backend().buffer())
        };
        let shown = at(MINUTE * 29, false);
        assert!(shown.ends_with("claude  5% 3h12m   49% 1d7h"), "{shown}");
        let shown = at(MINUTE * 29, true);
        assert!(shown.contains(" 49%"), "{shown}");
        assert!(!shown.contains("too old"), "{shown}");
        let shown = at(MINUTE * 30, false);
        assert!(shown.ends_with("claude  -"), "{shown}");
        let shown = at(MINUTE * 30, true);
        assert!(shown.contains(why) && !shown.contains('%'), "{shown}");
    }
}

#[test]
fn the_time_goes_on_without_an_answer_and_a_share_from_before_the_reset_is_gone() {
    let mut app = board([5, 49]);
    let mut at = |after| {
        // Claude Code has just told the same again.
        let answer = app.here().usage.as_mut().unwrap()[0]
            .answer
            .as_mut()
            .unwrap();
        answer.at = now() + after;
        let terminal = render_at(&mut app, now() + after, SIZE);
        let board = text(terminal.backend().buffer());
        app.shows_usage = Some(MachineId::FIRST);
        let terminal = render_at(&mut app, now() + after, SIZE);
        app.shows_usage = None;
        (board, text(terminal.backend().buffer()))
    };
    let reset = HOUR * 3 + MINUTE * 41;

    let (board, _) = at(HOUR * 3 + MINUTE * 40);
    assert!(board.contains("claude  5% 1m   49% 1d4h"), "{board}");
    let (board, dialog) = at(reset);
    assert!(board.contains("claude  49% 1d4h"), "{board}");
    assert!(
        !board.contains(" 5%") && !dialog.contains(" 5%"),
        "{dialog}"
    );
    assert!(dialog.contains("5 hours          Has reset"), "{dialog}");
    let (board, dialog) = at(DAY * 2);
    assert!(!board.contains('%') && !dialog.contains('%'), "{dialog}");
    assert!(board.ends_with("claude  -"), "{board}");
}

#[test]
fn a_message_is_above_the_usage_and_a_field_takes_its_place() {
    let mut app = board([5, 49]);
    let message = "A message that is long enough to be above the usage, too. ".repeat(2);
    let message = message.trim().get(..107).unwrap().trim();
    let [last, above] = rows(&mut app, SIZE);
    assert!(last.ends_with("claude  5% 3h41m   49% 1d8h"), "{last}");
    assert_eq!(above, "");
    for bottom in [
        Bottom::Message(message.to_owned()),
        Bottom::done(message),
        Bottom::Wrong(message.to_owned()),
    ] {
        app.bottom = bottom;
        assert_eq!(rows(&mut app, SIZE), [last.clone(), message.to_owned()]);
    }
    press_keys(&mut app, "q");
    let [usage, question] = rows(&mut app, SIZE);
    assert!(question.ends_with("keep running."), "{question}");
    assert_eq!(usage, last);

    for key in ["/", ":"] {
        press_keys(&mut app, key);
        assert_eq!(rows(&mut app, SIZE), [key, ""]);
        assert_eq!(app.hits.button(KeyCode::Char('u')), None);
        app.event(Event::Key(KeyCode::Esc.into()));
    }
}

#[test]
fn a_window_of_any_height_can_show_the_dialog() {
    for rows in 1..=12 {
        let mut app = board([5, 85]);
        press_keys(&mut app, "u");
        render(&mut app, 80, rows);
        assert!(app.shows_usage.is_some());
    }
    for columns in 1..=20 {
        let mut app = board([5, 85]);
        app.here().accounts = with_work(work());
        press_keys(&mut app, "u");
        render(&mut app, columns, 34);
        assert!(app.shows_usage.is_some());
    }
}

#[test]
fn the_dialog_has_every_row_of_the_report_and_its_age() {
    let mut app = board([5, 85]);
    press_keys(&mut app, "u");
    let shown = text(
        &render_at(&mut app, now() + MINUTE * 2, SIZE)
            .backend()
            .buffer()
            .clone(),
    );
    let expected = [
        "Claude Code                                      Updated 2m ago",
        "  5 hours          ▓░░░░░░░░░░░░░     5%  11:41",
        "  Week             ▓▓▓▓▓▓▓▓▓▓▓▓░░  ! 85%  Sat 16:00",
        "  Week (Fable)     ░░░░░░░░░░░░░░     0%  Sat 16:00",
        "  Credits          Off",
        " r Ask again   esc Close",
    ];
    for line in expected {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    app.here().usage.as_mut().unwrap()[0].asking = true;
    assert!(screen(&mut app, SIZE).contains(", asking…"));
}

#[test]
fn a_key_and_a_click_open_it_and_each_way_out_leaves_the_board_as_it_was() {
    for opens in ["key", "click", "click on the hyphen"] {
        for way in ["esc", "q", "u", "cross", "outside"] {
            let mut app = board([5, 49]);
            if opens == "click on the hyphen" {
                app.here().usage = Some(first_try());
            }
            let before = render(&mut app, SIZE.0, SIZE.1);
            if opens == "key" {
                press_keys(&mut app, "u");
            } else {
                click(&mut app, (SIZE.0 - 2, SIZE.1 - 1));
            }
            assert!(app.shows_usage.is_some(), "{opens}");
            render(&mut app, SIZE.0, SIZE.1);
            let (frame, cross) = app.hits.window();
            click(&mut app, (frame.x + 1, frame.y + 1));
            assert!(app.shows_usage.is_some(), "a click inside does nothing");
            match way {
                "esc" => app.event(Event::Key(KeyCode::Esc.into())),
                "cross" => click(&mut app, (cross.x + 1, cross.y)),
                "outside" => click(&mut app, (frame.x - 1, frame.y)),
                key => press_keys(&mut app, key),
            }
            assert!(app.shows_usage.is_none(), "{way}");
            app.pointer = None;
            assert_eq!(render(&mut app, SIZE.0, SIZE.1), before, "{way}");
        }
    }
}

/// Everything that is open over the board, with its name.
fn windows(size: (u16, u16)) -> Vec<(&'static str, App)> {
    let (overview, results) = several_signals();
    let mut details = app(Scheme::Dark, vec![overview]);
    render(&mut details, size.0, size.1);
    open(&mut details, results, &named);
    let mut closed = app(Scheme::Dark, like_the_design_with_pull_requests());
    press_keys(&mut closed, "v");
    vec![
        ("a task", details),
        (
            "a conversation",
            talking_like_the_design(Scheme::Dark, size),
        ),
        ("a lead", lead_like_the_design(Scheme::Dark, size)),
        ("the closed tasks", closed),
    ]
}

#[test]
fn it_stays_readable_below_what_is_open_over_the_board() {
    for (size, said) in [
        ((120, 34), "claude  5% 3h41m   49% 1d8h"),
        ((80, 24), "claude  49% 1d8h"),
    ] {
        let mut alone = board([5, 49]);
        let plain = render(&mut alone, size.0, size.1);
        let at = place(&alone);
        let written = |shown: &Buffer| -> Vec<_> {
            let cells = at.positions().map(|position| &shown[position]);
            cells
                .filter(|cell| cell.symbol() != " ")
                .map(|cell| (cell.symbol().to_owned(), cell.fg))
                .collect()
        };
        for (name, mut app) in windows(size) {
            app.here().usage = Some(usage([5, 49]));
            let shown = render(&mut app, size.0, size.1);
            assert_eq!(written(&shown), written(&plain), "{name}: it is not faded");
            let shown = text(&shown);
            assert_eq!(shown.matches(said).count(), 1, "{name}: {shown}");

            // What is said is in the window, so it does not take its place.
            app.bottom = Bottom::Message("Something was said.".to_owned());
            assert_eq!(written(&render(&mut app, size.0, size.1)), written(&plain));

            click(&mut app, (at.x, at.y));
            assert!(app.shows_usage.is_some(), "{name}");
            press_keys(&mut app, "q");
            assert!(app.shows_usage.is_none(), "{name}");
            assert_eq!(text(&render(&mut app, size.0, size.1)), shown, "{name}");
        }
    }
}

#[test]
fn it_opens_beside_the_list_of_projects_also_while_that_has_the_keys() {
    let size = (118, 34);
    for keys in ["", "\u{10}"] {
        let mut app = managing(Scheme::Dark);
        app.here().usage = Some(usage([5, 49]));
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        let shown = row(&mut app, size);
        assert!(shown.ends_with("claude  5% 3h41m   49% 1d8h"), "{shown}");
        click(&mut app, (size.0 - 5, size.1 - 1));
        assert!(app.shows_usage.is_some(), "{keys}");
    }
}

#[test]
fn it_takes_the_place_of_the_keys_that_choose_a_project_which_space_lists() {
    for (size, shares) in [(SIZE, "5% 3h41m   49% 1d8h"), ((80, 24), "49% 1d8h")] {
        let mut app = managing(Scheme::Dark);
        app.here().usage = Some(usage([5, 49]));
        render(&mut app, size.0, size.1);
        press_keys(&mut app, "\u{10}");
        let shown = row(&mut app, size);
        assert!(shown.starts_with("enter Board   i Lead   n Add"), "{shown}");
        assert!(shown.ends_with(&format!("  claude  {shares}")), "{shown}");
        assert!(!shown.to_lowercase().contains("choose"), "{shown}");
        press_keys(&mut app, " ");
        let listed = screen(&mut app, size);
        assert!(listed.contains("Choose a project"), "{listed}");
        // In 80 columns, the button of this key has no room.
        assert!(listed.contains("Back to the project"), "{listed}");
    }
}

#[test]
fn r_asks_again_and_no_other_key_reaches_the_board() {
    let mut app = board([5, 49]);
    press_keys(&mut app, "u");
    app.event(Event::Key(KeyCode::Char('r').into()));
    assert!(matches!(
        &app.asks[..],
        [Ask {
            want: Want::Daemon(_, request),
            ..
        }] if **request == Request::RefreshUsage
    ));
    app.asks.clear();
    for key in (' '..='~').filter(|key| !matches!(key, 'q' | 'r' | 'u')) {
        app.event(Event::Key(KeyCode::Char(key).into()));
    }
    assert!(app.shows_usage.is_some() && app.asks.is_empty() && app.bottom == Bottom::Keys);
}
