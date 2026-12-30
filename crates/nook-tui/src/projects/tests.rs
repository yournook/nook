use crate::fixtures::answers::Asked;
use std::time::UNIX_EPOCH;

use nook_core::event::{Event, RecordedEvent, StateChanged};
use nook_core::protocol::{Request, Response, Snapshot};
use nook_core::pull_request::PullRequestCheckOutcome;
use nook_core::task::{Task, TaskState};
use ratatui::crossterm::event::{Event as Input, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};
use ratatui::style::Modifier;

use crate::action::Action;
use crate::app::{App, Bottom, Group, Update};
use crate::asker::{Ask, Want};

use crate::fixtures::*;
use crate::keys::{letter, pressed};
use crate::parts::control;
use crate::project_group::Entry;
use crate::theme::Scheme;
use crate::ui::Does;

use TaskState::{Failed, NeedsReview, Passed, Running};

const API: u64 = 1;
const WEB: u64 = 2;

fn tasks(states: &[(u64, TaskState)]) -> Vec<Task> {
    let make = |&(number, state)| task(number, state, "why", 60);
    states.iter().map(make).collect()
}

/// `api` and `web`, with `api` shown, on a screen with room for the list beside
/// the board.
fn two(scheme: Scheme) -> App {
    let api = tasks(&[(1, NeedsReview), (2, Running), (3, Passed)]);
    let web = tasks(&[(1, Running), (2, Passed)]);
    let mut app = projects_app(scheme, &[("api", "api", api), ("web", "web", web)]);
    render(&mut app, 132, 40);
    app
}

fn shown(app: &App) -> &str {
    app.spaces.shown().project.as_str()
}

/// What a click on the row of `project` does.
fn shows(project: &str) -> Does {
    Does::Show(Entry::Project(name(project)))
}

fn is_marked(app: &App, project: &str) -> bool {
    let space = app.spaces.by_project(&name(project)).unwrap();
    space.is_marked
}

/// A task of `number`'s project goes to `to`.
fn becomes(app: &mut App, number: u64, task: u64, to: TaskState) {
    let event = Event::StateChanged(StateChanged {
        from: Running,
        to,
        reason: "changed".to_owned(),
        decision: None,
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        rule: None,
        limit_step: None,
        run_end: None,
        stopped_by: None,
        branch_unread: false,
    });
    let recorded = RecordedEvent {
        seq: 2,
        task: id(task),
        recorded_at: UNIX_EPOCH,
        event,
    };
    let message = Response::Event(Box::new(recorded));
    app.daemon(number, Update::Message(message));
}

/// The first row of the screen that has `needle`, which must be there.
#[track_caller]
fn row_with(app: &mut App, size: (u16, u16), needle: &str) -> String {
    let screen = text(&render(app, size.0, size.1));
    let found = screen.lines().find(|line| line.contains(needle));
    let row = found.unwrap_or_else(|| panic!("no row has {needle:?}\n{screen}"));
    row.to_owned()
}

#[test]
fn a_task_that_begins_to_need_the_user_marks_its_project_and_opening_the_board_removes_it() {
    let mut app = two(Scheme::Plain);

    becomes(&mut app, WEB, 1, NeedsReview);

    assert!(is_marked(&app, "web"));
    // With its number, because the head of its board has only its name.
    let in_the_list = "2 web";
    assert!(row_with(&mut app, (132, 40), in_the_list).contains('●'));
    type_keys(&mut app, "\u{10}2\n");
    assert_eq!(shown(&app), "web");
    assert!(!is_marked(&app, "web"));
    assert!(!row_with(&mut app, (132, 40), in_the_list).contains('●'));
}

#[test]
fn the_project_that_is_open_is_never_marked() {
    let mut app = two(Scheme::Plain);

    becomes(&mut app, API, 2, NeedsReview);
    assert!(!is_marked(&app, "api"), "the board of api is open");

    // The list has the keys, and the user has not moved: api is open still.
    type_keys(&mut app, "\u{10}");
    becomes(&mut app, API, 3, Failed);
    assert!(!is_marked(&app, "api"));

    // Another project is shown, so api is not open, though it is the one from
    // before.
    type_keys(&mut app, "j");
    becomes(&mut app, API, 1, Passed);
    becomes(&mut app, API, 1, NeedsReview);
    assert!(is_marked(&app, "api"));
    assert!(!is_marked(&app, "web"));
    // A project that is shown beside the list while it has the keys is not open
    // either, and web is the one that is shown now.
    becomes(&mut app, WEB, 1, NeedsReview);
    assert!(is_marked(&app, "web"));
}

