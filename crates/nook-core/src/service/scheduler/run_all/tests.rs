//! Giving a file again in the daemon, where everything in it is applied or nothing is.

use nook_protocol::dependency::{Blocker, BlockerStatus};
use nook_protocol::event::{Event, Replanned, Retry};

use super::*;
use crate::records::issue::known::IssueRef;
use crate::records::prompt::LONGEST_TEXT;
use crate::records::queue::Priority;
use crate::records::queue::Reschedule;
use crate::records::status::TaskReport;
use crate::records::store::fixture::{change, created};
use crate::records::task::TaskState::{
    self, Cleaned, Dropped, Failed, Passed, Preparing, Queued, Waiting,
};
use crate::repository::branch;
use crate::run::start::event::samples::sample_conflict;
use crate::service::file_plan::{FieldChange, FromFile, What};
use crate::service::scheduler::fixture::{App, DO_NOTHING, was_woken};
use crate::service::task_file::TaskFile;

mod by_hand;

#[test]
fn a_task_is_created_after_those_that_it_needs_and_otherwise_as_in_the_list() {
    let order = |needs: &[&[usize]]| {
        let needs: Vec<_> = needs.iter().map(|on| on.to_vec()).collect();
        // The one at the place 4 is there already.
        creation_order(&needs, |place| place == 4)
    };
    assert_eq!(order(&[&[], &[0], &[]]), [0, 1, 2]);
    assert_eq!(order(&[&[2, 3], &[], &[3], &[]]), [1, 3, 2, 0]);
    assert_eq!(order(&[&[1], &[4], &[], &[], &[2]]), [1, 0, 2, 3]);
    // The first two need each other.
    assert_eq!(order(&[&[1], &[0], &[3], &[]]), [3, 2, 0, 1]);
}

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

#[tokio::test]
async fn only_tasks_that_are_created_make_a_database() {
    let app = App::new(DO_NOTHING);
    let database = app.nook.database(&app.project);
    let ask = async |text: &str, only_check| {
        let tasks = TaskFile::parse(text).tasks;
        let asked = app
            .scheduler
            .request_all(app.project.clone(), tasks, only_check, None);
        asked.await.unwrap()
    };
    // Each is told with the number that it would have.
    assert_eq!(numbers(ask(PLAN, true).await), [1, 2]);
    assert!(!database.exists());
    let wrong = PLAN.replace("after =", "agent = \"nobody\"\nafter =");
    let refused = ask(&wrong, false).await;
    assert!(!database.exists(), "{refused:?}");

    assert_eq!(numbers(ask(PLAN, false).await), [1, 2]);
    assert_eq!(app.open_store().tasks().unwrap().len(), 2);
}

#[tokio::test]
async fn a_task_of_a_list_gets_no_branch_below_one_that_the_list_names() {
    let app = App::new(DO_NOTHING);
    // The first one comes before those that name a branch, and is not in the way of them either.
    let list = r#"
[[task]]
prompt = "A"
[[task]]
prompt = "B"
branch = "nook"
[[task]]
prompt = "C"
branch = "nook-1"
[[task]]
prompt = "D"
"#;
    let tasks = TaskFile::parse(list).tasks;
    let asked = app
        .scheduler
        .request_all(app.project.clone(), tasks, true, None);
    let Response::TasksRequested { tasks } = asked.await.unwrap() else {
        panic!("the list is refused");
    };
    let branches: Vec<_> = tasks.iter().map(|it| it.task.branch.as_str()).collect();
    assert_eq!(branches, ["nook-1-2", "nook", "nook-1", "nook-4"]);
}

#[tokio::test]
async fn a_file_opens_the_store_before_it_locks_what_all_projects_share() {
    let app = App::new(DO_NOTHING);
    app.opens_the_store_before_it_locks(|scheduler| {
        let tasks = TaskFile::parse(PLAN).tasks;
        let created = scheduler.request_all_now(&app.project, &tasks, false, None);
        assert_eq!(numbers(created.unwrap()), [1, 2]);
    });
}

/// The tasks 2 and 3.
const PLAN: &str = r#"
[[task]]
name = "table"
prompt = "Add the table"

[[task]]
name = "api"
prompt = "Use the table"
after = ["table"]
"#;

/// The only slot is in use by task 1, which is only recorded, so nothing runs.
struct Fixture {
    app: App,
}

