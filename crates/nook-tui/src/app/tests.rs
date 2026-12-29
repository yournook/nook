use crate::fixtures::answers::Asked;

use std::time::UNIX_EPOCH;

use nook_core::activity::Activity;
use nook_core::event::{Event, RecordedEvent, StateChanged};
use nook_core::protocol::{Response, Snapshot, TaskActivity};
use nook_core::task::TaskState;
use ratatui::crossterm::event::{Event as Key, KeyCode};

use super::{App, Bottom, Link, Update};

use crate::fixtures::*;
use crate::form::Purpose;
use crate::reader::Read;
use crate::session::Command;
use crate::theme::{Depth, Scheme, Theme};

/// The numbers of the spaces of `api` and `web`.
const API: u64 = 1;
const WEB: u64 = 2;

/// An app with the projects `api` and `web`, `api` shown, and these tasks in
/// each. `api` and `web` both have a task 1.
fn two_projects(api: &[(u64, TaskState)], web: &[(u64, TaskState)]) -> App {
    let theme = Theme::new(Scheme::Plain, Depth::Exact);
    let mut app = App::new(spaces(&["api", "web"]), theme);
    for (number, tasks) in [(API, api), (WEB, web)] {
        let tasks = tasks
            .iter()
            .map(|&(id, state)| task(id, state, "reason", 1))
            .collect();
        app.daemon(
            number,
            Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
        );
    }
    app
}

fn tasks_of(app: &mut App, number: u64) -> Vec<(u64, TaskState)> {
    let space = app.spaces.by_number_mut(number).unwrap();
    let tasks = space.live.tasks();
    tasks.map(|it| (it.id.get(), it.state)).collect()
}

fn event(task: u64, to: TaskState) -> Update {
    Update::Message(Response::Event(Box::new(RecordedEvent {
        seq: 2,
        task: id(task),
        recorded_at: UNIX_EPOCH,
        event: Event::StateChanged(StateChanged {
            from: TaskState::Running,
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
        }),
    })))
}

#[test]
fn updates_of_two_projects_each_change_only_their_own_tasks() {
    let mut app = two_projects(
        &[(1, TaskState::Running)],
        &[(1, TaskState::NeedsReview), (2, TaskState::Queued)],
    );

    app.daemon(WEB, event(1, TaskState::Passed));

    assert_eq!(tasks_of(&mut app, API), [(1, TaskState::Running)]);
    let web = [(1, TaskState::Passed), (2, TaskState::Queued)];
    assert_eq!(tasks_of(&mut app, WEB), web);

    app.daemon(API, event(1, TaskState::NeedsReview));

    assert_eq!(tasks_of(&mut app, API), [(1, TaskState::NeedsReview)]);
    assert_eq!(tasks_of(&mut app, WEB), web);
}

#[test]
fn an_update_for_a_project_that_is_not_shown_has_its_own_link_and_selection_and_leaves_the_rest() {
    let mut app = two_projects(&[(1, TaskState::Running)], &[]);
    app.bottom = Bottom::Message("kept".to_owned());
    app.open_details();
    assert_eq!(app.spaces.shown().selected, Some(id(1)));

    let web = [(3, TaskState::Passed), (4, TaskState::NeedsReview)];
    let tasks = web
        .map(|(number, state)| task(number, state, "r", 1))
        .to_vec();
    app.daemon(
        WEB,
        Update::Message(Response::Snapshot(Snapshot { seq: 2, tasks })),
    );
    app.daemon(WEB, Update::Lost("gone".to_owned()));

    let hidden = app.spaces.by_number_mut(WEB).unwrap();
    assert_eq!(hidden.link, Link::Lost("gone".to_owned()));
    assert_eq!(
        hidden.selected,
        Some(id(4)),
        "the first that needs the user"
    );
    assert_eq!(app.spaces.shown().link, Link::Live);
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
    assert_eq!(app.details.as_ref().map(|it| it.task), Some(id(1)));
    assert_eq!(app.bottom, Bottom::Message("kept".to_owned()));
}