#[test]
fn moving_over_a_marked_project_with_j_and_k_keeps_the_mark_and_the_ways_to_open_remove_it() {
    for way in ["enter", "l", "esc back", "click", "tab", "right"] {
        // `tab` needs a project that has a task for the user, and the other
        // ways must find one that does not matter.
        let api = tasks(&[(1, Running)]);
        let web = tasks(&[(1, Running), (2, Passed)]);
        let mut app = projects_app(Scheme::Plain, &[("api", "api", api), ("web", "web", web)]);
        render(&mut app, 132, 40);
        type_keys(&mut app, "\u{10}");
        becomes(&mut app, WEB, 1, NeedsReview);
        assert!(is_marked(&app, "web"), "{way}");

        type_keys(&mut app, "jkj2");
        assert!(is_marked(&app, "web"), "{way}: j, k, and a number keep it");
        match way {
            "enter" => press(&mut app, KeyCode::Enter),
            "l" => type_keys(&mut app, "l"),
            "right" => press(&mut app, KeyCode::Right),
            "esc back" => {
                // The project from before is not shown, so it is not open.
                becomes(&mut app, API, 1, NeedsReview);
                assert!(is_marked(&app, "api"));
                press(&mut app, KeyCode::Esc);
                assert_eq!(shown(&app), "api");
                assert!(!is_marked(&app, "api"));
                continue;
            }
            "click" => {
                render(&mut app, 132, 40);
                let area = app.hits.place(&shows("web")).unwrap();
                click(&mut app, (area.x + 5, area.y));
            }
            _ => {
                // From the board of the project that has none.
                type_keys(&mut app, "k");
                press(&mut app, KeyCode::Enter);
                assert_eq!(shown(&app), "api");
                press(&mut app, KeyCode::Tab);
            }
        }
        assert_eq!(shown(&app), "web", "{way}");
        assert!(!is_marked(&app, "web"), "{way}");
        assert!(!app.list_has_keys(), "{way}");
    }
}

#[test]
fn tasks_that_waited_when_the_ui_started_do_not_mark_their_projects() {
    let api = tasks(&[(1, NeedsReview)]);
    let web = tasks(&[(1, Failed), (2, NeedsReview)]);
    let app = projects_app(Scheme::Plain, &[("api", "api", api), ("web", "web", web)]);

    assert!(!is_marked(&app, "api"));
    assert!(!is_marked(&app, "web"));
}

#[test]
fn a_pull_request_that_begins_to_need_the_user_counts_and_marks_its_project() {
    let api = tasks(&[(1, Running)]);
    let web = vec![with_status(2, github(), 60)];
    let projects = [("api", "api", api), ("web", "web", web)];
    let mut app = projects_app(Scheme::Plain, &projects);
    let says = |app: &mut App, status| {
        let recorded = RecordedEvent {
            seq: 2,
            task: id(2),
            recorded_at: UNIX_EPOCH,
            event: Event::PullRequestObserved(Box::new(status)),
        };
        let message = Response::Event(Box::new(recorded));
        app.daemon(WEB, Update::Message(message));
        let space = app.spaces.by_project(&name("web")).unwrap();
        let counts = space.counts();
        (
            counts.of_group(Group::NeedsYou),
            counts.of_group(Group::Ready),
            space.is_marked,
        )
    };

    let runs = with_check(github(), "test", PullRequestCheckOutcome::Running);
    assert_eq!(says(&mut app, runs), (0, 1, false));
    let failed = with_check(github(), "test", PullRequestCheckOutcome::Failed);
    assert_eq!(says(&mut app, failed), (1, 0, true));
}

#[test]
fn a_snapshot_after_a_lost_connection_marks_only_for_a_task_that_is_new_to_need_the_user() {
    let mut app = two(Scheme::Plain);
    becomes(&mut app, WEB, 1, NeedsReview);
    app.spaces.by_project_mut(&name("web")).unwrap().is_marked = false;
    app.daemon(
        WEB,
        Update::Lost("the daemon closed the connection".to_owned()),
    );

    // The same task waits, and a task of api is not the business of web.
    let again = tasks(&[(1, NeedsReview), (2, Passed)]);
    app.daemon(
        WEB,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 9,
            tasks: again,
        })),
    );
    assert!(!is_marked(&app, "web"), "what waited before is not new");

    app.daemon(WEB, Update::Lost("again".to_owned()));
    let more = tasks(&[(1, NeedsReview), (2, Failed)]);
    app.daemon(
        WEB,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 10,
            tasks: more,
        })),
    );
    assert!(
        is_marked(&app, "web"),
        "task 2 began to need the user meanwhile"
    );
}