impl Fixture {
    fn new() -> Self {
        let other = "[[agent]]\nname = \"other\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n";
        let app = App::new(&format!("max_parallel = 1\n{DO_NOTHING}{other}"));
        let fixture = Self { app };
        fixture.add(Preparing, &[]);
        fixture
    }

    /// With the tasks of [`PLAN`].
    async fn with_plan() -> Self {
        let fixture = Self::new();
        assert_eq!(fixture.create(PLAN).await, [2, 3]);
        fixture
    }

    /// Adds a task that is not from a file.
    fn add(&self, state: TaskState, after: &[u64]) {
        let init = |task: TaskId| nook_protocol::event::TaskCreated {
            state,
            after: after.iter().map(|&number| id(number)).collect(),
            prompt: Some(format!("the prompt of {task}")),
            ..created(&format!("nook/{task}"))
        };
        self.app.open_store().create_task(init).unwrap();
    }

    fn move_to(&self, number: u64, to: TaskState) {
        let change = change(self.task(number).state, to, "test");
        let mut store = self.app.open_store();
        store.change_state(id(number), change).unwrap();
    }

    /// Lets the task `number`, which has failed, wait to run again.
    fn retry(&self, number: u64) {
        let mut again = change(Failed, Waiting, "retry");
        again.retry = Some(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        });
        let mut store = self.app.open_store();
        store.change_state(id(number), again).unwrap();
    }

    async fn reschedule(&self, number: u64, change: Reschedule) {
        let App {
            scheduler, project, ..
        } = &self.app;
        let changed = scheduler.change_task(project.clone(), id(number), change);
        changed.await.unwrap();
    }

    fn task(&self, number: u64) -> Task {
        self.app.open_store().task(id(number)).unwrap()
    }

    fn states(&self) -> Vec<TaskState> {
        let tasks = self.app.open_store().tasks().unwrap();
        tasks.iter().skip(1).map(|task| task.state).collect()
    }

    fn after(&self, number: u64) -> Vec<u64> {
        self.task(number)
            .after
            .into_iter()
            .map(TaskId::get)
            .collect()
    }

    fn last_seq(&self) -> u64 {
        self.app.open_store().last_seq().unwrap()
    }

    async fn request(&self, text: &str, only_check: bool, file: Option<GivenFile>) -> Response {
        let parsed = TaskFile::parse(text);
        assert!(parsed.is_valid(), "{text}");
        let App {
            scheduler, project, ..
        } = &self.app;
        let response = scheduler.request_all(project.clone(), parsed.tasks, only_check, file);
        response.await.unwrap()
    }

    /// Gives the file `text`, whose difference the user has `seen`.
    async fn give(&self, text: &str, seen: Option<Vec<Step>>) -> Response {
        let file = GivenFile {
            path: "plan.toml".to_owned(),
            again: false,
            is_unclear: false,
            seen,
        };
        self.request(text, false, Some(file)).await
    }

    /// The numbers of the tasks that are created from the file `text`, which is new.
    async fn create(&self, text: &str) -> Vec<u64> {
        numbers(self.give(text, None).await)
    }

    async fn differs(&self, text: &str) -> Vec<Step> {
        let before = self.last_seq();
        let response = self.give(text, None).await;
        let Response::FileDiffers { difference, .. } = response else {
            panic!("{response:?}");
        };
        assert_eq!(self.last_seq(), before);
        difference
    }

    /// Shows what is different in `text` and applies it. Returns the numbers of the tasks that
    /// were created, and of those that were changed or dropped.
    async fn apply(&self, text: &str) -> (Vec<u64>, Vec<u64>) {
        let seen = self.differs(text).await;
        let response = self.give(text, Some(seen)).await;
        let Response::FileApplied { created, changed } = response else {
            panic!("{response:?}");
        };
        for told in created.iter().chain(&changed) {
            let task = self.task(told.task.id.get());
            assert_eq!(told.title, task.title());
            assert_eq!(told.task, task.into());
        }
        // Everything is as the file says now, so nothing is left to do.
        let left = self.differs(text).await;
        let kept = |step: &Step| matches!(step.what, What::KeepStarted | What::KeepClosed);
        assert!(left.iter().all(kept), "{left:?}");
        let ids = |tasks: Vec<RequestedTask>| tasks.iter().map(|it| it.task.id.get()).collect();
        (ids(created), ids(changed))
    }

    /// Each mistake for which `text` is refused, with its line. Nothing is changed.
    async fn refused(&self, text: &str) -> Vec<String> {
        let before = self.last_seq();
        let response = self.give(text, None).await;
        let Response::FileRefused { mistakes } = response else {
            panic!("{response:?}");
        };
        assert_eq!(self.last_seq(), before);
        let mistakes = TaskFile::parse(text).mistakes(mistakes).into_iter();
        mistakes
            .map(|mistake| format!("{}: {}", mistake.line, mistake.message))
            .collect()
    }
}

