//! What the entries of a file mean for the tasks that there are.

use super::*;
use crate::records::queue::Priority;
use crate::records::task::TaskState::{self, Dropped, Failed, Queued, Waiting};
use crate::records::task::samples;

const PLAN: &str = "plans/app.toml";

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

fn entry(name: &str) -> PlannedTask {
    PlannedTask {
        name: Some(name.to_owned()),
        prompt: Some(format!("Do {name}")),
        ..PlannedTask::default()
    }
}

fn unnamed(prompt: &str) -> PlannedTask {
    PlannedTask {
        prompt: Some(prompt.to_owned()),
        ..PlannedTask::default()
    }
}

/// The task `number` in `state`, as it is right after it was created from `entry`.
fn task(number: u64, state: TaskState, entry: &PlannedTask) -> Task {
    Task {
        id: id(number),
        prompt: entry.prompt.clone(),
        priority: entry.priority,
        from_file: Some(Box::new(FromFile {
            path: PLAN.to_owned(),
            round: 1,
            entry: entry.clone(),
        })),
        ..samples::task(state)
    }
}

fn file(again: bool) -> GivenFile {
    GivenFile {
        path: PLAN.to_owned(),
        again,
        is_unclear: false,
        seen: None,
    }
}

fn plan(entries: &[PlannedTask], there: &[Task]) -> FilePlan {
    FilePlan::of(Some(&file(false)), entries, there)
}

/// What happens to which task, with the name in the file.
fn short(plan: &FilePlan) -> Vec<(What, Option<u64>, Option<String>)> {
    let steps = plan.steps().into_iter();
    steps
        .map(|step| (step.what, step.task.map(TaskId::get), step.name))
        .collect()
}

#[expect(clippy::unnecessary_wraps, reason = "each use is one of an Option")]
fn named(name: &str) -> Option<String> {
    Some(name.to_owned())
}

/// The change of the only key of the entry `old` of `task` that `new` has another value for.
#[track_caller]
fn only_change(task: &Task, new: PlannedTask) -> (Key, Option<String>, Option<String>) {
    let plan = FilePlan::of(Some(&file(false)), &[new], [task]);
    let [step] = &plan.steps()[..] else {
        panic!("{plan:?}");
    };
    assert_eq!(step.what, What::Change);
    let [FieldChange { key, from, to }] = &step.fields[..] else {
        panic!("{step:?}");
    };
    (*key, from.clone(), to.clone())
}

#[test]
fn each_key_with_another_value_is_named_with_what_was_there() {
    let old = PlannedTask {
        issue: Some(5),
        after: vec![Needed::Task(id(8))],
        priority: Priority::Low,
        agent: Some("plain".to_owned()),
        scope: vec!["src/**".parse().unwrap(), "*.md".parse().unwrap()],
        branch: Some("feature/x".to_owned()),
        title: Some("Old".parse().unwrap()),
        ..entry("api")
    };
    // By hand, somebody has given it another priority, other tasks to wait for, and another agent
    // since.
    let task = Task {
        after: vec![id(8), id(9)],
        priority: Priority::Urgent,
        agent: Some("chosen".to_owned()),
        ..task(3, Waiting, &old)
    };
    let text = |text: &str| Some(text.to_owned());
    for (new, expected) in [
        (
            PlannedTask {
                prompt: text("Other"),
                ..old.clone()
            },
            (Key::Prompt, text("Do api"), text("Other")),
        ),
        (
            PlannedTask {
                issue: None,
                ..old.clone()
            },
            (Key::Issue, text("#5"), None),
        ),
        (
            PlannedTask {
                after: vec![Needed::Task(id(9))],
                ..old.clone()
            },
            (Key::After, text("8, 9"), text("9")),
        ),
        (
            PlannedTask {
                priority: Priority::Normal,
                ..old.clone()
            },
            (Key::Priority, text("urgent"), text("normal")),
        ),
        (
            PlannedTask {
                agent: None,
                ..old.clone()
            },
            (Key::Agent, text("chosen"), None),
        ),
        (
            PlannedTask {
                scope: vec!["docs/**".parse().unwrap()],
                ..old.clone()
            },
            (Key::Scope, text("src/**, *.md"), text("docs/**")),
        ),
        (
            PlannedTask {
                branch: text("fix/x"),
                ..old.clone()
            },
            (Key::Branch, text("feature/x"), text("fix/x")),
        ),
        (
            PlannedTask {
                title: Some("New".parse().unwrap()),
                ..old.clone()
            },
            (Key::Title, text("Old"), text("New")),
        ),
    ] {
        assert_eq!(only_change(&task, new), expected);
    }
    // What was changed by hand is no difference in the file.
    assert_eq!(plan(&[old], &[task]).steps(), []);
}