#[test]
fn a_task_that_goes_from_one_state_that_needs_the_user_to_another_does_not_mark() {
    let mut app = two(Scheme::Plain);
    becomes(&mut app, WEB, 1, NeedsReview);
    app.spaces.by_project_mut(&name("web")).unwrap().is_marked = false;

    becomes(&mut app, WEB, 1, Failed);

    assert!(!is_marked(&app, "web"));
}

#[test]
fn at_80_columns_the_head_says_how_many_need_the_user_elsewhere_with_a_dot_for_a_mark() {
    let mut app = four_projects(Scheme::Plain);

    let head = row_with(&mut app, (80, 24), "nook");
    assert!(head.contains("●+2 elsewhere"), "{head}");
    assert!(head.contains("6 need you"), "{head}");
    let (need, elsewhere) = (head.find("need you"), head.find("+2"));
    assert!(need < elsewhere, "{head}");

    type_keys(&mut app, "\u{10}2\n");
    let head = row_with(&mut app, (80, 24), "nook");
    assert!(head.contains("2 need you"), "{head}");
    assert!(
        head.contains("+6 elsewhere") && !head.contains('●'),
        "{head}"
    );

    // The list is not hidden, so it says it.
    let mut wide = four_projects(Scheme::Plain);
    let head = row_with(&mut wide, (132, 40), "nook");
    assert!(!head.contains("elsewhere"), "{head}");
    type_keys(&mut wide, "b");
    let head = row_with(&mut wide, (132, 40), "nook");
    assert!(head.contains("●+2 elsewhere"), "{head}");
}

#[test]
fn a_project_without_a_task_for_the_user_says_0_need_you_while_others_wait() {
    let api = tasks(&[(1, Running)]);
    let web = tasks(&[(1, NeedsReview)]);
    let mut app = projects_app(Scheme::Plain, &[("api", "api", api), ("web", "web", web)]);

    let head = row_with(&mut app, (80, 24), "nook");
    assert!(head.contains("0 need you  +1 elsewhere"), "{head}");

    type_keys(&mut app, "\u{10}2\n");
    type_keys(&mut app, "\u{10}1\n");
    becomes(&mut app, WEB, 1, Passed);
    let head = row_with(&mut app, (80, 24), "nook");
    assert!(head.contains("nothing needs you"), "{head}");
    assert!(!head.contains("elsewhere"), "{head}");
}

/// The keys that a person can press, which are none of the keys of the list.
fn keys_of_a_task() -> Vec<KeyEvent> {
    let mut keys: Vec<KeyEvent> = (' '..='~').map(|char| KeyCode::Char(char).into()).collect();
    keys.extend(('a'..='z').map(|char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL)));
    keys.extend(('a'..='z').map(|char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::ALT)));
    let (tab, shift) = (KeyCode::Tab, KeyModifiers::SHIFT);
    keys.extend([
        KeyEvent::new(tab, shift),
        KeyCode::Tab.into(),
        KeyCode::BackTab.into(),
        KeyCode::Backspace.into(),
        KeyCode::Delete.into(),
        KeyCode::Insert.into(),
        KeyCode::PageUp.into(),
        KeyCode::PageDown.into(),
        KeyCode::F(1).into(),
        KeyCode::Char('ｊ').into(),
        KeyCode::Char('あ').into(),
    ]);
    keys
}

/// Whether everything that the app wants done is about a project, never about
/// a task. The accounts are of all projects: `u` shows them here too, and asks
/// for what is true of them now.
fn asks_nothing_for_a_task(app: &App) -> bool {
    let is_of_accounts = |ask: &Ask| {
        let Want::Daemon(request) = &ask.want else {
            return false;
        };
        // The dialog of a project asks what its lead may do.
        matches!(
            **request,
            Request::ListAccounts
                | Request::RefreshUsage
                | Request::LetLead {
                    issues: None,
                    small_things: None,
                    ..
                }
        )
    };
    app.asks
        .iter()
        .all(|ask| is_of_accounts(ask) || matches!(answers::of(ask), (_, Asked::Repositories)))
}

