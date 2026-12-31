//! Two machines that have a project with the same name, a group with the same ID, and a task with
//! the same number. No way to open two exists yet, so the tests add the second one themselves.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use nook_protocol::protocol::{ListedProject, Place, ProjectList, Request, Response, Snapshot};

use super::ProjectKey;
use crate::Message;
use crate::app::{App, Update};
use crate::asker::{self, Ask, Then, Want};
use crate::daemon::Accesses;
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);

/// This machine and `build`, both with the project `app`, whose task 1 has a pull request. The
/// board of this machine is shown.
fn two_machines() -> (App, ProjectKey, ProjectKey) {
    let tasks = vec![with_status(1, github(), 60)];
    let mut app = app(Scheme::Plain, tasks.clone());
    let build = app.machines.add(machine("build"), None);
    let number = app.spaces.insert(build, &project("app"), "app".to_owned());
    let snapshot = Response::Snapshot(Snapshot { seq: 1, tasks });
    app.daemon(number, Update::Message(snapshot));
    let there = ProjectKey {
        machine: build,
        name: name("app").name,
    };
    (app, name("app"), there)
}

/// The names of the projects of the machine of `of`, and those of its group.
fn on_machine_of<'a>(app: &'a App, of: &ProjectKey) -> [Vec<&'a str>; 2] {
    let spaces = app.spaces.iter().map(|space| &space.project);
    let there: Vec<_> = spaces.filter(|it| it.machine == of.machine).collect();
    let grouped = { there.iter() }.filter(|it| app.spaces.group_of(it).is_some());
    [
        there.iter().map(|it| it.name.as_str()).collect(),
        grouped.map(|it| it.name.as_str()).collect(),
    ]
}

#[test]
fn a_drop_and_a_merge_go_to_the_machine_of_their_task_whatever_is_shown_by_then() {
    for keys in ["D", "m"] {
        let (mut app, here, there) = two_machines();
        app.show(&there);
        render(&mut app, SIZE.0, SIZE.1);
        type_keys(&mut app, keys);
        assert!(app.form.is_some(), "{keys}");
        // As when the shown project changes behind the dialog.
        app.spaces.show(&here);
        if keys == "m" {
            let (form, asked) = answers::asked(app.asks.pop().unwrap());
            assert_eq!(asked, Asked::Merge(there.clone(), id(1)));
            app.answered(answers::merge_plan(form, Ok(merge_plan())));
        }
        render(&mut app, SIZE.0, SIZE.1);
        app.asks.clear();

        type_keys(&mut app, "\n");

        let [Ask { want, then }] = &app.asks[..] else {
            panic!("{keys}: {:?}", app.asks);
        };
        let Want::Daemon(machine, request) = want else {
            panic!("{keys}: {want:?}");
        };
        assert_eq!(*machine, there.machine, "{keys}: {request:?}");
        let is_it = matches!(
            **request,
            Request::DropTask { .. } | Request::MergePullRequest { .. }
        );
        assert!(is_it, "{keys}: {request:?}");
        let is_for_it = matches!(then, Then::Done { project, .. } if *project == there);
        assert!(is_for_it, "{keys}: {then:?}");
    }
}

#[test]
fn what_one_machine_tells_of_its_projects_and_groups_leaves_those_of_another_alone() {
    let (mut app, here, there) = two_machines();
    let list = |projects: &[&str]| ProjectList {
        projects: { projects.iter() }
            .map(|name| ListedProject {
                project: project(name),
                label: (*name).to_owned(),
            })
            .collect(),
        groups: groups(&[("shop", "shop", projects)]),
        place: Place::Elsewhere,
        home: None,
    };
    app.projects_told(there.machine, &list(&["app", "web"]));
    app.projects_told(here.machine, &list(&["api", "app"]));
    assert_eq!(on_machine_of(&app, &here), [["api", "app"], ["api", "app"]]);
    assert_eq!(
        on_machine_of(&app, &there),
        [["app", "web"], ["app", "web"]]
    );

    app.projects_told(there.machine, &list(&["web"]));

    assert_eq!(on_machine_of(&app, &here), [["api", "app"], ["api", "app"]]);
    assert_eq!(on_machine_of(&app, &there), [["web"], ["web"]]);
    assert_eq!(app.spaces.shown().project, here);
    assert!(app.spaces.shown().live.task(id(1)).is_some());
}

#[test]
fn only_the_projects_of_a_machine_without_a_connection_say_so_and_name_it() {
    let (mut app, here, there) = two_machines();
    let number = app.spaces.by_project(&there).unwrap().number;
    app.daemon(number, Update::Lost("gone".to_owned()));
    app.machines[there.machine].waits = Some(Duration::from_secs(12));

    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains("onnection"), "{shown}");
    assert!(!shown.contains("does not answer"), "{shown}");

    app.show(&there);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("No connection to build"), "{shown}");
    app.show(&here);
    assert!(!screen(&mut app, SIZE).contains("onnection"));
}

#[test]
fn a_machine_with_another_version_gets_and_holds_up_nothing_of_another() {
    let (_, here, there) = two_machines();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&asked);
    let daemon = FakeDaemon::start(move |request| {
        requests.lock().unwrap().push(request);
        Some(Response::Pong)
    });
    let other = FakeDaemon::of_another_version();
    let accesses = [(&here, &daemon), (&there, &other)].map(|(of, daemon)| {
        let mut access = daemon.access.clone();
        access.id = of.machine;
        (of.machine, access)
    });
    let (ask, asks) = mpsc::channel();
    let (sender, told) = mpsc::channel();
    let ping = |of: &ProjectKey| Ask::daemon(of.machine, Request::Ping, Then::Tried);
    for of in [&there, &here] {
        ask.send(ping(of)).unwrap();
    }
    drop(ask);

    asker::serve(&Accesses::from(accesses), &asks, &sender);
    drop(sender);

    let answers = told.iter().map(|told| match told {
        Message::Answer(answer) => answer.got.is_ok(),
        other => panic!("{other:?}"),
    });
    let mut answers: Vec<_> = answers.collect();
    answers.sort_unstable();
    assert_eq!(answers, [false, true]);
    assert_eq!(*asked.lock().unwrap(), [Request::Ping]);
}
