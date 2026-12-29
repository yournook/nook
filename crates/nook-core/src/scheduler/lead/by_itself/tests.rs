use std::fs;

use nook_test_support::{CountedIssue, FakeGitHub};

use super::super::fixture::{Run, Talks, app, project};
use super::super::issues::tests::{
    another_makes, asked, github, made, reads, reads_with, sends, stops, suggests, task, tasks_of,
};
use super::super::wake::tests::{TWO, exits, is_near, lets, looks, wakes, with};
use super::*;
use crate::lead::event::samples::sample_by_lead;
use crate::lead::protocol::AskedSuggestion;
use crate::project::group::ToGroup;
use crate::task::{TaskId, TaskState, samples};

/// A lead that may add tasks and that answers the message of Nook, in a project that starts none. It has
/// read these issues.
async fn adding(issues: &[CountedIssue]) -> (Talks, FakeGitHub, Run) {
    let (it, github) = with(FromIssues::Add, issues).await;
    let run = wakes(&it).await;
    stops(&it, "app").await;
    it.prompts(&run).await;
    reads(&it, &run).await;
    (it, github, run)
}

fn issues(numbers: impl IntoIterator<Item = u64>) -> Vec<CountedIssue> {
    numbers.into_iter().map(CountedIssue::new).collect()
}