#[test]
fn while_the_list_has_the_keys_no_key_acts_on_a_task_or_opens_anything_that_asks() {
    // Every key of a task, and all the others, one by one: some of them hand the
    // keys back, so each is pressed on a screen of its own.
    let task_keys: Vec<char> = Action::ALL.into_iter().map(letter).collect();
    assert!(task_keys.contains(&'a') && task_keys.contains(&'D'));
    for size in [(132, 40), (80, 24)] {
        for key in keys_of_a_task() {
            let mut app = two(Scheme::Plain);
            render(&mut app, size.0, size.1);
            type_keys(&mut app, "\u{10}");
            let chosen: Vec<_> = app.spaces.iter().map(|space| space.selected).collect();

            app.event(Input::Key(key));

            let what = format!("{key:?} at {size:?}");
            // `i` talks to the lead of the project.
            let talks = key.code == KeyCode::Char('i') && key.modifiers.is_empty();
            assert_eq!(app.lead.is_some(), talks, "{what}");
            assert!(talks || asks_nothing_for_a_task(&app), "{what}");
            assert!(app.to_session.is_empty(), "{what}");
            assert!(app.form.is_none(), "{what}: a dialog for a task opened");
            // The keys that manage projects open a dialog about one.
            let manages = matches!(key.code, KeyCode::Char('n' | 'e' | 's' | 'D'))
                && key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
            assert_eq!(app.project_form.is_some(), manages, "{what}");
            assert!(app.details.is_none() && app.talk.is_none(), "{what}");
            assert!(app.closed.is_none(), "{what}");
            assert!(
                !matches!(app.bottom, Bottom::Find(_) | Bottom::Command(_)),
                "{what}: a field opened"
            );
            assert_eq!(app.search, None, "{what}");
            assert!(!app.leave, "{what}");
            let after: Vec<_> = app.spaces.iter().map(|space| space.selected).collect();
            assert_eq!(after, chosen, "{what}: a card was chosen");
        }
    }
}

#[test]
fn a_board_is_newly_open_once_and_not_while_the_list_moves_past_it() {
    let mut app = four_projects(Scheme::Plain);
    let mut open = |keys: &str| {
        press_keys(&mut app, keys);
        app.newly_open().map(|last| last.project.to_string())
    };
    assert_eq!(open("").as_deref(), Some("app"));
    assert_eq!(open(""), None);

    assert_eq!(open("\u{10}j"), None);
    assert_eq!(open("j\n").as_deref(), Some("website"));
    assert_eq!(open("\u{10}1"), None);
    assert_eq!(open("\n").as_deref(), Some("app"));

    assert_eq!(no_project(Scheme::Plain).newly_open(), None);
}

#[test]
fn without_a_project_the_list_has_the_keys_and_no_key_asks_or_crashes() {
    for size in [(80, 24), (118, 34), (160, 40), (30, 6), (2, 2)] {
        for key in keys_of_a_task()
            .into_iter()
            .chain([KeyCode::Enter, KeyCode::Esc, KeyCode::Left, KeyCode::Down].map(Into::into))
        {
            let mut app = no_project(Scheme::Dark);
            let screen = text(&render(&mut app, size.0, size.1));
            if size.0 >= 80 {
                assert!(screen.contains("No projects yet."), "{screen}");
            }
            assert!(app.list_has_keys());

            app.event(Input::Key(key));
            render(&mut app, size.0, size.1);

            assert!(asks_nothing_for_a_task(&app), "{key:?}");
            assert!(app.to_session.is_empty(), "{key:?}");
            assert!(app.form.is_none() && app.details.is_none(), "{key:?}");
            assert!(app.list_has_keys(), "{key:?}");
            // With no project, only `n` has something to do.
            let adds = key == KeyEvent::from(KeyCode::Char('n'));
            assert_eq!(app.project_form.is_some(), adds, "{key:?}");
        }
    }
}

#[test]
fn a_digit_in_the_list_shows_that_project_and_the_keys_stay_there() {
    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}");

    type_keys(&mut app, "2");
    assert_eq!((shown(&app), app.list_has_keys()), ("web", true));
    // A project has no other numbers after its own, so the next digit is a new one.
    type_keys(&mut app, "1");
    assert_eq!((shown(&app), app.list_has_keys()), ("api", true));

    for digit in ["3", "9", "0"] {
        // Another key ends the number before.
        type_keys(&mut app, "x");
        type_keys(&mut app, digit);
        assert_eq!((shown(&app), app.list_has_keys()), ("api", true));
        let said = format!("Nothing has the number {digit}.");
        assert_eq!(app.bottom, Bottom::Wrong(said));
    }
}