#[test]
fn a_task_that_it_waits_for_is_called_as_in_the_file() {
    let (table, api) = (entry("table"), entry("api"));
    let there = [
        task(1, Queued, &table),
        Task {
            after: vec![id(1), id(7)],
            ..task(2, Waiting, &api)
        },
    ];
    let new = PlannedTask {
        after: vec![Needed::Name("table".to_owned())],
        ..api
    };
    let steps = plan(&[table, new], &there).steps();
    let change = &steps[0].fields[0];
    assert_eq!(change.from.as_deref(), Some("\"table\", 7"));
    assert_eq!(change.to.as_deref(), Some("\"table\""));
}

#[test]
fn a_text_that_a_person_wrote_is_named_whenever_it_gets_lost() {
    let old = PlannedTask {
        issue: Some(5),
        ..entry("api")
    };
    let by_hand = Task {
        prompt: Some("By hand".to_owned()),
        has_own_prompt: true,
        ..task(3, Waiting, &old)
    };
    let text = |text: &str| Some(text.to_owned());
    let another_issue = PlannedTask {
        issue: Some(6),
        ..old.clone()
    };
    let with_priority = PlannedTask {
        priority: Priority::Low,
        ..old.clone()
    };
    let with_prompt = PlannedTask {
        prompt: text("Other"),
        ..old
    };

    let lost = (Key::Prompt, text("By hand"), text("Other"));
    assert_eq!(only_change(&by_hand, with_prompt), lost);
    let steps = plan(
        std::slice::from_ref(&another_issue),
        std::slice::from_ref(&by_hand),
    )
    .steps();
    let change = |key, from, to| FieldChange { key, from, to };
    assert_eq!(
        steps[0].fields,
        [
            change(Key::Prompt, text("By hand"), text("Do api")),
            change(Key::Issue, text("#5"), text("#6")),
        ]
    );
    // It stays with anything else that the file says anew.
    let (key, ..) = only_change(&by_hand, with_priority);
    assert_eq!(key, Key::Priority);
    // Nobody wrote the text of this one, so only the issue is another one.
    let as_created = Task {
        has_own_prompt: false,
        ..by_hand
    };
    let (key, ..) = only_change(&as_created, another_issue);
    assert_eq!(key, Key::Issue);
}

#[test]
fn another_name_is_one_task_dropped_and_one_created() {
    let there = [
        task(1, Queued, &entry("table")),
        task(2, Queued, &entry("ui")),
    ];
    let renamed = PlannedTask {
        name: named("view"),
        ..entry("ui")
    };
    let plan = plan(&[entry("table"), renamed], &there);
    assert_eq!(
        short(&plan),
        [
            (What::Create, None, named("view")),
            (What::Drop, Some(2), named("ui")),
        ]
    );
    assert!(!plan.is_new);
    assert_eq!(plan.entries[0], (Some(id(1)), None));
}

#[test]
fn without_a_name_only_the_very_same_entry_is_found_and_each_one_once() {
    let there = [
        task(1, Queued, &unnamed("Lint")),
        task(2, Queued, &unnamed("Lint")),
    ];
    assert_eq!(
        short(&plan(&[unnamed("Lint"), unnamed("Lint")], &there)),
        []
    );
    // One of the two is gone, and another one is new, whatever they have in common.
    let urgent = PlannedTask {
        priority: Priority::Urgent,
        ..unnamed("Lint")
    };
    assert_eq!(
        short(&plan(&[urgent, unnamed("Lint")], &there)),
        [(What::Create, None, None), (What::Drop, Some(2), None)]
    );
    // A name is no less than the prompt.
    let named_now = PlannedTask {
        name: named("lint"),
        ..unnamed("Lint")
    };
    assert_eq!(
        short(&plan(&[named_now], &there[..1])),
        [
            (What::Create, None, named("lint")),
            (What::Drop, Some(1), None)
        ]
    );
}