/// What Nook tells the person of a task that the lead has added.
fn added(id: u64, issue: u64) -> String {
    format!("+ task {id} for app · Task of {issue} · queued · from #{issue} · Nothing blocks it.")
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn the_tasks_of_a_woken_lead_are_added_at_once_with_what_they_come_after() {
    let (it, _github, run) = adding(&issues([3, 4, 5, 9])).await;
    another_makes(&it, 9).await;
    let text = reads(&it, &run).await;
    assert!(
        text.contains("\ntask 1 · Fix it · queued · from #9\n"),
        "{text}"
    );
    let mut first = task(3, &[]);
    first.after_tasks = vec![TaskId::new(1).unwrap()];
    let list = asked("call-1", &[first, task(4, &[3])], &[5]);

    let told = suggests(&it, &run, list.clone()).await.unwrap();

    let left = "left out #5: it does not say when it is done".to_owned();
    let said = [
        added(2, 3).replace("queued", "waiting"),
        added(3, 4).replace("queued", "waiting"),
        left,
    ];
    assert!(told.contains("Nook adds its tasks itself"), "{told}");
    assert!(told.ends_with(&said.join("\n")), "{told}");
    assert_eq!(it.show().await.said, said);
    let [_, first, second] = &tasks_of(&it, "app")[..] else {
        panic!("there are three tasks");
    };
    let by_lead = ByLead {
        lead: it.lead.clone(),
        label: "app".to_owned(),
        conversation: 1,
        call: "call-1-3".to_owned(),
        by_itself: true,
    };
    for task in [first, second] {
        assert_eq!(task.by_lead.as_deref(), Some(&by_lead));
    }
    assert_eq!(first.after, [TaskId::new(1).unwrap()]);
    assert_eq!(second.after, [first.id]);

    // The same call once more makes nothing.
    suggests(&it, &run, list).await.unwrap();
    assert_eq!(made(&it), [9, 3, 4]);
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_sixth_task_waits_until_one_of_the_others_has_started_or_is_gone() {
    let (it, _github, run) = adding(&issues(3..=9)).await;
    let first = asked("call-1", &[3, 4, 5].map(|it| task(it, &[])), &[6, 7, 8, 9]);
    suggests(&it, &run, first).await.unwrap();
    assert_eq!(made(&it), [3, 4, 5]);
    // Those of the first list count for the second one.
    reads(&it, &run).await;
    let second = asked("call-2", &[6, 7, 8, 9].map(|it| task(it, &[])), &[]);
    let told = suggests(&it, &run, second).await.unwrap();
    assert_eq!(made(&it), [3, 4, 5, 6, 7]);
    assert!(
        told.contains("Nook adds 6, 7 by itself once it can"),
        "{told}"
    );
    looks(&it).await;
    assert_eq!(made(&it).len(), 5);

    let drops = it
        .app
        .scheduler
        .drop_task(app(), TaskId::new(1).unwrap(), None);
    drops.await.unwrap();
    looks(&it).await;
    assert_eq!(made(&it), [3, 4, 5, 6, 7, 8]);
    // The person can choose what still waits, and that counts for no limit.
    it.ends_turn(&run).await;
    let _there = it.attach().await;
    let told = sends(&it, &run, "7").await;
    assert!(
        told.starts_with("Nook has added task 7 from the issues #9."),
        "{told}"
    );
    assert!(!tasks_of(&it, "app")[6].by_lead.as_ref().unwrap().by_itself);
    let said = it.show().await.said;
    assert!(
        !said.iter().any(|it| it.contains("once it can")),
        "{said:?}"
    );
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn what_is_turned_off_between_the_list_and_its_tasks_is_not_added() {
    let (mut it, _github, run) = adding(&TWO).await;
    is_near(&it, true);
    let list = asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    let told = suggests(&it, &run, list).await.unwrap();
    assert!(
        told.contains("Nook adds 1, 2 by itself once it can"),
        "{told}"
    );
    assert_eq!(made(&it), [0; 0]);
    is_near(&it, false);

    lets(&it, FromIssues::Off).await;
    let said = it.show().await.said;
    assert!(
        !said.iter().any(|it| it.contains("once it can")),
        "{said:?}"
    );
    // Whoever is in the middle of it is refused with the transaction.
    let file = it.app.nook.lead_suggestions(&it.lead, 1);
    let lists: Vec<Suggestion> = plan::read(&file).unwrap();
    let (lead, scheduler) = (it.lead.clone(), it.app.scheduler.clone());
    let makes = scheduler.blocking(move |this| {
        let chosen: Vec<_> = lists[0].tasks.iter().collect();
        let made = this.make(&lead, 1, &lists[0], &chosen, Room::For(5));
        describe(&made.unwrap_err())
    });
    let error = makes.await;
    assert!(error.contains("the person has turned that off"), "{error}");
    // Also if another daemon turns it on again, the list of before is only one to choose from.
    it.kill_daemon().await;
    it.start_daemon().await;
    drop(it.seat().alone().await);
    lets(&it, FromIssues::Add).await;
    looks(&it).await;
    assert_eq!(made(&it), [0; 0]);
}

/// The lead of the group `shop`, whose projects `app` and `api` have the issues #3 to #6. It may add tasks
/// and has read all of them. Both projects start none.
async fn adding_in_shop() -> (Talks, FakeGitHub, Run) {
    let (it, api) = Talks::shop();
    let github = github(&it);
    api.git(&["remote", "add", "origin", FakeGitHub::URL]);
    github.set_counted_issues(&issues(3..=6));
    lets(&it, FromIssues::Add).await;
    let run = wakes(&it).await;
    it.prompts(&run).await;
    for name in ["app", "api"] {
        stops(&it, name).await;
        reads_with(&it, &run, Some(name), None).await.unwrap();
    }
    (it, github, run)
}

/// A list of a task for each of the four issues of the project with this name.
fn four_of(name: &str) -> AskedSuggestion {
    AskedSuggestion {
        project_name: Some(name.to_owned()),
        ..asked(
            &format!("call-{name}"),
            &[3, 4, 5, 6].map(|it| task(it, &[])),
            &[],
        )
    }
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn tasks_in_a_project_that_has_left_the_group_count_for_the_limit() {
    let (it, _github, run) = adding_in_shop().await;
    suggests(&it, &run, four_of("api")).await.unwrap();
    assert_eq!(tasks_of(&it, "api").len(), 4);
    let scheduler = &it.app.scheduler;
    let leaves = scheduler.arrange_project(project("api"), None, Some(ToGroup::None));
    leaves.await.unwrap();
    // Nook ends its program then, and it begins a new conversation.
    it.until_over().await;
    it.app.scheduler.start_project(app()).await.unwrap();
    let run = wakes(&it).await;
    stops(&it, "app").await;
    it.prompts(&run).await;
    reads_with(&it, &run, Some("app"), None).await.unwrap();
    suggests(&it, &run, four_of("app")).await.unwrap();
    assert_eq!(made(&it), [3], "it is the fifth");
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_project_that_cannot_be_read_stops_only_what_depends_on_it() {
    let (it, github, run) = adding_in_shop().await;
    let database = it.app.nook.database(&project("api"));
    fs::write(&database, "this is no database, and long enough to be read").unwrap();
    // Nobody can tell how many wait there.
    let told = suggests(&it, &run, four_of("app")).await.unwrap();
    let trouble =
        "Nook could not add the tasks from #3, #4, #5, #6 by itself, and tries it again: ";
    assert!(told.contains(trouble), "{told}");
    assert_eq!(made(&it), [0; 0]);
    it.ends_turn(&run).await;
    exits(&it, &run).await;

    // The lead still hears of what is new in the other one.
    it.app.scheduler.start_project(app()).await.unwrap();
    github.set_counted_issues(&issues(3..=7));
    wakes(&it).await;
    let said = it.show().await.said;
    assert!(said.iter().any(|it| it.starts_with(trouble)), "{said:?}");
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn the_next_daemon_adds_what_is_left_and_nothing_twice() {
    let (mut it, _github, run) = adding(&TWO).await;
    is_near(&it, true);
    let list = asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    suggests(&it, &run, list).await.unwrap();
    let file = it.app.nook.lead_suggestions(&it.lead, 1);
    let before = fs::read(&file).unwrap();
    // Killed before the first task.
    it.kill_daemon().await;
    it.start_daemon().await;
    drop(it.seat().alone().await);
    looks(&it).await;
    assert_eq!(made(&it), [3, 4]);
    let said = [added(1, 3), added(2, 4)];
    assert!(it.record().said.ends_with(&said), "{:?}", it.record().said);

    // Killed right after the tasks, before anything else was written.
    fs::write(&file, &before).unwrap();
    let mut record = it.record();
    record.said.clear();
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    it.kill_daemon().await;
    it.start_daemon().await;
    drop(it.seat().alone().await);
    looks(&it).await;
    looks(&it).await;
    assert_eq!(made(&it), [3, 4]);
    assert_eq!(it.record().said, said);
}

/// The label of `[github.issues]` and the lead can both be on.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn an_issue_that_somebody_else_makes_a_task_of_meanwhile_gets_no_second_one() {
    let (it, _github, run) = adding(&issues([3, 4, 5])).await;
    is_near(&it, true);
    let list = asked("call-1", &[task(3, &[]), task(4, &[3])], &[5]);
    suggests(&it, &run, list).await.unwrap();
    another_makes(&it, 3).await;
    is_near(&it, false);
    looks(&it).await;
    assert_eq!(made(&it), [3, 4]);
    assert_eq!(
        it.show().await.said,
        [
            "left out #3: it is task 1 already",
            &added(2, 4).replace("queued", "waiting"),
            "left out #5: it does not say when it is done"
        ]
    );
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn an_issue_that_changed_is_left_out_and_one_that_nobody_can_ask_about_waits() {
    let (it, github, run) = adding(&TWO).await;
    is_near(&it, true);
    let list = asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    suggests(&it, &run, list).await.unwrap();
    is_near(&it, false);
    github.fail(Some("no network"));
    looks(&it).await;
    assert_eq!(made(&it), [0; 0]);
    let trouble = "Nook could not add the tasks from #3, #4 by itself, and tries it again: ";
    let said = it.show().await.said;
    assert!(said.iter().any(|it| it.starts_with(trouble)), "{said:?}");

    github.fail(None);
    let changed = CountedIssue {
        body: "It is something else.",
        ..CountedIssue::new(3)
    };
    github.set_counted_issues(&[changed, CountedIssue::new(4)]);
    looks(&it).await;
    assert_eq!(made(&it), [4]);
    let said = it.show().await.said;
    let left = "left out #3: its text changed after the lead read it";
    assert!(said.contains(&left.to_owned()), "{said:?}");
    assert!(!said.iter().any(|it| it.starts_with(trouble)), "{said:?}");
}

/// GitHub answers about the issue and not about who wrote it. That is no "no".
#[tokio::test]
async fn an_issue_of_which_nobody_can_tell_whether_it_counts_waits() {
    let (it, github, run) = adding(&TWO).await;
    is_near(&it, true);
    let list = asked("call-1", &[task(3, &[])], &[4]);
    suggests(&it, &run, list).await.unwrap();
    is_near(&it, false);
    github.hide_permissions(true);
    looks(&it).await;
    assert_eq!(made(&it), [0; 0]);
    let said = it.show().await.said;
    let waits = "Nook cannot add a task from #3 now, and tries it again: ";
    assert!(said.iter().any(|it| it.starts_with(waits)), "{said:?}");
    github.hide_permissions(false);
    looks(&it).await;
    assert_eq!(made(&it), [3]);
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_task_that_would_wait_for_ever_is_refused() {
    let (it, _github, run) = adding(&issues([3, 4, 9])).await;
    another_makes(&it, 9).await;
    reads(&it, &run).await;
    let one = TaskId::new(1).unwrap();
    it.app.scheduler.drop_task(app(), one, None).await.unwrap();
    for id in [1, 7] {
        let mut after = task(3, &[]);
        after.after_tasks = vec![TaskId::new(id).unwrap()];
        let list = asked("call-1", &[after, task(4, &[])], &[]);
        let error = suggests(&it, &run, list).await.unwrap_err();
        let why =
            format!("issue #3: it comes after task {id}, which is not there or cannot be done");
        assert!(error.starts_with(&why), "{error}");
    }
    assert_eq!(made(&it), [9]);
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_task_that_is_refused_leaves_its_room_to_the_next_one() {
    let (it, github, run) = adding(&issues(3..=8)).await;
    let first = asked("call-1", &[3, 4, 5, 6].map(|it| task(it, &[])), &[7, 8]);
    suggests(&it, &run, first).await.unwrap();
    is_near(&it, true);
    reads(&it, &run).await;
    let second = asked("call-2", &[7, 8].map(|it| task(it, &[])), &[]);
    suggests(&it, &run, second).await.unwrap();
    // Somebody says that only now.
    let blocked = CountedIssue {
        blocked_by: &[(9, true)],
        ..CountedIssue::new(7)
    };
    github.set_counted_issues(&[blocked, CountedIssue::new(8)]);
    is_near(&it, false);
    looks(&it).await;
    assert_eq!(made(&it), [3, 4, 5, 6, 8]);
    let left =
        "left out #7: it is blocked by #9, which is open and has no task that can still be done";
    let said = it.show().await.said;
    assert!(said.contains(&left.to_owned()), "{said:?}");
}

/// What the lead has begun goes on also after its program has ended.
#[tokio::test]
async fn a_list_that_waits_goes_on_without_the_program() {
    let (it, _github, run) = adding(&TWO).await;
    is_near(&it, true);
    let list = asked("call-1", &[task(3, &[])], &[4]);
    suggests(&it, &run, list).await.unwrap();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    is_near(&it, false);
    looks(&it).await;
    assert_eq!(made(&it), [3]);
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[test]
fn at_most_five_tasks_of_the_same_lead_that_nobody_asked_for_wait_for_their_start() {
    let home = nook_test_support::TempHome::new();
    let repo = nook_test_support::TestRepo::init(home.path().join("app"));
    repo.write("readme", "app\n").commit("a commit");
    home.register_project("app", repo.path());
    let nook = crate::paths::NookDir::new(home.path().join(".nook"));
    let by = |by_itself| ByLead {
        by_itself,
        lead: LeadKey::Project(app()),
        ..sample_by_lead()
    };
    let task = |by_lead: Option<ByLead>, state, runs| Task {
        by_lead: by_lead.map(Box::new),
        runs,
        ..samples::task(state)
    };
    let waits = || task(Some(by(true)), TaskState::Queued, 1);
    let lead = by(true).lead;
    let allows = |issues, there: &[Task], more| {
        let may = LeadMay {
            issues,
            small_things: true,
        };
        lead_may::set(&nook, &lead, may).unwrap();
        let registry = Registry::load(&nook).unwrap();
        // What a person asks for needs nothing to be turned on, and has no limit.
        for asked in [None, Some(&by(false))] {
            ensure_may_add(&registry, asked, there, more).unwrap();
        }
        ensure_may_add(&registry, Some(&by(true)), there, more).is_ok()
    };
    for issues in [FromIssues::Off, FromIssues::Suggest] {
        assert!(!allows(issues, &[], 1));
    }
    let four = [waits(), waits(), waits(), waits()];
    assert!(allows(FromIssues::Add, &[], 5) && !allows(FromIssues::Add, &[], 6));
    assert!(allows(FromIssues::Add, &four, 1) && !allows(FromIssues::Add, &four, 2));
    let other = ByLead {
        lead: LeadKey::Project("other".parse().unwrap()),
        ..by(true)
    };
    // These count for nothing.
    for free in [
        task(None, TaskState::Queued, 1),
        task(Some(by(false)), TaskState::Queued, 1),
        task(Some(other), TaskState::Queued, 1),
        task(Some(by(true)), TaskState::Running, 1),
        task(Some(by(true)), TaskState::Queued, 2),
    ] {
        let five: Vec<_> = four.iter().cloned().chain([free]).collect();
        assert!(allows(FromIssues::Add, &five, 1), "{:?}", five[4].by_lead);
    }
}