#[test]
fn a_digit_on_the_board_never_shows_another_project() {
    let mut app = two(Scheme::Plain);

    type_keys(&mut app, "2");

    assert_eq!(shown(&app), "api");
    assert_eq!(app.spaces.shown().selected, Some(id(2)));
    assert!(!app.list_has_keys());
}

#[test]
fn a_switch_to_another_project_and_back_chooses_the_same_card() {
    let mut app = two(Scheme::Plain);
    app.spaces.shown_mut().select(id(3));
    type_keys(&mut app, "\u{10}2\n");
    app.spaces.shown_mut().select(id(1));

    type_keys(&mut app, "\u{10}1\n");
    assert_eq!(app.spaces.shown().selected, Some(id(3)));
    type_keys(&mut app, "\u{10}jk");
    assert_eq!(shown(&app), "api");
    assert_eq!(app.spaces.shown().selected, Some(id(3)));
    press(&mut app, KeyCode::Enter);
    type_keys(&mut app, "\u{10}2\n");
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
}

#[test]
fn in_the_list_j_and_k_show_the_next_and_the_previous_project_and_stop_at_the_ends() {
    let mut app = many_projects(Scheme::Plain, 4, 0);
    render(&mut app, 132, 40);
    type_keys(&mut app, "\u{10}");

    type_keys(&mut app, "k");
    assert_eq!(shown(&app), "project-1", "no going round");
    type_keys(&mut app, "jj");
    assert_eq!(shown(&app), "project-3");
    press(&mut app, KeyCode::Down);
    type_keys(&mut app, "j");
    assert_eq!(shown(&app), "project-4", "no going round");
    press(&mut app, KeyCode::Up);
    assert_eq!(shown(&app), "project-3");
    type_keys(&mut app, "g");
    assert_eq!(shown(&app), "project-1");
    type_keys(&mut app, "G");
    assert_eq!(shown(&app), "project-4");
    press(&mut app, KeyCode::Home);
    assert_eq!(shown(&app), "project-1");
    press(&mut app, KeyCode::End);
    assert_eq!(shown(&app), "project-4");
    assert!(app.list_has_keys(), "the keys stay with the list");
}

#[test]
fn esc_ctrl_p_h_and_left_go_back_to_the_project_from_before_and_enter_stays() {
    for back in [
        KeyCode::Esc.into(),
        control('p'),
        KeyCode::Char('h').into(),
        KeyCode::Left.into(),
    ] {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "\u{10}j");
        assert_eq!(shown(&app), "web");

        press(&mut app, back);

        assert_eq!(
            (shown(&app), app.list_has_keys()),
            ("api", false),
            "{back:?}"
        );
    }
    for stay in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Right] {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, "\u{10}j");

        press(&mut app, stay);

        assert_eq!(
            (shown(&app), app.list_has_keys()),
            ("web", false),
            "{stay:?}"
        );
    }
}

#[test]
fn if_the_project_from_before_is_gone_going_back_stays_on_the_shown_one() {
    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}j");
    app.choosing = Some(Entry::Project(name("gone")));

    press(&mut app, KeyCode::Esc);

    assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
}

#[test]
fn q_and_ctrl_c_in_the_list_ask_whether_to_leave_and_space_opens_what_works_there() {
    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}");

    type_keys(&mut app, "q");
    assert!(!app.leave && matches!(app.bottom, Bottom::Leave(_)));
    type_keys(&mut app, "q");
    assert!(app.leave);

    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}");
    app.event(Input::Key(KeyEvent::new(
        KeyCode::Char('c'),
        KeyModifiers::CONTROL,
    )));
    assert!(!app.leave && matches!(app.bottom, Bottom::Leave(_)));

    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10} ");
    let screen = text(&render(&mut app, 132, 40));
    assert!(screen.contains("go to the board"), "{screen}");
    assert!(screen.contains("choose a project"), "{screen}");
    assert!(!screen.contains("approve"), "{screen}");
    assert!(!screen.contains("new task"), "{screen}");
    // The entries that can be chosen work.
    for entry in app.sections() {
        for entry in entry.entries.iter().filter(|entry| entry.key.is_some()) {
            let mut app = two(Scheme::Plain);
            type_keys(&mut app, "\u{10}");
            app.event(Input::Key(pressed(entry.key.unwrap())));
            let keys_of_the_board = !app.list_has_keys()
                || matches!(app.bottom, Bottom::Leave(_))
                || app.project_form.is_some()
                || app.help.is_some()
                || app.lead.is_some()
                || app.shows_usage;
            assert!(keys_of_the_board, "{}", entry.label);
        }
    }
}

