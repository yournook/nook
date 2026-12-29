//! Tasks that conflict with each other or with the base branch, on their cards and in their details.

use nook_core::by_hand::{ByHand, CommitBy, CommitLine, NewCommit};
use nook_core::conflicts::{About, Conflict, FoundConflicts, LookedTask, NotKnown};
use nook_core::protocol::Response;
use nook_core::task::{TaskId, TaskState};

use super::*;
use crate::app::{App, Update};
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

/// That the task conflicts with the other one, or with `main` if that is 0, in these files.
fn conflict(task: u64, with: u64, files: &[&str]) -> Conflict {
    Conflict {
        task: id(task),
        with: TaskId::new(with),
        files: files.iter().map(|&file| file.to_owned()).collect(),
        more_files: 0,
    }
}

/// What a look 3 minutes ago found about the tasks of [`like_the_design`].
fn found(conflicts: Vec<Conflict>) -> FoundConflicts {
    let (tasks, _) = like_the_design();
    let tasks = { tasks.iter() }.map(|task| LookedTask {
        task: task.id,
        commit: task.commit.clone(),
    });
    FoundConflicts {
        looked_at: Some(now() - Duration::from_mins(3)),
        base: "main".to_owned(),
        tasks: tasks.collect(),
        conflicts,
        not_known: Vec::new(),
    }
}

fn tell(app: &mut App, found: FoundConflicts) {
    from_daemon(app, Update::Message(Response::Conflicts(found)));
}

/// The board of [`like_the_design`] with task 21 selected, after the daemon has told `found`.
fn board(scheme: Scheme, found: FoundConflicts) -> App {
    let (tasks, _) = like_the_design();
    let mut app = app(scheme, tasks);
    tell(&mut app, found);
    app.spaces.shown_mut().select(id(21));
    app.settle_details();
    app
}

/// The same with the details of task 21 open, at what it conflicts with.
fn details(scheme: Scheme, found: FoundConflicts) -> App {
    let mut app = board(scheme, found);
    app.open_details();
    app.settle_details();
    let results = results(app.spaces.shown().live.task(id(21)).unwrap());
    give_results(&mut app, results);
    // The logs of the setup and of the agent are below it.
    press_keys(&mut app, "Gkk");
    app
}

fn one() -> FoundConflicts {
    found(vec![conflict(
        20,
        21,
        &["src/settings.rs", "src/config.rs"],
    )])
}

/// Task 21 with everything that can be said at once.
fn several() -> FoundConflicts {
    let mut found = found(vec![
        conflict(21, 0, &["src/api.rs"]),
        conflict(20, 21, &["src/settings.rs"]),
        Conflict {
            more_files: 12,
            ..conflict(12, 21, &["src/config.rs", "src/config/tests.rs"])
        },
        conflict(18, 0, &["src/auth/login.rs"]),
    ]);
    found.not_known.push(NotKnown {
        about: About::Tasks(id(11), id(21)),
        why: "a file needs a filter".to_owned(),
    });
    found
}

pub(crate) fn conflicts_screens(scheme: Scheme, _: (u16, u16)) -> Vec<(&'static str, App)> {
    vec![
        ("conflicts", board(scheme, one())),
        ("conflicts-several", board(scheme, several())),
        ("conflicts-details", details(scheme, one())),
        ("conflicts-details-several", details(scheme, several())),
    ]
}

/// #644, "Pictures in the tests at 80 and 120 columns"
#[test]
fn the_card_and_the_details_say_what_a_task_conflicts_with() {
    crate::golden::golden_screens(&crate::golden::TWO, conflicts_screens);
}

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// #644, "it goes away in both as soon as a look finds none"
#[test]
fn open_details_follow_what_the_daemon_tells_and_ask_for_nothing() {
    let mut app = details(Scheme::Plain, one());
    app.asks.clear();
    let shown = screen(&mut app);
    assert!(shown.contains("▸ 1 task"), "{shown}");

    tell(&mut app, several());
    let shown = screen(&mut app);
    assert!(shown.contains("▸ main and 2 tasks"), "{shown}");
    assert_eq!(shown.matches("─ conflicts").count(), 1, "{shown}");

    tell(&mut app, found(Vec::new()));
    let shown = screen(&mut app);
    assert!(!shown.contains("conflicts"), "{shown}");
    assert!(app.asks.is_empty(), "{:?}", app.asks);
}