#[track_caller]
fn numbers(response: Response) -> Vec<u64> {
    let Response::TasksRequested { tasks } = response else {
        panic!("{response:?}");
    };
    tasks.iter().map(|it| it.task.id.get()).collect()
}

fn short(difference: &[Step]) -> Vec<(What, Option<u64>)> {
    let steps = difference.iter();
    steps
        .map(|step| (step.what, step.task.map(TaskId::get)))
        .collect()
}

#[tokio::test]
async fn everything_that_the_file_says_anew_about_a_task_is_applied_to_it() {
    let fixture = Fixture::with_plan().await;
    let changed = r#"
[[task]]
name = "table"
prompt = "Add the table"

[[task]]
name = "api"
prompt = "Use both tables"
after = [1]
priority = "urgent"
agent = "other"
scope = ["src/**"]
branch = "feature/api"
title = "The API"
"#;

    assert_eq!(fixture.apply(changed).await, (vec![], vec![3]));

    let task = fixture.task(3);
    assert_eq!(task.prompt.as_deref(), Some("Use both tables"));
    assert_eq!(fixture.after(3), [1]);
    assert_eq!(task.priority, Priority::Urgent);
    assert_eq!(task.scope, ["src/**".parse().unwrap()]);
    assert_eq!(task.branch, "feature/api");
    let App { nook, project, .. } = &fixture.app;
    let branch = branch::parse(&fixture.app.repo.path().join(".git"), "feature/api").unwrap();
    assert_eq!(task.worktree, nook.task_worktree(project, &branch));
    assert_eq!(task.title(), "The API");
    assert_eq!(task.state, Waiting);
    // The agent gets the same from the history of the task.
    let history = fixture.app.open_store().history(id(3)).unwrap();
    assert_eq!(history.agent(), Some("other"));
    assert_eq!(history.scope, task.scope);
    let runs = history.agent_runs.iter().map(|run| run.prompt.as_deref());
    assert_eq!(runs.collect::<Vec<_>>(), [Some("Use both tables")]);
    assert_eq!(history.undelivered.prompts(), ["Use both tables"]);

    // And back again: no branch is named, so it gets one of its own.
    assert_eq!(fixture.apply(PLAN).await, (vec![], vec![3]));
    let task = fixture.task(3);
    assert_eq!(
        (task.branch.as_str(), task.title()),
        ("nook/3", "Use the table".to_owned())
    );
    assert_eq!(fixture.after(3), [2]);
    assert_eq!((task.priority, task.scope), (Priority::Normal, Vec::new()));
    let history = fixture.app.open_store().history(id(3)).unwrap();
    assert_eq!(history.agent(), Some("fake"));
}

#[tokio::test]
async fn what_the_file_does_not_say_anew_stays_as_a_person_set_it() {
    let fixture = Fixture::with_plan().await;
    fixture.add(Queued, &[]);
    let by_hand = Reschedule {
        priority: Some(Priority::Low),
        after: vec![id(4)],
        not_after: Vec::new(),
        agent: Some("other".to_owned()),
    };
    fixture.reschedule(3, by_hand).await;
    let before = fixture.task(3);

    let changed = PLAN.replace("Use the table", "Use it");
    fixture.apply(&changed).await;

    let task = fixture.task(3);
    assert_eq!(task.prompt.as_deref(), Some("Use it"));
    assert_eq!((task.priority, &task.after), (Priority::Low, &before.after));
    assert_eq!(
        (&task.branch, &task.worktree),
        (&before.branch, &before.worktree)
    );
    let history = fixture.app.open_store().history(id(3)).unwrap();
    assert_eq!(history.agent(), Some("other"));

    // The user hears what the task has now, and not what the file said before, also about one that
    // has started.
    let field = |key, from: &str, to: Option<&str>| FieldChange {
        key,
        from: Some(from.to_owned()),
        to: to.map(str::to_owned),
    };
    let changed = changed.replace("after = [\"table\"]", "agent = \"fake\"");
    for what in [What::Change, What::KeepStarted] {
        let step = &fixture.differs(&changed).await[0];
        assert_eq!(step.what, what);
        assert_eq!(
            step.fields,
            [
                field(Key::After, "\"table\", 4", None),
                field(Key::Agent, "other", Some("fake")),
            ]
        );
        fixture.move_to(3, Preparing);
    }
}