#[test]
fn ctrl_p_gives_the_keys_to_the_list_and_so_does_h_from_the_first_column_that_has_a_task() {
    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}");
    assert!(app.list_has_keys());
    assert_eq!(app.choosing, Some(Entry::Project(name("api"))));

    // api has a task for the user, and the cards are in columns of the board.
    let mut app = two(Scheme::Plain);
    app.spaces.shown_mut().select(id(1));
    type_keys(&mut app, "l");
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(3)),
        "the column at the right"
    );
    type_keys(&mut app, "h");
    assert!(!app.list_has_keys());
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
    press(&mut app, KeyCode::Left);
    assert!(!app.list_has_keys(), "the column of task 2 is before it");
    press(&mut app, KeyCode::Left);
    assert!(app.list_has_keys(), "no column with a task is at the left");
}

#[test]
fn in_80_columns_h_and_left_give_the_keys_to_the_list_too_and_so_do_ctrl_p_and_b() {
    for key in [
        KeyCode::Char('h').into(),
        KeyCode::Left.into(),
        control('p'),
        KeyCode::Char('b').into(),
    ] {
        let mut app = two(Scheme::Plain);
        render(&mut app, 80, 24);
        assert!(!app.shows_the_list());

        press(&mut app, key);

        assert!(app.list_has_keys(), "{key:?}");
        let screen = text(&render(&mut app, 80, 24));
        assert!(screen.contains("Projects"), "{key:?}: {screen}");
        press(&mut app, KeyCode::Enter);
        let screen = text(&render(&mut app, 80, 24));
        assert!(!screen.contains("Projects"), "{key:?}: {screen}");

        // `b` closes it here too, and does not hide it where it has room beside the board.
        press(&mut app, key);
        render(&mut app, 80, 24);
        type_keys(&mut app, "b");
        assert!(!app.list_has_keys(), "{key:?}");
        let screen = text(&render(&mut app, 132, 40));
        assert!(screen.contains("Projects"), "{key:?}: {screen}");
    }
}

#[test]
fn b_hides_the_list_beside_the_board_and_shows_it_again_and_in_the_list_it_gives_the_keys_back() {
    let mut app = two(Scheme::Plain);
    assert!(text(&render(&mut app, 132, 40)).contains("Projects"));

    type_keys(&mut app, "b");
    let screen = text(&render(&mut app, 132, 40));
    assert!(!screen.contains("Projects"), "{screen}");
    assert!(!app.list_has_keys());
    type_keys(&mut app, "b");
    assert!(text(&render(&mut app, 132, 40)).contains("Projects"));

    type_keys(&mut app, "\u{10}b");
    assert!(!app.list_has_keys(), "hiding gives the keys back");
    assert!(!text(&render(&mut app, 132, 40)).contains("Projects"));
    type_keys(&mut app, "\u{10}");
    assert!(app.list_has_keys());
    assert!(
        text(&render(&mut app, 132, 40)).contains("Projects"),
        "ctrl+p opens it"
    );
    assert!(app.is_docked());
}

#[test]
fn ctrl_p_b_and_digits_do_nothing_in_the_details_the_closed_tasks_and_a_dialog() {
    for opened in ["\n", "v", "n"] {
        let mut app = two(Scheme::Plain);
        type_keys(&mut app, if opened == "\n" { "" } else { opened });
        if opened == "\n" {
            press(&mut app, KeyCode::Enter);
        }
        let before = (
            shown(&app).to_owned(),
            app.spaces.shown().selected,
            app.list_has_keys(),
            app.projects.hidden,
        );
        let was = (
            app.details.is_some(),
            app.closed.is_some(),
            app.form.is_some(),
        );
        let seen = text(&render(&mut app, 132, 40));

        // On the board, the 2 chooses another task.
        type_keys(&mut app, "\u{10}b21");

        let now = (
            shown(&app).to_owned(),
            app.spaces.shown().selected,
            app.list_has_keys(),
            app.projects.hidden,
        );
        assert_eq!(now, before, "{opened:?}");
        let still = (
            app.details.is_some(),
            app.closed.is_some(),
            app.form.is_some(),
        );
        assert_eq!(still, was, "{opened:?}");
        // A dialog takes `b` and the digits as text. Elsewhere, nothing is to be seen of them.
        let typed = app.form.as_ref().map(|form| form.text.text());
        assert_eq!(typed, (opened == "n").then_some("b21"), "{opened:?}");
        if opened != "n" {
            assert_eq!(text(&render(&mut app, 132, 40)), seen, "{opened:?}");
        }
    }
}

