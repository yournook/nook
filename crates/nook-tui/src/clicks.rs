//! What a click on each cell of the screens does, and what the wheel does over it, as
//! maps next to the golden files of the screens. A map has one symbol for each cell,
//! and below it what each symbol stands for. The golden files of the screens cannot
//! show which of two places that cover each other gets the click.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use nook_core::pull_request::ReviewVerdict;
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;
use nook_test_support::assert_golden;
use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

use crate::app::{App, Link};
use crate::asker::Ask;
use crate::fixtures::*;
use crate::parts::control;
use crate::theme::Scheme;

/// A narrow list, the list, and the columns with the list of projects beside them.
const SIZES: [(u16, u16); 3] = [(60, 24), (80, 24), (120, 34)];

/// One symbol for each different thing that the mouse does. `.` is for nothing.
const SYMBOLS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\
                       !#$%&*+=?@^~<>()[]{}/|αβγδεζηθικλμνξοπρστυφχψωΓΔΘΛΞΠΣΦΨΩ";

/// The name of a request, without what is in it.
fn name_of(ask: &Ask) -> String {
    let ask = format!("{ask:?}");
    ask.split([' ', '(']).next().unwrap().to_owned()
}

/// What the user can see or notice of the state of `app`, one line for each part.
fn state_of(app: &mut App) -> Vec<String> {
    let mut all = vec![
        format!("bottom {:?}", app.bottom),
        format!("board {}", app.spaces.shown().project),
        format!("chosen {:?}", app.spaces.shown().selected),
        format!("projects have keys: {}", app.list_has_keys()),
        format!("menu {:?}", app.menu),
        format!("help {:?}", app.help),
        format!("usage {}", app.shows_usage),
        format!("number {:?}", app.number.as_ref().map(|open| &open.about)),
        format!("form {:?}", app.form.as_ref().map(|form| form.purpose)),
        format!("project form {}", app.project_form.is_some()),
        format!(
            "asks for {:?}",
            app.asks.iter().map(name_of).collect::<Vec<_>>()
        ),
        format!("leaves {}", app.leave),
    ];
    if app.closed.is_some() {
        all.push(format!("closed, chosen {:?}", app.chosen()));
    } else {
        all.push("not closed".to_owned());
    }
    if let Some(details) = &mut app.details {
        all.push(format!("details of {}", details.task));
        all.push(format!("pane {:?}", details.pane));
        all.push(format!("item {:?}", details.at()));
        let rows = details.pager().map(|pager| pager.view(30, 5, None));
        let row = rows.and_then(|rows| rows.first().map(|row| (row.line, row.from)));
        all.push(format!("text from {row:?}"));
    } else {
        all.push("no details".to_owned());
    }
    let layout = app.layout;
    if let Some(talk) = &mut app.talk {
        all.push(format!("talk with {}, {:?}", talk.task, talk.phase));
        all.push(format!("part {:?}", talk.part(layout)));
        all.push(format!("scrolled {}", talk.parser.screen().scrollback()));
        let rows = talk.changes.pager().map(|pager| pager.view(30, 5, None));
        let row = rows.and_then(|rows| rows.first().map(|row| (row.line, row.from)));
        all.push(format!("changes from {row:?}"));
    } else {
        all.push("no talk".to_owned());
    }
    let selects = app.selection.as_ref().map(|it| it.place);
    all.push(format!("selects {selects:?}"));
    all.push(format!("tells the session {}", app.to_session.len()));
    all
}

/// What `kind` at a cell changes in the `app`, if anything. `before` is its state.
fn change(app: &mut App, before: &[String], kind: MouseEventKind, at: (u16, u16)) -> String {
    app.event(Event::Mouse(MouseEvent {
        kind,
        column: at.0,
        row: at.1,
        modifiers: KeyModifiers::NONE,
    }));
    let after = state_of(app).into_iter();
    let new: Vec<String> = after.filter(|it| !before.contains(it)).collect();
    new.join("; ")
}

