//! What a click on each cell of the screens does, and what the wheel does over it, as
//! maps next to the golden files of the screens. A map has one symbol for each cell,
//! and below it what each symbol stands for. The golden files of the screens cannot
//! show which of two places that cover each other gets the click.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use nook_protocol::protocol::Request;
use nook_protocol::pull_request::ReviewVerdict;
use nook_protocol::task::{Task, TaskState};
use nook_test_support::assert_golden;

use crate::app::{App, Link};
use crate::asker::{Ask, Then, Want};
use crate::fixtures::*;
use crate::parts::control;
use crate::project_group::Entry;
use crate::theme::{Depth, Scheme, Theme};

use ratatui::buffer::Cell;
use ratatui::crossterm::event::{Event, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;

/// A narrow list, the list, and the columns with the list of projects beside them.
const SIZES: [(u16, u16); 3] = [(60, 24), (80, 24), (120, 34)];

/// For what is the same in every width.
const NARROW: [(u16, u16); 1] = [SIZES[0]];

/// For what is the same with and without the list of projects over the board.
const NARROW_AND_WIDE: [(u16, u16); 2] = [SIZES[0], SIZES[2]];

/// One symbol for each different thing that the mouse does, or for each look in the golden
/// files of the screens. `.` is for nothing.
pub(crate) const SYMBOLS: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\
                       !#$%&*+=?@^~<>()[]{}/|αβγδεζηθικλμνξοπρστυφχψωΓΔΘΛΞΠΣΦΨΩ";

/// The name of a request, without what is in it.
fn name_of(ask: &Ask) -> &'static str {
    match (&ask.then, &ask.want) {
        (Then::Agents { .. }, _) => "Agents",
        (Then::Plan { .. }, Want::Daemon(_, request)) => match **request {
            Request::PlanMerge { .. } => "MergePlan",
            Request::PlanFix { .. } => "FixPlan",
            Request::ShowTask { .. } => "Task",
            Request::DraftIssue { .. } => "IssueDraft",
            _ => "Plan",
        },
        (Then::Plan { .. }, _) => "Plan",
        (Then::Issues { .. }, _) => "Issues",
        (Then::Repositories { .. }, _) => "Repositories",
        (Then::Done { .. }, _) => "Do",
        (Then::Project { .. }, _) => "Project",
        (Then::Started { .. }, _) => "Talk",
        (Then::Finished { .. }, _) => "Finish",
        (Then::Changes { .. }, _) => "Changes",
        (Then::Lead(_), _) => "Lead",
        (Then::Sync(_), _) => "Sync",
        (Then::Tried, Want::Open(_)) => "Open",
        (Then::Tried, Want::Daemon(_, request)) if matches!(**request, Request::UseAccount(_)) => {
            "UseAccount"
        }
        (Then::Tried, _) => "RefreshUsage",
    }
}

/// The same of an app with a dialog about a task or a project, and what the dialog shows,
/// because what is chosen in it is seen nowhere else.
fn state_with_dialog(app: &mut App, size: (u16, u16)) -> Vec<String> {
    let mut all = state_of(app, size);
    if app.has_dialog() {
        let terminal = render_at(app, now(), size);
        all.push(format!("cursor {}", terminal.backend().cursor_position()));
        let buffer = terminal.backend().buffer();
        for (row, y) in text(buffer).lines().zip(0..) {
            // Without colors, what is chosen is bold or reversed.
            let cells = (0..size.0).map(|x| &buffer[(x, y)]);
            let stands_out = Modifier::BOLD | Modifier::REVERSED;
            let chosen = cells.filter(|cell| cell.modifier.intersects(stands_out));
            let chosen: String = chosen.map(Cell::symbol).collect();
            all.push(format!("row {y} {} [{}]", row.trim(), chosen.trim()));
        }
    }
    all
}

/// What the dialog about the issues that wait for a person shows.
fn reads_issues(app: &mut App) -> String {
    let Some(dialog) = &mut app.agree else {
        return "closed".to_owned();
    };
    let Some(open) = &mut dialog.open else {
        return format!("list at {}", dialog.at);
    };
    let row = open.pager.view(30, 5, None).first().map(|row| row.line);
    format!("#{} from {row:?}", open.issue)
}

/// `said` without the machines of its projects and groups, because all are on the only one.
fn without_machine(said: &str) -> String {
    let mut said = said.to_owned();
    for begins in [
        "ProjectKey { machine: MachineId(0), name: ",
        "MachineGroup { machine: MachineId(0), id: ",
    ] {
        while let Some((before, after)) = said.split_once(begins) {
            said = before.to_owned() + &after.replacen(" }", "", 1);
        }
    }
    said
}