#[test]
fn tab_goes_to_the_next_project_that_has_a_task_for_the_user_and_shift_tab_to_the_one_before() {
    let a = tasks(&[(1, Running)]);
    let b = tasks(&[(1, NeedsReview), (2, NeedsReview)]);
    let c = tasks(&[(5, Failed)]);
    let all = [("a", "a", a), ("b", "b", b), ("c", "c", c)];
    let mut app = projects_app(Scheme::Plain, &all);
    render(&mut app, 132, 40);

    press(&mut app, KeyCode::Tab);
    assert_eq!(shown(&app), "b");
    assert_eq!(app.spaces.shown().selected, Some(id(2)), "its first");
    press(&mut app, KeyCode::Tab);
    assert_eq!(
        (shown(&app), app.spaces.shown().selected),
        ("b", Some(id(1)))
    );
    press(&mut app, KeyCode::Tab);
    assert_eq!(
        (shown(&app), app.spaces.shown().selected),
        ("b", Some(id(2)))
    );

    type_keys(&mut app, "\u{10}1\n");
    press(&mut app, KeyCode::BackTab);
    assert_eq!(shown(&app), "c", "going round");
    press(&mut app, KeyCode::BackTab);
    assert_eq!(shown(&app), "c", "its own task is the only one");

    type_keys(&mut app, "\u{10}1\n");
    app.event(Input::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)));
    assert_eq!(
        (shown(&app), app.spaces.shown().selected),
        ("c", Some(id(5)))
    );
    type_keys(&mut app, "\u{10}1\n");
    press(&mut app, KeyCode::Tab);
    assert_eq!(
        shown(&app),
        "b",
        "going round forwards: a has none, b is next"
    );
}

#[test]
fn tab_in_the_details_opens_the_details_of_the_task_in_the_next_project() {
    let a = tasks(&[(1, Running)]);
    let b = tasks(&[(7, NeedsReview)]);
    let mut app = projects_app(Scheme::Plain, &[("a", "a", a), ("b", "b", b)]);
    render(&mut app, 132, 40);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.details.as_ref().map(|it| it.task), Some(id(1)));

    press(&mut app, KeyCode::Tab);

    assert_eq!(shown(&app), "b");
    assert_eq!(app.details.as_ref().map(|it| it.task), Some(id(7)));
    assert!(!app.list_has_keys());
}

#[test]
fn tab_says_that_no_task_needs_the_user_if_none_does_in_any_project() {
    let a = tasks(&[(1, Running)]);
    let b = tasks(&[(1, Passed)]);
    let mut app = projects_app(Scheme::Plain, &[("a", "a", a), ("b", "b", b)]);

    press(&mut app, KeyCode::Tab);

    assert_eq!(shown(&app), "a");
    assert_eq!(app.bottom, Bottom::done("No task needs you."));
}

#[test]
fn a_click_on_a_project_shows_it_and_gives_the_keys_to_the_board() {
    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}");
    render(&mut app, 132, 40);
    let web = app.hits.place(&shows("web")).unwrap();

    click(&mut app, (web.x + 6, web.y + 1));

    assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
    assert!(!is_marked(&app, "web"));
}

#[test]
fn a_click_on_the_board_gives_it_the_keys_and_does_what_it_does_now() {
    let mut app = two(Scheme::Plain);
    type_keys(&mut app, "\u{10}");
    render(&mut app, 132, 40);
    let area = app.hits.place(&Does::Task(card_of(&app, 2))).unwrap();

    click(&mut app, (area.x + 3, area.y + 1));

    assert!(!app.list_has_keys());
    assert_eq!(app.spaces.shown().selected, Some(id(2)));
}

#[test]
fn a_click_beside_the_list_over_the_board_closes_it_like_enter() {
    let mut app = two(Scheme::Plain);
    render(&mut app, 80, 24);
    type_keys(&mut app, "\u{10}");
    type_keys(&mut app, "j");
    render(&mut app, 80, 24);
    let selected = app.spaces.shown().selected;

    click(&mut app, (60, 10));

    assert_eq!((shown(&app), app.list_has_keys()), ("web", false));
    assert_eq!(
        app.spaces.shown().selected,
        selected,
        "the board did not take it"
    );
    assert!(app.details.is_none());
}