#[tokio::test]
async fn tasks_are_created_dropped_and_wait_for_each_other_in_one_step() {
    let fixture = Fixture::with_plan().await;
    // `table` has another name, so it is another task. `api` waits for the new one, which gets a
    // higher number, and `ui` for both.
    let changed = r#"
[[task]]
name = "ui"
prompt = "Show it"
after = ["api", "schema"]
[[task]]
name = "api"
prompt = "Use the table"
after = ["schema"]
[[task]]
name = "schema"
prompt = "Add the table"
"#;
    let difference = fixture.differs(changed).await;
    assert_eq!(
        short(&difference),
        [
            (What::Create, None),
            (What::Change, Some(3)),
            (What::Create, None),
            (What::Drop, Some(2)),
        ]
    );
    assert_eq!(fixture.apply(changed).await, (vec![5, 4], vec![3, 2]));
    assert_eq!(fixture.states(), [Dropped, Waiting, Queued, Waiting]);
    assert_eq!((fixture.after(3), fixture.after(5)), (vec![4], vec![3, 4]));
    assert_eq!(fixture.task(4).reason, "waiting for one of 1 slots");
    assert_eq!(
        fixture.task(2).reason,
        "dropped by the user, because plan.toml does not have it anymore"
    );
    assert!(!was_woken(&fixture.app.scheduler).await);

    // With the old name, it is a new task and not the dropped one.
    assert_eq!(fixture.apply(PLAN).await, (vec![6], vec![3, 4, 5]));
    assert_eq!(fixture.after(3), [6]);
}

#[tokio::test]
async fn a_task_that_needs_nothing_open_anymore_starts_at_once() {
    let fixture = Fixture::with_plan().await;
    fixture.move_to(1, Failed);
    fixture.add(Passed, &[]);
    let changed = "[[task]]\nname = \"api\"\nprompt = \"Use the table\"\nafter = [4]\n\
                   [[task]]\nname = \"new\"\nprompt = \"New\"\nafter = [4]\nbranch = \"new\"\n";
    let seen = fixture.differs(changed).await;
    let response = fixture.give(changed, Some(seen)).await;
    assert!(matches!(response, Response::FileApplied { .. }));
    for task in [3, 5] {
        assert_eq!(fixture.app.end(id(task)).await.runs, 1);
    }
}

#[tokio::test]
async fn a_task_that_has_started_is_listed_and_stays_as_it_is() {
    let fixture = Fixture::with_plan().await;
    fixture.move_to(2, Preparing);
    fixture.move_to(2, Failed);
    let events = || fixture.app.open_store().events(id(2)).unwrap();
    let before = events();
    let changed = PLAN.replace("Add the table", "Add no table");
    let changed = changed.replace("Use the table", "Use none");

    let difference = fixture.differs(&changed).await;
    assert_eq!(
        short(&difference),
        [(What::KeepStarted, Some(2)), (What::Change, Some(3))]
    );
    assert_eq!(difference[0].fields.len(), 1);
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![3]));
    assert_eq!(events(), before);

    // It waits to run again, which is no reason to change it.
    fixture.retry(2);
    let waits = events();
    let without = "[[task]]\nname = \"api\"\nprompt = \"Alone\"\n";
    let difference = fixture.differs(without).await;
    assert_eq!(
        short(&difference),
        [(What::Change, Some(3)), (What::KeepStarted, Some(2))]
    );
    fixture.apply(without).await;
    assert_eq!(events(), waits);
}

