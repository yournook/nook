use nook_core::project::lead_may::{FromIssues, LeadMay};
use nook_core::protocol::{Lead, LeadMark, LeadState, Response};
use ratatui::crossterm::event::KeyCode;
use ratatui::style::Color;

use super::{reads, task_row};
use crate::app::App;
use crate::fixtures::*;
use crate::lead_talk::Asked;
use crate::parts::control;
use crate::session::What;
use crate::text::width;
use crate::theme::{Hue, Scheme};

const NARROW: (u16, u16) = (80, 24);

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn as_many_names_are_read_as_there_is_room_for_and_the_rest_are_counted() {
    let all = names(&["app", "api", "website"]);
    for (room, expected) in [
        (80, "reads app, api, website"),
        (23, "reads app, api, website"),
        (22, "reads app, api +1 more"),
        (21, "reads app +2 more"),
        (17, "reads app +2 more"),
        (16, "reads a… +2 more"),
    ] {
        assert_eq!(reads(&all, room), expected, "{room}");
    }
    assert_eq!(reads(&names(&["app"]), 9), "reads app");
    assert_eq!(reads(&names(&["website"]), 10), "reads web…");
    assert_eq!(reads(&[], 80), "");
}

#[test]
fn the_row_of_a_task_never_loses_its_number_or_its_state() {
    let task = made(24, "app", "Check the coupon only once, in api");
    let whole = "+ task 24 for app · Check the coupon only once, in api · queued";
    assert_eq!(task_row(&task, 0, 80), whole);
    assert_eq!(task_row(&task, 0, width(whole)), whole);
    let row = task_row(&task, 0, 40);
    assert_eq!(row, "+ task 24 for app · Check the … · queued");
    let row = task_row(&task, 2, 80);
    assert_eq!(row, format!("{whole} · +2 before"));

    let task = made(
        24,
        "a project with a very long name",
        "検索結果の並べ替え\u{1b}[31m",
    );
    let row = task_row(&task, 1, 60);
    assert!(width(&row) <= 60 && !row.contains('\u{1b}'), "{row}");
    assert!(row.starts_with("+ task 24 for a project with"), "{row}");
    assert!(row.ends_with("queued · +1 before"), "{row}");
}

/// The conversation with the lead of a group with a long name that reads several projects.
fn long(size: (u16, u16)) -> App {
    let mut app = grouped(Scheme::Plain);
    let group = "検索結果\u{1b}と a group with a name that is much too long for a frame of 80";
    tell_groups(&mut app, &[("shop", "shop", &["app", "api"])]);
    app.lead = None;
    let labels = [
        "a project with a very long name",
        "検索結果の並べ替え\u{7}",
        "a third one with a long name too",
        "docs",
    ];
    talk_to_lead(
        &mut app,
        of_group("shop"),
        size,
        (lead_of_projects(&labels), "ready"),
    );
    app.lead.as_mut().unwrap().label = group.to_owned();
    app
}

#[test]
fn long_names_leave_the_buttons_and_what_the_lead_does_not_do_in_view() {
    for size in [NARROW, (120, 34)] {
        let mut app = long(size);
        mark(&mut app, &[(of_group("shop"), LeadState::Asking)]);
        let screen = screen(&mut app, size);
        for wanted in [
            "◆  the lead of the group 検索結果",
            " ✕ ",
            " ? ",
            "reads a project with a very",
            "more",
            "changes nothing itself",
            "● asks you",
            "ctrl+g stop typing",
            "enter send",
            "“make it a task” and it is queued",
        ] {
            assert!(screen.contains(wanted), "{wanted}: {screen}");
        }
        assert!(!screen.chars().any(|char| char != '\n' && controls(char)));
    }
}

#[test]
fn a_lead_that_cannot_make_a_task_does_not_promise_one() {
    let mut app = grouped(Scheme::Plain);
    let lead = Lead {
        can_make_tasks: false,
        ..lead_of_projects(&["app", "api"])
    };
    talk_to_lead(&mut app, of_group("shop"), NARROW, (lead, "ready"));
    let screen = screen(&mut app, NARROW);
    assert!(screen.contains("cannot make a task now"), "{screen}");
    assert!(!screen.contains("make it a task"), "{screen}");
    assert!(screen.contains("other keys go to the lead"), "{screen}");
}

#[test]
fn a_project_whose_copy_cannot_be_read_is_not_said_to_be_read() {
    let mut app = grouped(Scheme::Plain);
    let mut lead = lead_of_projects(&["app", "api"]);
    lead.copies[1].commit = None;
    talk_to_lead(&mut app, of_group("shop"), NARROW, (lead, "ready"));
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("┃ reads app  "), "{shown}");
    press(&mut app, control('g'));
    press(&mut app, KeyCode::Char('d'));
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("It cannot read api now."), "{shown}");
}