/// #644, "the card shows nothing then, the details say it in one line"
#[test]
fn what_is_not_known_is_only_in_the_details() {
    let nobody_looked = FoundConflicts::default();
    let shown = screen(&mut board(Scheme::Plain, nobody_looked.clone()));
    assert!(!shown.contains("conflicts"), "{shown}");
    assert!(!shown.contains("not known"), "{shown}");

    let shown = screen(&mut details(Scheme::Plain, nobody_looked));
    assert!(shown.contains("▸ not known"), "{shown}");
    assert!(
        shown.contains("conflicts not known: Nook has not looked"),
        "{shown}"
    );
}

/// Its results are read, and what it conflicts with comes with the tasks.
#[test]
fn details_whose_results_are_not_read_yet_say_nothing_about_conflicts() {
    let mut app = board(Scheme::Plain, one());
    app.open_details();
    app.settle_details();
    let shown = screen(&mut app);
    assert!(!shown.contains("1 task"), "{shown}");
}

/// `task` once the daemon has told that it conflicts with these others, or with `main` for 0.
fn conflicts_with(task: &Task, with: &[u64]) -> Task {
    let mut app = app(Scheme::Plain, vec![task.clone()]);
    let others = with.iter().filter(|&&other| other != 0);
    for &other in others.clone() {
        let other = super::task(other, TaskState::Running, "ready", 60);
        put(&mut app, other);
    }
    let conflicts = { with.iter() }.map(|&other| conflict(task.id.get(), other, &["a"]));
    let mut found = found(conflicts.collect());
    found.tasks = { others.map(|&other| (id(other), None)) }
        .chain([(task.id, task.commit.clone())])
        .map(|(task, commit)| LookedTask { task, commit })
        .collect();
    found.tasks.sort_by_key(|looked| looked.task);
    tell(&mut app, found);
    app.spaces.shown().live.task(task.id).unwrap().clone()
}

/// docs/terminal-ui/board.md: whatever a person has to act on comes first.
#[test]
fn a_card_says_first_what_a_person_has_to_act_on() {
    let fitted = |task: &Task, room| crate::card::fit_reason(task, here(), room, true);
    let works = conflicts_with(&task(1, TaskState::Running, "ready", 600), &[23, 25]);
    let both = "conflicts with 23 and 25 · the agent works";
    assert_eq!(fitted(&works, width(both)), both);
    assert_eq!(fitted(&works, width(both) - 1), "conflicts with 23 and 25");
    assert_eq!(fitted(&works, 24), "conflicts with 23 and 25");
    assert_eq!(fitted(&works, 23), "conflicts: 23 and 25");
    assert_eq!(fitted(&works, 15), "conflicts: 23 …");

    let failed = task(1, TaskState::Failed, "test: exit code 1", 60);
    let failed = conflicts_with(&failed, &[0]);
    let both = "test: exit code 1 · conflicts with main";
    assert_eq!(fitted(&failed, width(both)), both);
    assert_eq!(fitted(&failed, width(both) - 1), "test: exit code 1");

    // It can be merged, but not with the new commits in it.
    let passed = |by_hand| Task {
        by_hand,
        ..task(1, TaskState::Passed, "every check passed", 60)
    };
    let line = CommitLine {
        hash: "c1".to_owned(),
        author: "Ada".to_owned(),
        subject: "Correct it".to_owned(),
    };
    let by_you = ByHand {
        commit: line.hash.clone(),
        commits: vec![NewCommit {
            line,
            by: CommitBy::Person,
        }],
        count: 1,
        from_base: false,
        lost: Vec::new(),
        after_run: true,
    };
    let new = conflicts_with(&passed(Some(Box::new(by_you))), &[23]);
    assert!(!new.needs_person());
    let shown = fitted(&new, 200);
    assert!(shown.ends_with(" · conflicts with 23"), "{shown}");
    let ready = conflicts_with(&passed(None), &[23]);
    let shown = fitted(&ready, 200);
    assert!(shown.starts_with("conflicts with 23 · "), "{shown}");
}

/// GitHub finds the same conflict once there is a pull request.
#[test]
fn a_card_does_not_say_the_same_conflict_twice() {
    let review = task(1, TaskState::NeedsReview, "PR #40 conflicts with main", 60);
    let review = conflicts_with(&review, &[0]);
    let shown = crate::card::fit_reason(&review, here(), 200, true);
    assert_eq!(shown.matches("conflicts with main").count(), 1, "{shown}");
}