/// Every area that the last drawing noted for the mouse, whatever list it is in.
fn areas(app: &App) -> Vec<Rect> {
    let hits = format!("{:?}", app.hits);
    let areas = hits.split("Rect { ").skip(1).map(|area| {
        let numbers = area.split('}').next().unwrap().split(", ");
        let numbers = numbers.map(|it| it.split(": ").nth(1).unwrap().trim());
        let numbers: Vec<u16> = numbers.map(|it| it.parse().unwrap()).collect();
        Rect::new(numbers[0], numbers[1], numbers[2], numbers[3])
    });
    areas.collect()
}

/// Which of the `areas` the cell at (`x`, `y`) is in, and which it is beside, because a
/// text can be selected from there.
fn places(areas: &[Rect], x: u16, y: u16) -> Vec<bool> {
    let columns = [x.saturating_sub(1), x, x + 1];
    let is_in = |area: &Rect| columns.map(|x| area.contains(Position::new(x, y)));
    areas.iter().flat_map(is_in).collect()
}

/// Compares the map of the screen that `make` gives with the golden file `name`.
fn map(name: &str, make: impl Fn((u16, u16)) -> App) {
    for size in SIZES {
        let fresh = || {
            let mut app = make(size);
            app.clipboard.copies = true;
            render(&mut app, size.0, size.1);
            app.to_session.clear();
            app
        };
        let mut app = fresh();
        let before = state_of(&mut app);
        let areas = areas(&app);
        // What happens at a cell depends only on the areas that it is in, so one cell for
        // each set of areas is enough.
        let mut known: BTreeMap<Vec<bool>, char> = BTreeMap::new();
        let mut legend: Vec<[String; 2]> = Vec::new();
        let mut out = String::new();
        for y in 0..size.1 {
            for x in 0..size.0 {
                let symbol = known.entry(places(&areas, x, y)).or_insert_with(|| {
                    let click = MouseEventKind::Down(MouseButton::Left);
                    let done = [click, MouseEventKind::ScrollDown].map(|kind| {
                        let done = change(&mut app, &before, kind, (x, y));
                        if !done.is_empty() {
                            app = fresh();
                        }
                        done
                    });
                    if done.iter().all(String::is_empty) {
                        return '.';
                    }
                    let at = legend.iter().position(|other| *other == done);
                    let at = at.unwrap_or(legend.len());
                    if at == legend.len() {
                        legend.push(done);
                    }
                    SYMBOLS.chars().nth(at).expect("there is a symbol left")
                });
                out.push(*symbol);
            }
            out.push('\n');
        }
        for (symbol, [click, wheel]) in SYMBOLS.chars().zip(legend) {
            let _ = write!(out, "\n{symbol} click: {click}\n  wheel: {wheel}");
        }
        let (width, height) = size;
        let folder = env!("CARGO_MANIFEST_DIR");
        let file = format!("{folder}/tests/golden/clicks-{name}-{width}x{height}.txt");
        assert_golden(&file, &out);
    }
}

fn board(size: (u16, u16)) -> App {
    let (tasks, results) = like_the_design();
    let mut app = app(Scheme::Plain, tasks);
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(&mut app, size.0, size.1);
    give_results(&mut app, results);
    app.usage = Some(usage([5, 85]));
    app
}

/// The details of a task that needs review, with a text that is longer than the screen.
fn details(size: (u16, u16)) -> App {
    let mut app = board(size);
    let text = |_: &_| [numbered("line", 90), String::new()];
    open(&mut app, like_the_design().1, &text);
    app
}

/// The conversation of the pictures while the user types.
fn talk(size: (u16, u16)) -> App {
    talking_like_the_design(Scheme::Plain, size)
}