#[test]
fn a_task_that_a_hidden_project_is_followed_to_is_chosen_there_and_its_conversation_is_not_opened()
{
    let mut app = two_projects(&[(1, TaskState::Running)], &[(1, TaskState::Queued)]);
    let hidden = app.spaces.by_number_mut(WEB).unwrap();
    hidden.follow = Some((id(3), true));

    let tasks = [(1, TaskState::Queued), (3, TaskState::Queued)];
    let tasks = tasks
        .map(|(number, state)| task(number, state, "r", 1))
        .to_vec();
    app.daemon(
        WEB,
        Update::Message(Response::Snapshot(Snapshot { seq: 2, tasks })),
    );

    let hidden = app.spaces.by_number_mut(WEB).unwrap();
    assert_eq!(hidden.selected, Some(id(3)));
    assert_eq!(hidden.follow, None);
    assert!(app.talk.is_none());
    assert!(app.details.is_none());
    assert_eq!(app.to_session, Vec::new());
}

#[test]
fn an_event_of_task_1_in_a_hidden_project_does_not_outdate_the_open_details_of_task_1_in_the_shown_one()
 {
    let mut app = two_projects(&[(1, TaskState::NeedsReview)], &[(1, TaskState::Running)]);
    app.open_details();
    app.settle_details();
    let overview = app.spaces.shown().selected_task().unwrap().clone();
    give_results(&mut app, results(&overview));
    assert!(app.details.as_ref().unwrap().reading.known().is_some());
    let revision = app.wanted().unwrap().revision;

    app.daemon(WEB, event(1, TaskState::Passed));

    assert!(
        app.details.as_ref().unwrap().reading.known().is_some(),
        "the results are still up to date"
    );
    assert_eq!(app.wanted().unwrap().revision, revision);

    app.daemon(API, event(1, TaskState::Passed));

    assert!(app.details.as_ref().unwrap().reading.known().is_none());
    assert_ne!(app.wanted().unwrap().revision, revision);
}

#[test]
fn what_an_agent_prints_leaves_the_results_as_they_are_and_marks_a_hidden_project() {
    let mut app = two_projects(&[(1, TaskState::Running)], &[(1, TaskState::Running)]);
    app.open_details();
    app.settle_details();
    let revision = app.wanted().unwrap().revision;
    act(&mut app, 1, 0, false);
    assert_eq!(app.wanted().unwrap().revision, revision);

    for waits_for_user in [false, true] {
        let message = Response::Activity(TaskActivity {
            task: id(1),
            activity: Activity {
                last_output: Some(UNIX_EPOCH),
                last_operation: None,
                waits_for_user,
            },
        });
        app.daemon(WEB, Update::Message(message));
        let web = app.spaces.by_number_mut(WEB).unwrap();
        assert_eq!(web.is_marked, waits_for_user);
    }
}

#[test]
fn results_read_for_task_1_of_another_project_are_not_shown() {
    let mut app = two_projects(&[(1, TaskState::NeedsReview)], &[(1, TaskState::Passed)]);
    let wanted = app.wanted().unwrap();
    assert_eq!(wanted.project, name("api"));
    let overview = app.spaces.shown().selected_task().unwrap().clone();
    let results = results(&overview);
    let read = |project: &str, results| Read::Results {
        project: name(project),
        task: id(1),
        revision: wanted.revision,
        results: Ok(Box::new(results)),
    };

    app.read(read("web", results.clone()));
    assert!(app.glance().is_none());
    app.open_details();
    app.settle_details();
    let revision = app.wanted().unwrap().revision;
    let from_web = Read::Results {
        project: name("web"),
        task: id(1),
        revision,
        results: Ok(Box::new(results.clone())),
    };
    app.read(from_web);
    assert!(app.details.as_ref().unwrap().reading.known().is_none());

    let from_api = Read::Results {
        project: name("api"),
        task: id(1),
        revision,
        results: Ok(Box::new(results)),
    };
    app.read(from_api);
    assert!(app.details.as_ref().unwrap().reading.known().is_some());
}

#[test]
fn what_the_reader_is_asked_for_names_the_shown_project() {
    let mut app = two_projects(&[(1, TaskState::NeedsReview)], &[(2, TaskState::Passed)]);
    assert_eq!(app.wanted().unwrap().project, name("api"));

    app.show(&name("web"));

    let wanted = app.wanted().unwrap();
    assert_eq!((wanted.project, wanted.task), (name("web"), id(2)));
}