/// The first row of the entry of the list that has `text` in it, up to the rule.
fn entry_with(app: &mut App, text: &str) -> String {
    let screen = screen(app, (120, 34));
    let mut rows = screen.lines().filter_map(|row| row.split_once('│'));
    let row = rows.find(|(row, _)| row.contains(text));
    row.unwrap_or_else(|| panic!("no {text}: {screen}"))
        .0
        .to_owned()
}

#[test]
fn the_marks_are_below_each_other_after_names_of_any_length() {
    let mut app = with_marks(Scheme::Plain);
    let label = |app: &mut App, project: &str, label: &str| {
        app.spaces.by_project_mut(&name(project)).unwrap().label = label.to_owned();
    };
    label(&mut app, "app", "an application with a long name");
    label(&mut app, "api", "検索結果の画面の全部");
    let rows = ["shop", "an app", "検索"].map(|text| entry_with(&mut app, text));
    for (row, mark) in rows.iter().zip([" ● ", " ◇ ", " ▸ "]) {
        assert!(row.ends_with(mark), "{row:?}");
        assert_eq!(width(row), 21, "{row:?}");
    }
    assert!(rows[1].contains("… ◇") && rows[2].contains('…'), "{rows:?}");

    // Without a mark, the name has the room.
    app.leads.clear();
    let rest = entry_with(&mut app, "an app");
    assert!(
        width(rest.trim_end()) > width(rows[1].split(" ◇").next().unwrap()),
        "{rest}"
    );
    // A project without an agent that can be the lead has none.
    let website = entry_with(&mut with_marks(Scheme::Plain), "website");
    assert!(website.trim_end().ends_with("website"), "{website}");
}

#[test]
fn the_marks_have_the_color_of_what_they_say_and_are_the_ones_that_the_daemon_told_last() {
    let mut app = with_marks(Scheme::Dark);
    let buffer = render(&mut app, 120, 34);
    let rows: Vec<String> = text(&buffer).lines().map(str::to_owned).collect();
    for (name, hue) in [
        ("shop ▾", Hue::Mauve),
        ("11 app", Hue::Dim),
        ("12 api", Hue::Blue),
    ] {
        let y = rows.iter().position(|row| row.contains(name)).unwrap();
        let cell = &buffer[(19, u16::try_from(y).unwrap())];
        assert_eq!(
            Some(cell.fg),
            app.theme.fg(hue).fg,
            "{name} {}",
            cell.symbol()
        );
    }

    let list = nook_core::protocol::ProjectList {
        projects: Vec::new(),
        groups: Vec::new(),
        leads: vec![LeadMark {
            of: of_project("api"),
            state: LeadState::Answered,
        }],
        place: nook_core::protocol::Place::Elsewhere,
        home: None,
    };
    app.projects_told(&list);
    assert_eq!(app.leads, list.leads);
}

#[test]
fn the_state_is_that_of_the_mark_in_its_color() {
    for (state, expected, hue) in [
        (LeadState::Waiting, "◇ waits for you", Hue::Dim),
        (LeadState::Answered, "● answered", Hue::Mauve),
        (LeadState::Asking, "● asks you", Hue::Mauve),
        (LeadState::Working, "▸ works", Hue::Blue),
    ] {
        let mut app = lead_like_the_design(Scheme::Dark, NARROW);
        mark(&mut app, &[(of_group("shop"), state)]);
        let buffer = render(&mut app, NARROW.0, NARROW.1);
        let row = text(&buffer).lines().nth(3).unwrap().to_owned();
        let row = row.trim_end_matches([' ', '┃']).to_owned();
        assert!(row.ends_with(expected), "{row}");
        let first = u16::try_from(width(&row) - width(expected)).unwrap();
        let color: Option<Color> = app.theme.fg(hue).fg;
        assert_eq!(Some(buffer[(first, 3)].fg), color, "{state:?}");
    }
    // Without a mark, nothing is claimed.
    let mut app = lead_like_the_design(Scheme::Dark, NARROW);
    mark(&mut app, &[]);
    let shown = screen(&mut app, NARROW);
    assert!(
        !shown.contains('◇') && shown.contains("+ task 24"),
        "{shown}"
    );
}