#[tokio::test]
async fn nothing_changes_before_the_user_has_seen_just_what_is_different_now() {
    let fixture = Fixture::with_plan().await;
    let changed = PLAN.replace("Use the table", "Use it");
    let seen = fixture.differs(&changed).await;
    let file = |seen| GivenFile {
        path: "plan.toml".to_owned(),
        again: false,
        is_unclear: false,
        seen,
    };

    // It only asks what would happen.
    let before = fixture.last_seq();
    let checked = fixture.request(&changed, true, Some(file(Some(seen.clone()))));
    let shown = Response::FileDiffers {
        difference: seen.clone(),
        closed_issues: Vec::new(),
    };
    assert_eq!(checked.await, shown);
    // The file was changed again since.
    let other = PLAN.replace("Use the table", "Use both");
    let response = fixture.give(&other, Some(seen.clone())).await;
    assert!(matches!(response, Response::FileDiffers { .. }));
    assert_eq!(fixture.last_seq(), before);

    // The task has started between the question and the answer.
    fixture.move_to(2, Dropped);
    fixture
        .reschedule(
            3,
            Reschedule {
                not_after: vec![id(2)],
                ..Reschedule::default()
            },
        )
        .await;
    fixture.move_to(3, Preparing);
    let before = fixture.last_seq();
    let response = fixture.give(&changed, Some(seen)).await;
    let Response::FileDiffers { difference, .. } = response else {
        panic!("{response:?}");
    };
    assert_eq!(short(&difference), [(What::KeepStarted, Some(3))]);
    assert_eq!(fixture.last_seq(), before);
}

#[tokio::test]
async fn of_two_clients_only_one_creates_or_changes_the_tasks() {
    let fixture = Fixture::new();
    let nothing_left = Response::FileDiffers {
        difference: Vec::new(),
        closed_issues: Vec::new(),
    };
    let (first, second) = tokio::join!(fixture.give(PLAN, None), fixture.give(PLAN, None));
    // Either can be first.
    let (created, other) = if first == nothing_left {
        (second, first)
    } else {
        (first, second)
    };
    assert_eq!(numbers(created), [2, 3]);
    assert_eq!(other, nothing_left);

    let changed = PLAN.replace("table", "schema");
    let seen = Some(fixture.differs(&changed).await);
    let (first, second) = tokio::join!(
        fixture.give(&changed, seen.clone()),
        fixture.give(&changed, seen)
    );
    let (applied, other) = if first == nothing_left {
        (second, first)
    } else {
        (first, second)
    };
    assert!(matches!(applied, Response::FileApplied { .. }));
    assert_eq!(other, nothing_left);
    assert_eq!(fixture.states(), [Dropped, Waiting, Queued]);
}

#[tokio::test]
async fn every_mistake_is_told_and_nothing_is_changed() {
    let fixture = Fixture::with_plan().await;
    let wrong = r#"[[task]]
name = "api"
prompt = " "
after = ["tabel", 9]
agent = "nobody"
[[task]]
name = "new"
prompt = "New"
branch = "nook/1"
"#;
    assert_eq!(
        fixture.refused(wrong).await,
        [
            "3: the prompt is empty",
            "4: no task has the name \"tabel\"; one that exists already is named by its number, \
             without quotes",
            "4: no task 9",
            "5: no agent named \"nobody\", only \"fake\", \"other\", in nook.toml and \
             ~/.nook/nook.toml",
            "9: the branch \"nook/1\" is already used by task 1",
        ]
    );
    // Also if the user agrees to it, and if the task with the mistake has started.
    let seen = PLAN.replace("[\"table\"]", "[9]");
    fixture.move_to(2, Dropped);
    let response = fixture.give(&seen, Some(Vec::new())).await;
    assert!(matches!(response, Response::FileRefused { .. }));
}

#[tokio::test]
async fn a_prompt_that_no_agent_can_get_is_a_mistake_of_its_entry_only() {
    let fixture = Fixture::new();
    let plan = "[[task]]\nname = \"a\"\nprompt = \"A\"\n[[task]]\nname = \"b\"\nprompt = \"B\"\n";
    let long = "x".repeat(LONGEST_TEXT + 1);
    let too_long = plan.replace("\"B\"", &format!("{long:?}"));
    let why = "the text is too long: it has 121 KiB, and an agent can get 120 KiB; put it in a \
               file of the repository and name that";
    let mistakes = [format!("6: {why}")];
    let mistake = Mistake {
        task: 1,
        field: Field::Prompt,
        message: why.to_owned(),
    };
    let refused = fixture.give(&too_long, None).await;
    let expected = vec![mistake];
    assert!(matches!(refused, Response::TasksRefused { mistakes } if mistakes == expected));

    // Also once the tasks are there.
    let longest = plan.replace("\"B\"", &format!("{:?}", &long[1..]));
    fixture.create(&longest).await;
    assert_eq!(fixture.refused(&too_long).await, mistakes);
    assert_eq!(fixture.task(3).prompt.as_deref(), Some(&long[1..]));
}