#[test]
fn a_switch_and_back_keeps_the_chosen_card_and_closes_the_details() {
    let api = [
        (1, TaskState::Running),
        (2, TaskState::Running),
        (3, TaskState::Queued),
    ];
    let mut app = two_projects(&api, &[(1, TaskState::Passed), (2, TaskState::Passed)]);
    app.spaces.shown_mut().select(id(2));
    app.open_details();
    app.open_talk(id(2));
    app.closed = Some(crate::closed::Closed::default());
    app.open_menu();
    assert!(app.menu.is_some());
    app.command_for = app.current_card();
    app.to_session.clear();

    app.show(&name("web"));

    assert_eq!(app.spaces.shown().project, name("web"));
    assert!(app.details.is_none() && app.talk.is_none() && app.closed.is_none());
    assert!(app.menu.is_none() && app.command_for.is_none());
    assert_eq!(app.to_session, [Command::Close], "the session of the agent");
    assert_eq!(
        app.spaces.shown().selected,
        Some(id(2)),
        "the first of Ready"
    );
    app.spaces.shown_mut().select(id(1));

    app.show(&name("api"));

    assert_eq!(
        app.spaces.shown().selected,
        Some(id(2)),
        "the card that was chosen"
    );
    assert!(app.details.is_none());
    app.show(&name("web"));
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
    app.show(&name("nope"));
    assert_eq!(
        app.spaces.shown().project,
        name("web"),
        "an unknown project"
    );
}

#[test]
fn an_update_with_an_unknown_number_changes_nothing() {
    let mut app = two_projects(&[(1, TaskState::Running)], &[(1, TaskState::Passed)]);
    app.open_details();
    let before = (tasks_of(&mut app, API), tasks_of(&mut app, WEB));
    let revision = app.wanted().unwrap().revision;

    let tasks = vec![task(7, TaskState::Queued, "r", 1)];
    app.daemon(
        9,
        Update::Message(Response::Snapshot(Snapshot { seq: 3, tasks })),
    );
    app.daemon(9, Update::Lost("gone".to_owned()));
    app.daemon(9, Update::OtherVersion);
    app.daemon(0, event(1, TaskState::Passed));

    assert_eq!((tasks_of(&mut app, API), tasks_of(&mut app, WEB)), before);
    assert_eq!(app.spaces.shown().link, Link::Live);
    assert_eq!(app.wanted().unwrap().revision, revision);
    assert_eq!(app.bottom, Bottom::Keys);
}

#[test]
fn an_answer_for_a_hidden_project_names_it_and_one_for_the_shown_project_does_not() {
    let mut app = two_projects(&[(1, TaskState::Running)], &[(3, TaskState::Running)]);
    let done = |project: &str| {
        answers::done(
            0,
            name(project),
            Purpose::New,
            Ok(Box::new(Response::Task(
                task(3, TaskState::Running, "r", 1).into(),
            ))),
        )
    };

    app.answered(done("web"));
    assert_eq!(app.bottom, Bottom::done("web: Created task 3 on nook/3."));

    app.answered(done("api"));
    let said = "Created task 3 on nook/3.";
    assert_eq!(app.bottom, Bottom::done(said));

    let refused = answers::done(
        0,
        name("web"),
        Purpose::New,
        Err("the daemon does not run".to_owned()),
    );
    app.answered(refused);
    let said = "web: No new task: the daemon does not run";
    assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
}

#[test]
fn a_conversation_that_started_in_a_hidden_project_is_not_opened_but_told() {
    let mut app = two_projects(&[(1, TaskState::Running)], &[(3, TaskState::Running)]);
    app.spaces
        .by_project_mut(&name("web"))
        .unwrap()
        .starting
        .insert(id(3));

    let started = answers::started(name("web"), id(3), Ok(()));
    app.answered(started);

    assert!(app.talk.is_none());
    assert!(
        app.spaces
            .by_project(&name("web"))
            .unwrap()
            .starting
            .is_empty()
    );
    let said = "web: The agent of task 3 waits for you. On the board, i t opens the \
                conversation.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
}

#[test]
fn what_a_dialog_asks_names_the_project_that_is_shown() {
    let mut app = two_projects(&[(1, TaskState::Running)], &[(3, TaskState::Running)]);
    app.show(&name("web"));

    press_keys(&mut app, "n");
    press_keys(&mut app, "do it");
    app.event(Key::Key(KeyCode::Enter.into()));

    let asked = app
        .asks
        .drain(..)
        .map(answers::asked)
        .find_map(|ask| match ask {
            (_, Asked::Do(project, _, request)) => Some((project, request)),
            _ => None,
        });
    let (project, request) = asked.expect("the daemon was asked");
    assert_eq!(project, name("web"));
    assert!(
        matches!(*request, nook_core::protocol::Request::Run(run) if run.project == name("web"))
    );
}
