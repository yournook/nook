use std::time::Duration;

use nook_protocol::base::samples::{base, refusals};
use nook_protocol::base::{BaseRefusal, BaseUpdated, OnGitHub, WhyNotUpdated};
use nook_protocol::task::TaskState;

use super::*;
use crate::app::Update;
use crate::asker::{Answer, Want};
use crate::fixtures::*;
use crate::theme::Scheme;

const WIDE: (u16, u16) = (140, 34);

fn with(base: Option<BaseStatus>) -> App {
    let mut app = app(Scheme::Plain, like_the_design().0);
    let base = base.map(|base| BaseStatus {
        on_github: base.on_github.map(|on_github| OnGitHub {
            asked_at: SystemTime::now() - Duration::from_secs(130),
            ..on_github
        }),
        ..base
    });
    from_daemon(&mut app, Update::Message(Response::ProjectBase { base }));
    app
}

fn asked(app: &mut App) -> (Request, Then) {
    let Ask { want, then } = app.asks.remove(0);
    assert!(app.asks.is_empty());
    match want {
        Want::Daemon(_, request) => (*request, then),
        other => panic!("the daemon was not asked, but {other:?}"),
    }
}

fn respond(app: &mut App, then: Then, got: Result<Response, &str>) {
    let got = got.map(Got::Response).map_err(str::to_owned);
    app.answered(Answer { then, got });
}

fn first_row(app: &mut App, (width, height): (u16, u16)) -> String {
    let screen = text(&render(app, width, height));
    screen.lines().next().unwrap().to_owned()
}

#[test]
fn the_first_row_says_how_far_the_branch_is_behind() {
    for (is, says) in [
        (
            Some(base(0, 3)),
            "main is 3 commits behind GitHub, as of 2m ago",
        ),
        (
            Some(base(2, 1)),
            "main and GitHub have diverged: 2 here, 1 there, as of 2m ago",
        ),
    ] {
        let row = first_row(&mut with(is), WIDE);
        assert!(row.contains(says), "{row}");
    }
    for is in [None, Some(base(0, 0)), Some(base(2, 0))] {
        let row = first_row(&mut with(is), WIDE);
        assert!(!row.contains("GitHub"), "{row}");
    }
    let row = first_row(&mut with(Some(base(0, 3))), (60, 24));
    assert!(
        !row.contains("behind"),
        "it takes the place of nothing else: {row}"
    );
}

#[test]
fn a_click_on_the_line_and_the_key_update_the_branch() {
    for clicks in [true, false] {
        let mut app = with(Some(base(0, 3)));
        render(&mut app, WIDE.0, WIDE.1);
        if clicks {
            let does = |does: &Does| (*does == UPDATES).then_some(());
            let (place, ()) = app.hits.seen(does)[0];
            click(&mut app, (place.x, place.y));
        } else {
            type_keys(&mut app, "B");
        }
        assert_eq!(app.bottom, Bottom::Message("Update main…".to_owned()));
        let (request, _) = asked(&mut app);
        let project = app.spaces.shown().project.name.clone();
        assert_eq!(request, Request::UpdateBase { project });
    }
}

#[test]
fn the_last_row_says_what_came_of_it() {
    let updated = BaseUpdated {
        branch: "main".to_owned(),
        from: "a".to_owned(),
        to: "b".to_owned(),
        commits: 3,
    };
    let done = Bottom::done("Updated main with 3 commits".to_owned());
    let mut all = vec![(Ok(Response::BaseUpdated(updated)), done)];
    let refused = |refusal: BaseRefusal| {
        // This task is not the chosen one, and no terminal brings GitHub back.
        let helps = match refusal.why {
            WhyNotUpdated::NoAnswer { .. } | WhyNotUpdated::UsedByTask { .. } => "",
            _ => " ! p opens a terminal there.",
        };
        let says = Bottom::Wrong(format!("{refusal}{helps}"));
        (Ok(Response::BaseNotUpdated(refusal)), says)
    };
    all.extend(refusals().into_iter().map(refused));
    all.push((
        Err("no daemon"),
        Bottom::Wrong("The base branch was not updated: no daemon".to_owned()),
    ));
    for (got, says) in all {
        let mut app = with(Some(base(0, 3)));
        type_keys(&mut app, "B");
        let (_, then) = asked(&mut app);
        respond(&mut app, then, got);
        assert_eq!(app.bottom, says);
    }
}

/// Nothing that the person presses could update a diverged one.
#[test]
fn on_the_board_of_a_group_a_diverged_project_comes_after_one_that_can_be_updated() {
    let one = |project| (project, vec![task(1, TaskState::Passed, "", 60)]);
    let mut app = all_in_shop(&[one("app"), one("api")]);
    let on_the_board = app.spaces.on_the_board().into_iter();
    let numbers: Vec<_> = on_the_board.map(|space| space.number).collect();
    let mut tell = |bases: [BaseStatus; 2]| {
        for (number, base) in numbers.iter().zip(bases) {
            let base = Some(base);
            app.daemon(*number, Update::Message(Response::ProjectBase { base }));
        }
        app.space_to_update().number
    };
    assert_eq!(tell([base(2, 1), base(0, 3)]), numbers[1]);
    assert_eq!(tell([base(0, 0), base(2, 1)]), numbers[1]);
    assert_eq!(tell([base(0, 1), base(0, 3)]), numbers[0]);
}

/// Git and GitHub say a part of it.
#[test]
fn what_others_say_cannot_change_the_screen() {
    let refusal = BaseRefusal {
        branch: "main".to_owned(),
        why: WhyNotUpdated::Git {
            said: "one\u{1b}[2J\u{202e}two".to_owned(),
        },
    };
    let mut app = with(Some(base(0, 3)));
    type_keys(&mut app, "B");
    let (_, then) = asked(&mut app);
    respond(&mut app, then, Ok(Response::BaseNotUpdated(refusal)));
    let Bottom::Wrong(says) = &app.bottom else {
        panic!("{:?}", app.bottom);
    };
    assert!(!says.contains(['\u{1b}', '\u{202e}']), "{says:?}");
}