/// What the user can see or notice of the state of `app`, one line for each part.
fn state_of(app: &mut App, _: (u16, u16)) -> Vec<String> {
    let mut all = vec![
        without_machine(&format!("bottom {:?}", app.bottom)),
        match app.spaces.shown_entry() {
            Entry::Project(project) => format!("board {}", project.name),
            Entry::Group(id) => {
                format!("board of {}, in {}", id.id, app.spaces.shown().project.name)
            }
        },
        format!("chosen {:?}", app.spaces.shown().selected),
        format!("folded {:?}", app.spaces.folded(MachineId::FIRST)),
        format!("projects have keys: {}", app.list_has_keys()),
        format!("menu {:?}", app.menu_place()),
        format!("help {:?}", app.help),
        format!("usage {}", app.shows_usage.is_some()),
        format!("issues that wait {}", reads_issues(app)),
        format!("form {:?}", app.form.as_ref().map(|form| form.purpose)),
        format!("project form {}", app.project_form.is_some()),
        format!("new project {}", app.new_project.is_some()),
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

/// What is new in the state `after`. Of the rows of a dialog the first two are enough.
fn change(before: &[String], after: Vec<String>) -> String {
    let mut rows = 0;
    let new = after.into_iter().filter(|it| {
        rows += usize::from(it.starts_with("row ") && !before.contains(it));
        !before.contains(it) && (rows <= 2 || !it.starts_with("row "))
    });
    new.collect::<Vec<_>>().join("; ")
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
    map_of(name, &SIZES, state_of, make);
}

/// The same for these `sizes`, with the `state` that a click can change.
fn map_of(
    name: &str,
    sizes: &[(u16, u16)],
    state: fn(&mut App, (u16, u16)) -> Vec<String>,
    make: impl Fn((u16, u16)) -> App,
) {
    for &size in sizes {
        // Every click gets a copy of this one: to make it takes a hundred times as long.
        let mut shown = make(size);
        shown.clipboard.copies = true;
        render(&mut shown, size.0, size.1);
        shown.to_session.clear();
        let before = state(&mut shown.clone(), size);
        let areas = areas(&shown);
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
                        let mut app = shown.clone();
                        mouse(&mut app, kind, (x, y));
                        change(&before, state(&mut app, size))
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
    app.here().usage = Some(usage([5, 85]));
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
        Task {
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
    // It is said in the second row, which is empty above the columns of a wide board.
    map_of("board-lost", &NARROW, state_of, lost(board));
    map_of("board-empty", &NARROW_AND_WIDE, state_of, |_| {
        app(Scheme::Plain, vec![])
    });
}

#[test]
fn a_click_on_a_long_board_is_not_for_what_is_scrolled_away() {
    map_of(
        "board-many",
        &NARROW_AND_WIDE,
        state_of,
        after(many, "jjjjjjjjj"),
    );
}

#[test]
fn a_click_beside_the_list_of_projects_gives_the_board_the_keys() {
    map(
        "projects",
        after(|_| four_projects(Scheme::Plain), "\u{10}"),
    );
}

#[test]
fn a_click_on_a_group_is_for_its_board_its_mark_or_the_card_that_is_drawn_there() {
    map_of("group-board", &[(80, 24)], state_of, |size| {
        shop_board(Scheme::Plain, size)
    });
    let list = |size| after(|size| shop_board(Scheme::Plain, size), "\u{10}")(size);
    map_of("group-list", &[(80, 24), (120, 34)], state_of, list);
}

#[test]
fn a_click_in_a_dialog_about_a_group_is_for_the_row_that_is_drawn_there() {
    for wanted in ["group-new", "group-new-task", "group-new-task-issues"] {
        map_of(wanted, &[(60, 24)], state_with_dialog, |size| {
            let mut screens = group_screens(Scheme::Plain, size).into_iter();
            screens.find(|(name, _)| *name == wanted).unwrap().1
        });
    }
}

#[test]
fn a_click_in_the_details_is_for_the_part_that_is_drawn_there() {
    map("details", details);
    map("details-text", after(details, "lG"));
    map("details-relations", |_| related_details(Scheme::Plain, 3));
}

#[test]
fn a_click_on_what_to_look_at_next_or_on_what_then_is_for_what_is_drawn_there() {
    // With 25 rows, what goes on is in the last one.
    let sizes = [(80, 24), (120, 25), (120, 34)];
    map_of("details-look-at", &sizes, state_of, |_| {
        six_reasons(Scheme::Plain)
    });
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
    map_of("talk", &NARROW_AND_WIDE, state_of, talk);
    map("talk-changes", changes);
}

#[test]
fn a_click_in_the_terminal_of_an_agent_that_asks_for_the_mouse_is_for_the_agent() {
    map_of("talk-mouse", &NARROW_AND_WIDE, state_of, |size| {
        let mut app = board(size);
        let talks = Task {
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
    map_of(
        "closed",
        &NARROW_AND_WIDE,
        state_of,
        after(many, "vjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjjkkk"),
    );
}

#[test]
fn a_click_in_the_conversation_with_a_lead_is_for_the_lead_or_the_window() {
    let state = |app: &mut App, size: (u16, u16)| {
        let mut all = state_of(app, size);
        all.push(match &app.lead {
            None => "no lead".to_owned(),
            Some(lead) => {
                let above = lead.parser.screen().scrollback();
                format!("lead {:?}, scrolled {above}", lead.phase)
            }
        });
        all
    };
    let of = |wanted: &'static str| {
        move |size| {
            let mut screens = lead_screens(Scheme::Plain, size).into_iter();
            screens.find(|(name, _)| *name == wanted).unwrap().1
        }
    };
    for wanted in ["lead", "lead-beside", "lead-ended"] {
        map_of(wanted, &NARROW, state, of(wanted));
    }
    // Only a name in the last row answers, and every other click takes the question back.
    map_of("lead-who", &NARROW_AND_WIDE, state, of("lead-who"));
}

#[test]
fn a_click_is_never_for_what_is_behind_the_menu_the_help_or_the_usage() {
    map("menu-over-board", after(board, " "));
    map_of("usage-over-board", &NARROW, state_of, after(board, "u"));
    map_of(
        "help-over-details",
        &NARROW_AND_WIDE,
        state_of,
        after(details, "?"),
    );
}

#[test]
fn a_click_on_an_account_is_for_its_row() {
    let with_accounts = |size| {
        let mut app = board(size);
        (app.here().usage, app.here().accounts) = (Some(usage_with_work()), with_work(work()));
        app
    };
    let state = |app: &mut App, size: (u16, u16)| {
        let mut all = state_of(app, size);
        let is_asked = app.account_dialog.question.is_some();
        all.push(format!("row {:?}", app.account_choice()));
        all.push(format!("asks about an account: {is_asked}"));
        all
    };
    let over_board = after(with_accounts, "u");
    map_of("accounts-over-board", &SIZES, state, over_board);
    let removing = after(with_accounts, "uD");
    map_of("accounts-remove-over-board", &NARROW, state, removing);
}

#[test]
fn a_click_is_never_for_what_is_behind_a_question() {
    map_of(
        "approve-over-details",
        &NARROW_AND_WIDE,
        state_of,
        after(details, "a"),
    );
}

#[test]
fn a_click_on_the_line_about_the_issues_is_for_what_is_drawn_there() {
    map_of("sync-board", &NARROW_AND_WIDE, state_of, |size| {
        synced(Scheme::Plain, size)
    });
}

#[test]
fn a_click_in_the_list_of_issues_that_wait_is_for_what_is_drawn_there() {
    map_of("sync-list", &NARROW, state_of, |size| {
        sync_list(Scheme::Plain, size)
    });
}

#[test]
fn a_click_in_the_text_of_an_issue_that_waits_is_for_what_is_drawn_there() {
    map_of("sync-text", &NARROW, state_of, |size| {
        sync_text(Scheme::Plain, size)
    });
}

#[test]
fn a_click_in_the_dialog_about_a_new_project_is_for_the_kind_or_the_button_that_is_drawn_there() {
    let sizes = [(60, 24)];
    map_of("new-project-file", &sizes, state_with_dialog, |_| {
        choosing(Scheme::Plain, &["rust"])
    });
}

#[test]
fn a_click_in_a_dialog_is_for_the_row_the_choice_or_the_link_that_is_drawn_there() {
    // The others have nothing else that can be clicked.
    let have_places = [
        "reject-text",
        "resume",
        "resume-asking",
        "resume-gone",
        "resume-refused",
        "retry",
        "fix",
        "fix-text",
        "new-task-text",
        "new-task-issues",
        "new-task-from-issue",
        "new-task-after",
        "change",
        "change-given-up",
        "pull-request",
        "pull-request-push",
        "merge",
        "issue",
        "add-project-path",
        "rename-project",
        "remove-project",
    ];
    for (name, make) in dialogs() {
        if have_places.contains(&name) {
            let make = |size| {
                let mut app = make(size);
                app.theme = Theme::new(Scheme::Plain, Depth::Exact);
                app
            };
            let name = format!("dialog-{name}");
            map_of(&name, &[(60, 24)], state_with_dialog, make);
        }
    }
}