#[tokio::test]
async fn a_prompt_that_stays_as_it_is_does_not_keep_another_change_away() {
    let fixture = Fixture::new();
    let long = "x".repeat(LONGEST_TEXT + 1);
    let plan = "[[task]]\nname = \"a\"\nprompt = \"A\"\n";
    fixture.create(plan).await;
    // As a Nook made it that did not look at the length.
    let plan = plan.replace("\"A\"", &format!("{long:?}"));
    let entry = TaskFile::parse(&plan).tasks.remove(0);
    let mut store = fixture.app.open_store();
    let task = store.task(id(2)).unwrap();
    let from_file = task
        .from_file
        .clone()
        .map(|from| Box::new(FromFile { entry, ..*from }));
    let replanned = Replanned {
        from_file,
        prompt: Some(long.clone()),
        ..Replanned::without_file(&task)
    };
    let event = Event::Replanned(Box::new(replanned));
    store.record_if(id(2), vec![event], |_| true).unwrap();

    let changed = plan.replace("name", "priority = \"urgent\"\nname");
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![2]));
    assert_eq!(fixture.task(2).prompt, Some(long));
}

#[tokio::test]
async fn an_entry_that_is_as_before_is_not_checked_again() {
    let fixture = Fixture::new();
    let plan = "[[task]]\nname = \"a\"\nprompt = \"A\"\nagent = \"other\"\nbranch = \"a\"\n\
                [[task]]\nname = \"b\"\nprompt = \"B\"\n";
    fixture.create(plan).await;
    // Its agent is not there anymore, and somebody made its branch. Neither is new in the file.
    let repo = &fixture.app.repo;
    repo.write_nook_toml(&format!("max_parallel = 1\n{DO_NOTHING}"));
    repo.commit("only one agent");
    repo.git(&["branch", "a"]);
    let changed = plan.replace("prompt = \"B\"", "prompt = \"C\"");
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![3]));

    // Nothing happens to one that has started either, whatever the file says about it.
    fixture.move_to(2, Preparing);
    let changed = plan
        .replace("prompt = \"A\"", "prompt = \"Z\"")
        .replace("prompt = \"B\"", "prompt = \"D\"");
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![3]));
}

#[tokio::test]
async fn a_task_that_was_put_back_before_it_started_is_still_changed() {
    let fixture = Fixture::with_plan().await;
    fixture.move_to(3, Preparing);
    let mut store = fixture.app.open_store();
    store
        .record_start_conflict(id(3), sample_conflict())
        .unwrap();
    let changed = PLAN.replace("Use the table", "Use it");
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![3]));
    assert_eq!(fixture.task(3).prompt.as_deref(), Some("Use it"));
}

#[tokio::test]
async fn a_task_that_would_wait_for_a_dropped_one_is_named_and_nothing_is_changed() {
    let fixture = Fixture::with_plan().await;
    // One that is not from the file waits for `table`, and another one behind it.
    fixture.add(Waiting, &[2]);
    fixture.add(Waiting, &[4]);
    let without = "[[task]]\nname = \"api\"\nprompt = \"Use the table\"\n";
    let dropped = "which is dropped because the file does not have it anymore";
    let outside = format!(
        "1: task 4, which is not from this file, would never start, because it waits for task 2, \
         {dropped}; run `nook task change 4 --not-after 2` first"
    );
    assert_eq!(fixture.refused(without).await, [outside.as_str()]);
    // What the file says about its own counts. A number is no other way around that.
    let by_number = format!("{without}after = [2]\n");
    let own = format!(
        "4: this task would never start, because it waits for task 2, {dropped}; take it out of \
         `after`"
    );
    assert_eq!(fixture.refused(&by_number).await, [outside, own]);

    // It does what the message says.
    let not_after = Reschedule {
        not_after: vec![id(2)],
        ..Reschedule::default()
    };
    fixture.reschedule(4, not_after).await;
    assert_eq!(fixture.apply(without).await, (vec![], vec![3, 2]));
    assert_eq!(fixture.states(), [Dropped, Queued, Queued, Waiting]);
}