#[test]
fn the_wheel_over_the_list_moves_in_it() {
    let mut app = many_projects(Scheme::Plain, 5, 1);
    render(&mut app, 132, 40);

    mouse(&mut app, MouseEventKind::ScrollDown, (5, 10));
    assert_eq!((shown(&app), app.list_has_keys()), ("project-3", true));
    mouse(&mut app, MouseEventKind::ScrollUp, (5, 10));
    mouse(&mut app, MouseEventKind::ScrollUp, (5, 10));
    assert_eq!(shown(&app), "project-1");
    mouse(&mut app, MouseEventKind::ScrollUp, (5, 10));
    assert_eq!(shown(&app), "project-1", "it stops at the end");
}

#[test]
fn a_click_on_the_name_in_the_head_and_on_the_others_opens_the_list() {
    let mut app = four_projects(Scheme::Plain);
    render(&mut app, 80, 24);
    let at = text(&render(&mut app, 80, 24))
        .lines()
        .next()
        .unwrap()
        .find("app")
        .unwrap();

    click(&mut app, (u16::try_from(at).unwrap(), 0));
    assert!(app.list_has_keys());

    let mut app = four_projects(Scheme::Plain);
    let head = text(&render(&mut app, 80, 24))
        .lines()
        .next()
        .unwrap()
        .to_owned();
    let at = head.find("+2 elsewhere").unwrap();
    click(&mut app, (u16::try_from(at + 2).unwrap(), 0));
    assert!(app.list_has_keys());
}

#[test]
fn without_color_the_count_and_the_mark_stand_out_and_the_side_with_the_keys_is_clear() {
    let mut app = four_projects(Scheme::Plain);
    let board_has_them = render(&mut app, 132, 40);
    let list_has_them = {
        type_keys(&mut app, "\u{10}");
        render(&mut app, 132, 40)
    };
    let find = |buffer: &ratatui::buffer::Buffer, symbol: &str| {
        let cells = buffer.content.iter().enumerate();
        let found = cells.filter(|(_, cell)| cell.symbol() == symbol);
        found
            .map(|(at, cell)| (at, cell.modifier))
            .collect::<Vec<_>>()
    };

    // `?` of the first project is on a background that is reversed.
    let question = &board_has_them[(4, 5)];
    assert_eq!(question.symbol(), "?");
    assert!(
        question
            .modifier
            .contains(Modifier::REVERSED | Modifier::BOLD)
    );
    // `●` is a character of its own, and it is bold.
    let dots = find(&board_has_them, "●");
    assert_eq!(dots.len(), 1, "{dots:?}");
    assert!(dots[0].1.contains(Modifier::BOLD));

    // The rule is dim beside the board that has the keys, and bold beside the list
    // that has them. The board is dim, and a card is not thick.
    assert!(board_has_them[(21, 10)].modifier.contains(Modifier::DIM));
    assert!(list_has_them[(21, 10)].modifier.contains(Modifier::BOLD));
    assert!(!list_has_them[(21, 10)].modifier.contains(Modifier::DIM));
    assert!(!board_has_them[(60, 10)].modifier.contains(Modifier::DIM));
    assert!(list_has_them[(60, 10)].modifier.contains(Modifier::DIM));
    let thick = |buffer: &ratatui::buffer::Buffer| {
        buffer
            .content
            .iter()
            .filter(|cell| cell.symbol() == "┏")
            .count()
    };
    assert_eq!((thick(&board_has_them), thick(&list_has_them)), (1, 0));
    // The mark of the shown project differs by character too: `▌` bold or dim.
    assert!(board_has_them[(0, 4)].modifier.contains(Modifier::DIM));
    assert!(list_has_them[(0, 4)].modifier.contains(Modifier::BOLD));
}

#[test]
fn a_project_that_is_connecting_or_has_lost_its_connection_does_not_say_it_has_no_open_tasks() {
    let mut app = four_projects(Scheme::Plain);
    app.spaces.by_number_mut(4).unwrap().link = crate::app::Link::Connecting;
    let docs = row_with(&mut app, (132, 40), "docs");
    assert!(docs.contains("docs"));
    let screen = text(&render(&mut app, 132, 40));
    assert!(screen.contains("connecting…"), "{screen}");
    assert!(!screen.contains("no open tasks"), "{screen}");

    app.daemon(4, Update::Lost("gone".to_owned()));
    let screen = text(&render(&mut app, 132, 40));
    assert!(screen.contains("connection lost"), "{screen}");

    // With counts, they stay.
    app.daemon(3, Update::Lost("gone".to_owned()));
    let screen = text(&render(&mut app, 132, 40));
    let website = screen
        .lines()
        .find(|line| line.contains("website"))
        .unwrap();
    assert!(website.contains('!'), "{website}");
    assert!(screen.contains("✓1"), "{screen}");
}