#[test]
fn only_a_task_that_has_not_started_is_changed_or_dropped() {
    let other = |name: &str| PlannedTask {
        prompt: Some("Other".to_owned()),
        ..entry(name)
    };
    let retried = Task {
        runs: 2,
        ..task(4, Queued, &entry("retried"))
    };
    let there = [
        task(1, Waiting, &entry("waits")),
        task(2, Failed, &entry("failed")),
        task(3, Dropped, &entry("dropped")),
        retried,
    ];
    let names = ["waits", "failed", "dropped", "retried"];

    assert_eq!(
        short(&plan(&names.map(other), &there)),
        [
            (What::Change, Some(1), named("waits")),
            (What::KeepStarted, Some(2), named("failed")),
            (What::KeepClosed, Some(3), named("dropped")),
            (What::KeepStarted, Some(4), named("retried")),
        ]
    );
    // None of them is said to be different if its entry is not.
    assert_eq!(short(&plan(&names.map(entry), &there)), []);
    // Without the entries, nobody has to know of the closed one.
    let gone = plan(&[entry("new")], &there);
    assert_eq!(
        short(&gone),
        [
            (What::Create, None, named("new")),
            (What::Drop, Some(1), named("waits")),
            (What::KeepStarted, Some(2), named("failed")),
            (What::KeepStarted, Some(4), named("retried")),
        ]
    );
}

#[test]
fn only_the_tasks_of_the_same_file_and_of_the_last_time_count() {
    let mut other_file = task(1, Queued, &entry("api"));
    other_file.from_file.as_mut().unwrap().path = "other.toml".to_owned();
    let no_file = Task {
        from_file: None,
        ..task(2, Queued, &entry("api"))
    };
    let there = [other_file, no_file];
    let first = plan(&[entry("api")], &there);
    assert_eq!((first.round, first.is_new), (1, true));
    assert_eq!(short(&first), [(What::Create, None, named("api"))]);

    let mut second = task(4, Queued, &entry("api"));
    second.from_file.as_mut().unwrap().round = 2;
    let there = [task(3, Queued, &entry("api")), second];
    let changed = PlannedTask {
        priority: Priority::Low,
        ..entry("api")
    };
    let found = plan(std::slice::from_ref(&changed), &there);
    assert_eq!((found.round, found.is_new), (2, false));
    assert_eq!(short(&found), [(What::Change, Some(4), named("api"))]);

    let again = FilePlan::of(Some(&file(true)), &[changed], &there);
    assert_eq!((again.round, again.is_new), (3, true));
    assert_eq!(short(&again), [(What::Create, None, named("api"))]);

    let without = FilePlan::of(None, &[entry("api")], &there);
    assert!(without.is_new);
    assert_eq!(short(&without), [(What::Create, None, named("api"))]);
}

#[test]
fn a_new_task_is_called_after_its_title_its_prompt_or_its_issue() {
    let title = |entry: PlannedTask| plan(&[entry], &[]).steps()[0].title.clone();
    let prompt = unnamed("\n  Fix it \nnow");
    let titled = PlannedTask {
        title: Some("Repair".parse().unwrap()),
        ..prompt.clone()
    };
    let issue = PlannedTask {
        issue: Some(52),
        ..PlannedTask::default()
    };
    assert_eq!(title(titled), "Repair");
    assert_eq!(title(prompt), "Fix it");
    assert_eq!(title(issue), "issue #52");
    // One that is there has the title that it has everywhere.
    let gone = plan(&[entry("new")], &[task(1, Queued, &entry("api"))]);
    assert_eq!(gone.gone[0].title, "Do api");
}

#[test]
fn a_branch_is_free_if_its_task_is_dropped_or_gets_another_one() {
    let issue = |number| PlannedTask {
        issue: Some(number),
        ..entry("issue")
    };
    let with_branch = |name: &str, branch: &str| PlannedTask {
        branch: Some(branch.to_owned()),
        ..entry(name)
    };
    let there = [
        task(1, Queued, &entry("gone")),
        task(2, Failed, &entry("started")),
        task(3, Queued, &with_branch("renamed", "a")),
        task(4, Queued, &issue(1)),
        task(5, Queued, &entry("same")),
        task(6, Queued, &with_branch("fixed", "c")),
    ];
    // The branch of the last one has nothing to do with its issue.
    let fixed = PlannedTask {
        issue: Some(7),
        ..with_branch("fixed", "c")
    };
    let entries = [
        with_branch("renamed", "b"),
        issue(2),
        entry("same"),
        fixed,
        entry("new"),
    ];
    let plan = plan(&entries, &there);
    let frees = (1..=7).filter(|&task| plan.frees_branch(id(task), &entries));
    assert_eq!(frees.collect::<Vec<_>>(), [1, 3, 4]);
}