#[tokio::test]
async fn a_task_whose_issue_is_blocked_by_that_of_a_dropped_one_can_only_be_helped_on_github() {
    let fixture = Fixture::with_plan().await;
    let init = |task: TaskId| nook_protocol::event::TaskCreated {
        state: Waiting,
        blocked_by: vec![Blocker {
            issue: IssueRef {
                repository: None,
                number: 52,
            },
            status: BlockerStatus::Task { task: id(2) },
        }],
        ..created(&format!("nook/{task}"))
    };
    fixture.app.open_store().create_task(init).unwrap();
    let without = "[[task]]\nname = \"api\"\nprompt = \"Use the table\"\n";
    let refused = fixture.refused(without).await;
    let says = "it does so because #52 blocks its issue, so remove that on GitHub first";
    assert!(refused[0].ends_with(says), "{refused:?}");
}

#[tokio::test]
async fn a_started_task_that_waits_to_run_again_does_not_get_stuck_either() {
    let fixture = Fixture::with_plan().await;
    fixture.move_to(3, Failed);
    // As long as nobody wants it to run again, it waits for nothing.
    let without = "[[task]]\nname = \"api\"\nprompt = \"Use the table\"\n";
    let difference = fixture.differs(without).await;
    let expected = [(What::KeepStarted, Some(3)), (What::Drop, Some(2))];
    assert_eq!(short(&difference), expected);
    fixture.retry(3);
    // The file takes the dependency away too, but it does not change a task that has started.
    for after in ["", "after = [2]\n"] {
        let without = format!("[[task]]\nname = \"api\"\nprompt = \"Use the table\"\n{after}");
        let refused = fixture.refused(&without).await;
        assert_eq!(refused.len(), 1);
        let says = "this task would never start, because it waits for task 2, which is dropped \
                    because the file does not have it anymore; run `nook task change 3 \
                    --not-after 2` first";
        assert!(refused[0].ends_with(says), "{refused:?}");
    }
}

#[tokio::test]
async fn a_task_cannot_begin_to_wait_for_what_never_comes() {
    let fixture = Fixture::with_plan().await;
    fixture.add(Cleaned, &[]);
    fixture.add(Waiting, &[4]);
    for (after, says) in [
        ("4", "task 4, which is cleaned"),
        ("5", "task 5, which is stuck itself behind another one"),
    ] {
        let changed = PLAN.replace("[\"table\"]", &format!("[\"table\", {after}]"));
        assert_eq!(
            fixture.refused(&changed).await,
            [format!(
                "9: this task would never start, because it waits for {says}; take it out of \
                 `after`"
            )]
        );
    }

    // For a file that is new, the list shows what each task waits for, and the user decides.
    let new = "[[task]]\nprompt = \"New\"\nafter = [4]\n";
    assert_eq!(numbers(fixture.request(new, false, None).await), [6]);

    // Who waited for a dropped one before still does, also if the file changes something else.
    fixture.move_to(2, Dropped);
    let changed = PLAN.replace("Use the table", "Use it");
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![3]));
    assert_eq!(fixture.after(3), [2]);
    assert_eq!(fixture.task(3).stuck_behind().len(), 1);
}

#[tokio::test]
async fn a_circle_is_refused_also_if_it_goes_through_a_task_outside_of_the_file() {
    let fixture = Fixture::with_plan().await;
    fixture.add(Waiting, &[3]);
    let through = PLAN.replace("Add the table\"", "Add the table\"\nafter = [4]");
    assert_eq!(
        fixture.refused(&through).await,
        [
            "5: the tasks would wait for each other in a circle: \"table\" needs task 4 needs \
             \"api\" needs \"table\""
        ]
    );
    // A new task in the circle has no number that the user could know.
    let new = PLAN.replace("[\"table\"]", "[\"new\"]")
        + "[[task]]\nname = \"new\"\nprompt = \"New\"\nafter = [4]\n";
    assert_eq!(
        fixture.refused(&new).await,
        [
            "9: the tasks would wait for each other in a circle: \"api\" needs \"new\" needs task \
             4 needs \"api\""
        ]
    );

    // A person has made `table` wait for task 4 by hand, so that is not in its entry.
    let fixture = Fixture::new();
    let alone = PLAN.replace("after = [\"table\"]\n", "");
    fixture.create(&alone).await;
    fixture.add(Waiting, &[3]);
    let by_hand = Reschedule {
        after: vec![id(4)],
        ..Reschedule::default()
    };
    fixture.reschedule(2, by_hand).await;
    assert_eq!(
        fixture.refused(PLAN).await,
        [
            "3: the tasks would wait for each other in a circle: \"table\" needs task 4 needs \
             \"api\" needs \"table\""
        ]
    );
}