/// The same after `ctrl+g`, with the keys on the changes.
fn changes(size: (u16, u16)) -> App {
    let mut app = talk(size);
    app.event(Event::Key(control('g')));
    if size.0 < 100 {
        press_keys(&mut app, "d");
    }
    app
}

/// More tasks than rows in every group and in the list of the closed ones, each with a
/// pull request that its row names, where there is one.
fn many(size: (u16, u16)) -> App {
    let states = [
        TaskState::Failed,
        TaskState::Running,
        TaskState::Passed,
        TaskState::Queued,
        TaskState::Merged,
    ];
    let tasks = (1..=100).map(|id| {
        let state = states[usize::try_from(id % 5).unwrap()];
        let is_open = matches!(state, TaskState::Passed | TaskState::Merged);
        TaskOverview {
            pull_request: is_open.then(|| pull_request(id)),
            ..task(id, state, "because of the test", id * 97)
        }
    });
    let mut app = app(Scheme::Plain, tasks.collect());
    render(&mut app, size.0, size.1);
    app
}

/// `make`, and then `keys`.
fn after(make: impl Fn((u16, u16)) -> App, keys: &str) -> impl Fn((u16, u16)) -> App {
    move |size| {
        let mut app = make(size);
        // What was not shown cannot be confirmed.
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    }
}

/// The connection to the daemon is lost, which is said in the second row.
fn lost(make: impl Fn((u16, u16)) -> App) -> impl Fn((u16, u16)) -> App {
    move |size| {
        let mut app = make(size);
        app.spaces.shown_mut().link = Link::Lost("it is gone".to_owned());
        app
    }
}

#[test]
fn a_click_on_the_board_is_for_what_is_drawn_there() {
    map("board", board);
    map("board-lost", lost(board));
    map("board-empty", |_| app(Scheme::Plain, vec![]));
}

#[test]
fn a_click_on_a_long_board_is_not_for_what_is_scrolled_away() {
    map("board-many", after(many, "jjjjjjjjj"));
}

#[test]
fn a_click_beside_the_list_of_projects_gives_the_board_the_keys() {
    map("projects", after(|_| four_projects(Scheme::Plain), "w"));
}

#[test]
fn a_click_in_the_details_is_for_the_part_that_is_drawn_there() {
    map("details", details);
    map("details-text", after(details, "lG"));
}

#[test]
fn a_click_in_the_details_of_a_pull_request_is_for_what_is_drawn_there() {
    let status = with_review(github(), "mika", ReviewVerdict::Approved, false);
    map("details-pull-request", |size| {
        review_details(Scheme::Plain, size, status.clone())
    });
}

#[test]
fn a_click_in_a_conversation_is_for_the_agent_the_changes_or_the_window() {
    map("talk", talk);
    map("talk-changes", changes);
}

#[test]
fn a_click_in_the_terminal_of_an_agent_that_asks_for_the_mouse_is_for_the_agent() {
    map("talk-mouse", |size| {
        let mut app = board(size);
        let talks = TaskOverview {
            interactive: true,
            ..task(20, TaskState::Running, "setup finished", 480)
        };
        put(&mut app, talks);
        talk_to(&mut app, 20, size, b"\x1b[?1000hhello");
        app
    });
}

#[test]
fn a_click_in_the_closed_tasks_is_for_the_row_that_is_drawn_there() {
    map(
        "closed",
        after(many, "vjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjkkk"),
    );
}

#[test]
fn a_click_is_never_for_what_is_behind_the_menu_the_help_or_the_usage() {
    map("menu-over-board", after(board, " "));
    map("usage-over-board", after(board, "u"));
    map("help-over-details", after(details, "?"));
}

#[test]
fn a_click_is_never_for_what_is_behind_a_question_or_a_number() {
    map("approve-over-details", after(details, "a"));
    map("number-over-talk", after(changes, "P"));
    map("number-over-approve", |size| {
        let mut app = after(details, "a")(size);
        app.show_current_number();
        app
    });
}