#[test]
fn what_there_is_to_know_is_in_view_beside_a_program_that_has_the_whole_screen() {
    let mut app = grouped(Scheme::Plain);
    let lead = Lead {
        said: vec!["A hook is not trusted.".to_owned()],
        ..lead_of_projects(&["app", "api"])
    };
    talk_to_lead(
        &mut app,
        of_group("shop"),
        NARROW,
        (lead.clone(), "\x1b[?1049h"),
    );
    let shown = screen(&mut app, NARROW);
    assert!(
        shown.contains("ctrl+g d 1 note  A hook is not trusted."),
        "{shown}"
    );
    press(&mut app, control('g'));
    let shown = screen(&mut app, NARROW);
    assert!(
        shown.contains(" d 1 note  A hook is not trusted."),
        "{shown}"
    );

    later(&mut app);
    let now = Lead {
        changes: vec![taken_away(1, "app", "src/lib.rs")],
        still_runs: Some("a process of it still runs".to_owned()),
        ..lead
    };
    answer_lead(&mut app, Asked::Show, Ok(Response::Lead(now)));
    let shown = screen(&mut app, NARROW);
    assert!(
        shown.contains("d 3 notes  a process of it still runs"),
        "{shown}"
    );
    // The notes have it all, so the row does not repeat it.
    press(&mut app, KeyCode::Char('d'));
    let shown = in_one_line(&screen(&mut app, NARROW));
    assert!(!shown.contains("3 notes"), "{shown}");
    for wanted in [
        "A hook is not trusted.",
        "a process of it still runs",
        "src/lib.rs",
    ] {
        assert!(shown.contains(wanted), "{wanted}: {shown}");
    }
}

#[test]
fn the_cursor_is_where_the_lead_has_it_while_the_user_types() {
    let cursor = |app: &mut App| {
        let mut terminal = render_at(app, now(), NARROW);
        terminal.get_cursor_position().unwrap()
    };
    let mut app = grouped(Scheme::Plain);
    let lead = lead_of_projects(&["app"]);
    talk_to_lead(&mut app, of_group("shop"), NARROW, (lead, "one\r\nready"));
    let area = app.hits.text(crate::select::Place::Agent).unwrap();
    let at = cursor(&mut app);
    assert_eq!((at.x, at.y), (area.x + 5, area.y + 1));
    let elsewhere = |app: &mut App| {
        let at = cursor(app);
        assert_ne!((at.x, at.y), (area.x + 5, area.y + 1));
    };
    print_lead(&mut app, "\x1b[?25l");
    elsewhere(&mut app);
    print_lead(&mut app, "\x1b[?25h");
    press(&mut app, control('g'));
    elsewhere(&mut app);
}

/// What does not fit is one of the two, and never a part of both.
#[test]
fn that_it_makes_tasks_is_said_only_beside_all_of_the_names() {
    let mut seen = [0, 0];
    for columns in 150..200 {
        let shown = screen(&mut long((columns, 34)), (columns, 34));
        let says = shown.contains("makes a task when you ask");
        assert!(!says || shown.contains("too, docs "), "{columns}: {shown}");
        seen[usize::from(says)] += 1;
    }
    assert!(!seen.contains(&0), "{seen:?}");
}

/// docs/terminal-ui/lead.md
#[test]
fn the_top_row_names_each_part_that_is_on_also_where_there_is_little_room() {
    let top = |may, can_make_tasks, columns| {
        let mut app = grouped(Scheme::Plain);
        let lead = Lead {
            may,
            can_make_tasks,
            ..lead_of_projects(&["app", "api"])
        };
        talk_to_lead(&mut app, of_group("shop"), (columns, 24), (lead, "ready"));
        screen(&mut app, (columns, 24))
    };
    let both = LeadMay {
        issues: FromIssues::Add,
        small_things: true,
    };
    let suggests = LeadMay {
        issues: FromIssues::Suggest,
        small_things: false,
    };
    for (may, can, columns, says) in [
        (
            both,
            true,
            80,
            "reads app, api    adds tasks from issues · deals with small things",
        ),
        (
            both,
            true,
            160,
            "changes nothing itself · adds tasks from issues · deals with small things",
        ),
        (suggests, true, 80, "suggests tasks from issues"),
        (
            suggests,
            false,
            160,
            "changes nothing itself · cannot make a task now",
        ),
        (
            LeadMay::default(),
            true,
            160,
            "changes nothing itself · makes a task when you ask",
        ),
    ] {
        let shown = top(may, can, columns);
        let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            words(&shown).contains(&words(says)),
            "{columns} {may:?}: {shown}"
        );
    }
}

#[test]
fn a_frame_without_a_body_says_how_the_lead_stands() {
    let mut app = grouped(Scheme::Plain);
    let lead = lead_of_projects(&["app"]);
    talk_to_lead(&mut app, of_group("shop"), NARROW, (lead, "ready"));
    tell_lead(&mut app, What::Message(Response::SessionEnded));
    for (rows, has_keys) in [(6, false), (7, true)] {
        let shown = screen(&mut app, (60, rows));
        let stands = shown.contains("its program has ended");
        assert_eq!(
            (stands, shown.contains("i start again")),
            (true, has_keys),
            "{rows}: {shown}"
        );
    }
}