#[tokio::test]
async fn tasks_can_take_over_the_branches_of_others_that_the_file_changes_or_drops() {
    let fixture = Fixture::new();
    let task = |name: &str, branch: &str| {
        format!("[[task]]\nname = \"{name}\"\nprompt = \"P\"\nbranch = \"{branch}\"\n")
    };
    let plan = [task("a", "x"), task("b", "y"), task("c", "z")].concat();
    fixture.create(&plan).await;

    let taken = [task("a", "x"), task("b", "x-1"), task("c", "nook/1")].concat();
    let says = "12: the branch \"nook/1\" is already used by task 1";
    assert_eq!(fixture.refused(&taken).await, [says]);
    let taken = [task("a", "x"), task("b", "x"), task("c", "z")].concat();
    let says = "8: the branch \"x\" is already used by task 2";
    assert_eq!(fixture.refused(&taken).await, [says]);

    let swapped = [task("a", "y"), task("b", "x"), task("d", "z")].concat();
    assert_eq!(fixture.apply(&swapped).await, (vec![5], vec![2, 3, 4]));
    let branches = [2, 3, 5].map(|number| fixture.task(number).branch);
    assert_eq!(branches, ["y", "x", "z"]);

    // A name that Nook makes is not one that the file gives to another task.
    let unnamed = "[[task]]\nname = \"a\"\nprompt = \"P\"\n";
    let named = [unnamed, &task("b", "nook/2"), &task("d", "z")].concat();
    fixture.apply(&named).await;
    assert_eq!(fixture.task(3).branch, "nook/2");
    assert_ne!(fixture.task(2).branch, "nook/2");
}

#[tokio::test]
async fn all_tasks_are_created_again_only_if_the_user_wants_that() {
    let fixture = Fixture::with_plan().await;
    let again = GivenFile {
        path: "plan.toml".to_owned(),
        again: true,
        is_unclear: false,
        seen: None,
    };
    assert_eq!(fixture.differs(PLAN).await, []);
    let created = fixture.request(PLAN, false, Some(again)).await;
    assert_eq!(numbers(created), [4, 5]);
    assert_eq!(fixture.after(5), [4]);

    // The file is about the new ones from now on.
    let changed = PLAN.replace("Use the table", "Use it");
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![5]));
    assert_eq!(fixture.task(3).prompt.as_deref(), Some("Use the table"));
}

#[tokio::test]
async fn tasks_without_a_known_file_are_created_each_time_and_belong_to_none() {
    let fixture = Fixture::new();
    // As before Nook recorded the file, and from one outside of the repository.
    for expected in [[2, 3], [4, 5]] {
        let created = fixture.request(PLAN, false, None).await;
        assert_eq!(numbers(created), expected);
    }
    assert_eq!(fixture.create(PLAN).await, [6, 7]);
    let report = |number| TaskReport::from(fixture.task(number)).from_file;
    assert_eq!(report(2), None);
    let place = report(7).unwrap();
    assert_eq!(
        (place.path.as_str(), place.name.as_deref()),
        ("plan.toml", Some("api"))
    );
}

#[tokio::test]
async fn if_one_event_cannot_be_recorded_none_is() {
    let fixture = Fixture::with_plan().await;
    let changed = PLAN.replace("table", "schema");
    let seen = fixture.differs(&changed).await;
    let before = fixture.last_seq();
    // The disk is full before the last one: `schema` is there, and `api` is to wait for it.
    let store = fixture.app.open_store();
    let fails = "CREATE TRIGGER full BEFORE INSERT ON events
                     WHEN NEW.task_id = 3 AND EXISTS (SELECT 1 FROM events WHERE task_id = 4)
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    store.conn().execute_batch(fails).unwrap();
    let App {
        scheduler, project, ..
    } = &fixture.app;
    let file = GivenFile {
        path: "plan.toml".to_owned(),
        again: false,
        is_unclear: false,
        seen: Some(seen),
    };
    let tasks = TaskFile::parse(&changed).tasks;
    let failed = scheduler.request_all(project.clone(), tasks, false, Some(file));
    assert!(failed.await.is_err());
    assert_eq!(fixture.last_seq(), before);
    assert_eq!(fixture.states(), [Queued, Waiting]);

    store.conn().execute_batch("DROP TRIGGER full").unwrap();
    assert_eq!(fixture.apply(&changed).await, (vec![4], vec![3, 2]));
}
