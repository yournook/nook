use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::{FakeGitHub, write_executable};
use tokio::time::timeout;

use super::super::add_task::tests::{adds, asked as asked_for_a_task};
use super::super::fixture::{ENDS, Run, Talks, app, project};
use super::*;
use crate::lead::protocol::Lead;
use crate::project::group::{GroupKey, ToGroup};
use crate::project::{ProjectName, register, unregister};
use crate::scheduler::fixture::{DEADLINE, until};
use crate::task::{Task, TaskId};

/// Two tasks, and the second one waits for the first.
const PLAN: &str = "[[task]]\nname = \"table\"\ntitle = \"Add a table\"\nprompt = \"Add the table.\"\n\
                    \n[[task]]\nname = \"form\"\nprompt = \"Add the form.\"\nafter = [\"table\"]\n";

/// Another plan, of one task.
const OTHER: &str = "[[task]]\nprompt = \"Add both.\"\n";

fn asked(call: &str, toml: &str) -> AskedPlan {
    AskedPlan {
        call: call.to_owned(),
        project_name: None,
        toml: toml.to_owned(),
    }
}

fn for_project(name: &str, call: &str) -> AskedPlan {
    AskedPlan {
        project_name: Some(name.to_owned()),
        ..asked(call, PLAN)
    }
}

async fn stops(it: &Talks, name: &str) {
    let stops = it.app.scheduler.stop_project(project(name), None, false);
    stops.await.unwrap();
}

/// A lead that answers a message, in a project that starts no task.
async fn lead() -> (Talks, Run) {
    let it = Talks::new();
    let (_, run) = it.start_heard().await;
    stops(&it, "app").await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    (it, run)
}

/// The same for the group `shop` of `app` and `api`.
async fn shop() -> (Talks, Run) {
    let (it, _) = Talks::shop();
    let (_, run) = it.start_heard().await;
    for name in ["app", "api"] {
        stops(&it, name).await;
    }
    it.remembers(&run.session());
    it.prompts(&run).await;
    (it, run)
}

async fn drafts(it: &Talks, run: &Run, asked: AskedPlan) -> Result<LeadPlan, String> {
    let secret = run.secret();
    let drafts = it.app.scheduler.draft_lead_plan(&secret, asked);
    let drafted = timeout(DEADLINE, drafts).await.expect("it answers");
    drafted.map_err(|error| describe(&error))
}

async fn shows(
    it: &Talks,
    conversation: Option<u32>,
    number: Option<u32>,
) -> Result<LeadPlan, String> {
    let scheduler = &it.app.scheduler;
    let shows = scheduler.lead_plan(it.lead.clone(), conversation, number);
    let plan = timeout(DEADLINE, shows).await.expect("it answers");
    plan.map_err(|error| describe(&error))
}

/// The numbers of the tasks that are made of this plan, or would be.
async fn adds_plan(it: &Talks, plan: (u32, u32), only_check: bool) -> Result<Vec<u64>, String> {
    adds_having_read(it, plan, Vec::new(), only_check).await
}

/// The same after the person has `read` these issues.
async fn adds_having_read(
    it: &Talks,
    (conversation, number): (u32, u32),
    read: Vec<Issue>,
    only_check: bool,
) -> Result<Vec<u64>, String> {
    let scheduler = &it.app.scheduler;
    let adds = scheduler.add_lead_plan(it.lead.clone(), conversation, number, read, only_check);
    match timeout(DEADLINE, adds).await.expect("it answers") {
        Ok(Response::TasksRequested { tasks }) => {
            Ok(tasks.iter().map(|it| it.task.id.get()).collect())
        }
        Ok(other) => panic!("expected tasks, got {other:?}"),
        Err(error) => Err(describe(&error)),
    }
}

async fn turns_down(it: &Talks, number: u32) -> Result<PlanState, String> {
    let scheduler = &it.app.scheduler;
    let turns_down = scheduler.turn_down_lead_plan(it.lead.clone(), 1, number);
    let answer = timeout(DEADLINE, turns_down).await.expect("it answers");
    answer
        .map(|plan| plan.state)
        .map_err(|error| describe(&error))
}

fn tasks(it: &Talks, name: &str) -> Vec<Task> {
    let store = it.app.scheduler.open_store(&project(name)).unwrap();
    store.tasks().unwrap()
}

fn added(numbers: &[u64]) -> PlanState {
    let tasks = numbers.iter().map(|it| TaskId::new(*it).unwrap());
    PlanState::Added {
        tasks: tasks.collect(),
    }
}

/// What the person reads of [`PLAN`] as long as it waits as the plan 1 of the first conversation.
const WAITS: &str = "The lead has drafted plan 1, with 2 tasks for app: in the directory of the \
                     project, `nook lead plan 1 --conversation 1` shows it and asks you.";

/// Lets the program end by itself.
async fn exits(it: &Talks, run: &Run) {
    run.begins("exit");
    it.until_over().await;
}

/// Starts the project again without its tasks, whose agents would be runs of the script. The lead of a
/// stopped project does not start.
async fn next_talk(it: &Talks) -> (Lead, Run) {
    for task in tasks(it, "app") {
        let drops = it.app.scheduler.drop_task(app(), task.id, None);
        drops.await.unwrap();
    }
    it.app.scheduler.start_project(app()).await.unwrap();
    it.start_heard().await
}

#[tokio::test]
async fn nothing_of_a_plan_is_made_before_the_person_agrees_and_all_of_it_after() {
    let (it, run) = lead().await;

    let drafted = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();

    let expected = LeadPlan {
        conversation: 1,
        number: 1,
        project: app(),
        label: "app".to_owned(),
        toml: PLAN.to_owned(),
        state: PlanState::Open,
        command: "nook lead plan 1 --conversation 1".to_owned(),
        limits: Vec::new(),
    };
    assert_eq!(drafted, expected);
    assert_eq!(shows(&it, None, None).await.unwrap(), expected);
    assert_eq!(it.show().await.plans, [WAITS]);
    let told = it.prompts(&run).await;
    let says = "The person has not agreed to plan 1, with 2 tasks for app yet. They see it with \
                `nook lead plan 1 --conversation 1`.";
    assert!(told.contains(says), "{told}");
    assert_eq!(adds_plan(&it, (1, 1), true).await.unwrap(), [1, 2]);
    assert_eq!(tasks(&it, "app"), []);
    assert_eq!(shows(&it, None, None).await.unwrap(), expected);

    assert_eq!(adds_plan(&it, (1, 1), false).await.unwrap(), [1, 2]);

    let [table, form] = &tasks(&it, "app")[..] else {
        panic!("there are two tasks");
    };
    let by_lead = ByLead {
        lead: it.lead.clone(),
        label: "app".to_owned(),
        conversation: 1,
        call: "call-1".to_owned(),
        by_itself: false,
        reason: None,
        reasons: [].into(),
    };
    for task in [table, form] {
        assert_eq!(task.by_lead.as_deref(), Some(&by_lead));
        assert_eq!((&task.reach, &task.from_file), (&None, &None));
    }
    assert_eq!(table.prompt.as_deref(), Some("Add the table."));
    assert_eq!(form.prompt.as_deref(), Some("Add the form."));
    assert_eq!(
        (&table.after[..], &form.after[..]),
        (&[][..], &[table.id][..])
    );
    assert_eq!(shows(&it, None, None).await.unwrap().state, added(&[1, 2]));
    let lead = it.show().await;
    assert_eq!(lead.plans, [""; 0]);
    let ids: Vec<_> = lead.tasks.iter().map(|task| task.id.get()).collect();
    assert_eq!(ids, [1, 2]);
    let told = it.prompts(&run).await;
    assert!(!told.contains("agreed to plan"), "{told}");
}

/// As with two clients that show the same plan.
#[tokio::test]
async fn two_who_agree_at_once_get_the_tasks_only_once() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    let (one, other) = tokio::join!(adds_plan(&it, (1, 1), false), adds_plan(&it, (1, 1), false));
    let mut answers = [one, other];
    answers.sort_by_key(Result::is_err);
    let already = "this plan was added already, as tasks 1, 2".to_owned();
    assert_eq!(answers, [Ok(vec![1, 2]), Err(already.clone())]);
    assert_eq!(adds_plan(&it, (1, 1), true).await, Err(already));
    // Whoever says no after that is told how it stands.
    assert_eq!(turns_down(&it, 1).await.unwrap(), added(&[1, 2]));
    assert_eq!(shows(&it, None, None).await.unwrap().state, added(&[1, 2]));
    assert_eq!(tasks(&it, "app").len(), 2);
}

/// The daemon can be killed after it has kept a plan or has made its tasks, and before anybody got the
/// answer.
#[tokio::test]
async fn after_a_daemon_was_killed_the_same_call_finds_its_plan_and_the_plan_its_tasks() {
    let (mut it, run) = lead().await;
    let drafted = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    // Also once it could draft none.
    it.ends_turn(&run).await;
    let again = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    assert_eq!(again, drafted);

    it.kill_daemon().await;
    it.start_daemon().await;
    assert_eq!(shows(&it, None, None).await.unwrap(), drafted);
    let error = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap_err();
    assert!(error.contains("no agent that runs now"), "{error}");
    adds_plan(&it, (1, 1), false).await.unwrap();
    it.kill_daemon().await;
    it.start_daemon().await;
    assert_eq!(shows(&it, None, None).await.unwrap().state, added(&[1, 2]));
    let error = adds_plan(&it, (1, 1), false).await.unwrap_err();
    assert!(error.contains("was added already"), "{error}");

    let (lead, run) = next_talk(&it).await;
    assert_eq!(lead.conversation, 1);
    let again = drafts(&it, &run, asked("call-1", OTHER)).await.unwrap();
    // Dropped tasks were made too.
    assert_eq!((again.number, again.state), (1, added(&[1, 2])));
    assert_eq!(again.toml, PLAN);
}

#[tokio::test]
async fn a_plan_needs_a_message_of_the_person_and_counts_as_one_of_ten() {
    let (it, run) = lead().await;
    for number in 1..=9 {
        let call = format!("task-{number}");
        adds(&it, &run, asked_for_a_task(&call)).await.unwrap();
    }
    // What is refused does not count, and neither does the same one again.
    drafts(&it, &run, asked("bad", "")).await.unwrap_err();
    drafts(&it, &run, asked("tenth", PLAN)).await.unwrap();
    drafts(&it, &run, asked("tenth", PLAN)).await.unwrap();
    let error = drafts(&it, &run, asked("more", PLAN)).await.unwrap_err();
    assert!(error.contains("at most 10 tasks and plans"), "{error}");
    let error = adds(&it, &run, asked_for_a_task("more")).await;
    assert!(error.unwrap_err().contains("at most 10 tasks and plans"));

    it.hears(&run, ENDS).await.unwrap();
    let error = drafts(&it, &run, asked("late", PLAN)).await.unwrap_err();
    assert!(error.contains("this turn is over"), "{error}");
    let secret = it
        .app
        .scheduler
        .draft_lead_plan("another", asked("call-1", PLAN));
    let error = describe(&secret.await.unwrap_err());
    assert!(error.contains("no agent that runs now"), "{error}");
    let error = shows(&it, None, Some(2)).await.unwrap_err();
    assert_eq!(error, "there is no plan 2 in conversation 1");
}

#[tokio::test]
async fn a_lead_without_hooks_drafts_no_plan() {
    let it = Talks::new();
    let (_, run) = it.start().await;
    let error = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap_err();
    assert!(error.contains("disableAllHooks"), "{error}");
}

#[tokio::test]
async fn a_plan_with_mistakes_is_not_kept_and_the_lead_is_told_the_line_of_each() {
    let (it, run) = lead().await;
    let circle = PLAN.replacen("title = \"Add a table\"", "after = [\"form\"]", 1);
    let two = "[[task]]\nprompt = \"/cost\"\n\n[[task]]\nprompt = \"a\"\nagent = \"nobody\"\n\n\
               [[task]]\nprompt = \"-v\"\nmodel = \"x\"\n";
    for (toml, says) in [
        ("", &["the plan has no [[task]]"][..]),
        ("[[task]\n", &["the plan is not right, line 1: "]),
        (&circle, &["the plan is not right, line ", "table", "form"]),
        (
            two,
            &[
                "the plan is not right, line 2: the prompt begins with a `/`",
                "; line 6: ",
                "nobody",
                "; line 9: the prompt begins with a `-`",
                "; line 10: unknown key \"model\"",
            ],
        ),
        ("[[task]]\ntitle = \"T\"\n", &["line 1: "]),
    ] {
        let error = drafts(&it, &run, asked("call-1", toml)).await.unwrap_err();
        for part in says {
            assert!(error.contains(part), "{part}: {error}");
        }
    }
    let error = drafts(&it, &run, asked("no ID", PLAN)).await.unwrap_err();
    assert!(error.contains("the ID of the call"), "{error}");
    let error = drafts(&it, &run, for_project("api", "call-1")).await;
    assert!(error.unwrap_err().contains("only for this project"));

    let error = shows(&it, None, None).await.unwrap_err();
    assert!(error.contains("the lead has drafted no plan"), "{error}");
    assert_eq!(it.show().await.plans, [""; 0]);
    // The call that was refused can still draft one.
    let drafted = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    assert_eq!(drafted.number, 1);
    assert_eq!(tasks(&it, "app"), []);
}

#[tokio::test]
async fn a_plan_that_is_turned_down_makes_nothing_and_the_person_can_still_agree() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();

    assert_eq!(turns_down(&it, 1).await.unwrap(), PlanState::TurnedDown);

    assert_eq!(tasks(&it, "app"), []);
    assert_eq!(it.show().await.plans, [""; 0]);
    let told = it.prompts(&run).await;
    let says = "The person has turned down plan 1, with 2 tasks for app.";
    assert!(told.contains(says), "{told}");
    assert_eq!(turns_down(&it, 1).await.unwrap(), PlanState::TurnedDown);
    let error = turns_down(&it, 2).await.unwrap_err();
    assert_eq!(error, "there is no plan 2 in conversation 1");
    // It is also the last one, so it is shown without its number.
    let shown = shows(&it, None, None).await.unwrap();
    assert_eq!((shown.number, shown.state), (1, PlanState::TurnedDown));
    assert_eq!(adds_plan(&it, (1, 1), false).await.unwrap(), [1, 2]);
    assert_eq!(shows(&it, None, None).await.unwrap().state, added(&[1, 2]));
}

#[tokio::test]
async fn a_later_plan_for_the_same_project_takes_the_place_of_the_one_before() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    drafts(&it, &run, asked("call-2", OTHER)).await.unwrap();

    let replaced = PlanState::Replaced { by: 2 };
    let first = shows(&it, None, Some(1)).await.unwrap();
    assert_eq!((&first.state, &*first.toml), (&replaced, PLAN));
    let shown = shows(&it, None, None).await.unwrap();
    assert_eq!((shown.number, shown.state), (2, PlanState::Open));
    for only_check in [true, false] {
        let error = adds_plan(&it, (1, 1), only_check).await.unwrap_err();
        let says = "the lead has drafted plan 2 since, which counts instead of plan 1";
        assert!(error.starts_with(says), "{error}");
    }
    assert_eq!(turns_down(&it, 1).await.unwrap(), replaced);
    assert_eq!(tasks(&it, "app"), []);
    let says = "The lead has drafted plan 2, with 1 task for app: in the directory of the project, \
                `nook lead plan 2 --conversation 1` shows it and asks you.";
    assert_eq!(it.show().await.plans, [says]);
    assert_eq!(adds_plan(&it, (1, 2), false).await.unwrap(), [1]);
}

#[tokio::test]
async fn a_plan_is_checked_again_when_the_person_agrees() {
    let (it, run) = lead().await;
    let toml = PLAN.replace("name = \"form\"", "name = \"form\"\nagent = \"claude\"");
    drafts(&it, &run, asked("call-1", &toml)).await.unwrap();
    let settings = super::super::fixture::TOML.replace("\"claude\"", "\"other\"");
    it.app
        .repo
        .write_nook_toml(&settings)
        .commit("another agent");

    let error = adds_plan(&it, (1, 1), false).await.unwrap_err();

    assert!(error.contains("the plan is not right, line 8: "), "{error}");
    assert_eq!(tasks(&it, "app"), []);
    assert_eq!(shows(&it, None, None).await.unwrap().state, PlanState::Open);
    // Or it would wait for ever.
    assert_eq!(turns_down(&it, 1).await.unwrap(), PlanState::TurnedDown);
    assert_eq!(it.show().await.plans, [""; 0]);
}

/// It is named until the person decides, and not only once.
#[tokio::test]
async fn a_plan_of_a_conversation_that_is_cleared_is_named_and_can_still_be_added() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();

    let cleared = it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();

    assert_eq!(cleared.said, [WAITS]);
    let (lead, run) = next_talk(&it).await;
    assert_eq!(lead.conversation, 2);
    assert_eq!(lead.plans, [WAITS]);
    let status = it.status().await;
    let named = (status.lead.unwrap().plans, status.plans);
    assert_eq!(named, (lead.plans, vec![]), "it is named once");
    let told = it.prompts(&run).await;
    assert!(!told.contains("agreed to plan"), "{told}");
    let error = shows(&it, None, None).await.unwrap_err();
    assert!(error.contains("no plan in conversation 2"), "{error}");

    stops(&it, "app").await;
    let plan = shows(&it, Some(1), None).await.unwrap();
    assert_eq!((plan.conversation, plan.state), (1, PlanState::Open));
    // The same ID in another conversation is another call.
    let second = drafts(&it, &run, asked("call-1", OTHER)).await.unwrap();
    assert_eq!((second.conversation, second.number), (2, 1));
    let own = "The lead has drafted plan 1, with 1 task for app: in the directory of the project, \
               `nook lead plan 1 --conversation 2` shows it and asks you.";
    assert_eq!(it.show().await.plans, [WAITS, own]);
    assert_eq!(adds_plan(&it, (1, 1), false).await.unwrap(), [1, 2]);
    assert_eq!(shows(&it, None, None).await.unwrap().state, PlanState::Open);
    assert_eq!(it.show().await.plans, [own]);
}

/// Nobody has to start the lead again to find it.
#[tokio::test]
async fn while_no_conversation_goes_on_the_status_names_the_plan_and_it_is_shown_without_numbers() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    let clears = async || it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    clears().await;

    let status = it.status().await;
    assert_eq!((status.lead, status.error), (None, None));
    assert_eq!(status.plans, [WAITS]);
    for number in [None, Some(1)] {
        let plan = shows(&it, None, number).await.unwrap();
        let found = (plan.conversation, plan.number, plan.state);
        assert_eq!(found, (1, 1, PlanState::Open));
    }

    // Also after another conversation, which had none.
    let (lead, _) = next_talk(&it).await;
    assert_eq!(lead.conversation, 2);
    assert_eq!(clears().await.said, [WAITS]);
    assert_eq!(it.status().await.plans, [WAITS]);
    let plan = shows(&it, None, None).await.unwrap();
    assert_eq!((plan.conversation, plan.state), (1, PlanState::Open));

    // Nobody can tell whether there are plans behind a link that leads to itself.
    let file = it.app.nook.lead_plans(&it.lead, 1);
    let aside = file.with_extension("aside");
    fs::rename(&file, &aside).unwrap();
    symlink(&file, &file).unwrap();
    let said = it.status().await.plans;
    assert!(said[0].starts_with("Nook cannot tell now"), "{said:?}");
    let error = shows(&it, None, None).await.unwrap_err();
    assert!(error.contains("which has what the lead drafted"), "{error}");
    fs::rename(&aside, &file).unwrap();

    assert_eq!(turns_down(&it, 1).await.unwrap(), PlanState::TurnedDown);
    assert_eq!(it.status().await.plans, [""; 0]);
    let plan = shows(&it, None, None).await.unwrap();
    assert_eq!((plan.conversation, plan.state), (1, PlanState::TurnedDown));
}

/// The agent does not find its conversation again.
#[tokio::test]
async fn a_plan_of_a_conversation_that_is_lost_is_named_in_the_next_one() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    fs::remove_file(it.transcript(&run.session())).unwrap();

    let (lead, run) = next_talk(&it).await;

    assert_eq!(lead.conversation, 2);
    assert_eq!(lead.plans, [WAITS]);
    exits(&it, &run).await;
    assert_eq!(it.show().await.plans, [WAITS]);
    // A person can move away a record that Nook cannot read.
    fs::remove_file(it.app.nook.lead_record(&it.lead)).unwrap();
    let (lead, _) = it.start_heard().await;
    assert_eq!(lead.conversation, 3);
    assert_eq!(lead.plans, [WAITS]);
    assert_eq!(turns_down(&it, 1).await.unwrap(), PlanState::TurnedDown);
    assert_eq!(it.show().await.plans, [""; 0]);
}

/// The daemon can be killed while a new conversation begins, before its program has run.
#[tokio::test]
async fn a_start_that_failed_does_not_hide_the_plan_of_the_conversation_before() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    let mut record = it.record();
    record.begin_anew(2, Vec::new());
    record.write(&it.app.nook.lead_record(&it.lead)).unwrap();
    let plan = shows(&it, None, None).await.unwrap();
    assert_eq!((plan.conversation, plan.number), (1, 1));
}

/// Another version of Nook can have kept a plan that this one takes for a mistake.
#[tokio::test]
async fn nothing_is_made_of_a_kept_plan_that_has_a_mistake_now() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    let file = it.app.nook.lead_plans(&it.lead, 1);
    let mut kept: Vec<Draft> = plan::read(&file).unwrap();
    for (toml, why) in [
        (format!("{PLAN}model = \"x\"\n"), "unknown key \"model\""),
        (
            PLAN.replace("Add the form.", "/form"),
            "the prompt begins with a `/`",
        ),
    ] {
        kept[0].toml = toml;
        plan::write(&file, &kept).unwrap();
        let error = adds_plan(&it, (1, 1), false).await.unwrap_err();
        assert!(error.contains(why), "{error}");
        assert_eq!(tasks(&it, "app"), []);
    }
}

/// As a task, a plan is not for a project that the lead has not read yet.
#[tokio::test]
async fn a_project_that_has_joined_gets_a_plan_only_from_the_next_start_on() {
    let (it, run) = shop().await;
    let _web = it.adds("web");
    let LeadKey::Group(id) = &it.lead else {
        panic!("it is a group");
    };
    let to = Some(ToGroup::Existing(GroupKey::Id(id.clone())));
    let joins = it.app.scheduler.arrange_project(project("web"), None, to);
    joins.await.unwrap();
    let error = drafts(&it, &run, for_project("web", "call-1")).await;
    let error = error.unwrap_err();
    assert!(error.contains("is called \"web\""), "{error}");
}

#[tokio::test]
async fn a_lead_goes_on_if_nobody_can_read_its_plans_and_none_is_lost() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    let file = it.app.nook.lead_plans(&it.lead, 1);
    let kept = fs::read(&file).unwrap();
    fs::write(&file, "[{").unwrap();

    let why = "Nook cannot tell now which plans of the lead wait for an answer: could not read ";
    let said = it.show().await.plans;
    assert!(said.iter().any(|it| it.starts_with(why)), "{said:?}");
    let told = it.prompts(&run).await;
    assert!(told.contains(why), "{told}");
    for error in [
        drafts(&it, &run, asked("call-2", OTHER)).await.unwrap_err(),
        shows(&it, None, None).await.unwrap_err(),
        adds_plan(&it, (1, 1), false).await.unwrap_err(),
        turns_down(&it, 1).await.unwrap_err(),
    ] {
        assert!(error.contains("which has what the lead drafted"), "{error}");
    }
    assert_eq!(fs::read(&file).unwrap(), b"[{");
    fs::write(&file, kept).unwrap();
    assert_eq!(shows(&it, None, None).await.unwrap().state, PlanState::Open);
}

#[tokio::test]
async fn a_group_has_a_plan_for_each_project_and_its_tasks_read_all_of_them() {
    let (it, run) = shop().await;
    let error = drafts(&it, &run, asked("call-0", PLAN)).await.unwrap_err();
    assert!(error.contains("has to name the `project`"), "{error}");
    let first = drafts(&it, &run, for_project("api", "call-1")).await;
    let first = first.unwrap();
    let LeadKey::Group(id) = &it.lead else {
        panic!("it is a group");
    };
    let command = format!("nook lead --group {id} plan 1 --conversation 1");
    assert_eq!((&first.command, &first.limits[..]), (&command, &[][..]));
    let second = drafts(&it, &run, for_project("app", "call-2")).await;
    assert_eq!(second.unwrap().number, 2);
    // Neither takes the place of the other.
    let said = it.show().await.plans;
    assert_eq!(said.len(), 2);
    let says = format!("for api: `{command}` shows it and asks you.");
    assert!(said[0].ends_with(&says), "{said:?}");
    assert_eq!(shows(&it, None, None).await.unwrap(), first);

    assert_eq!(adds_plan(&it, (1, 1), false).await.unwrap(), [1, 2]);

    assert_eq!(tasks(&it, "app"), []);
    assert_eq!(tasks(&it, "api").len(), 2);
    for task in tasks(&it, "api") {
        let reach = task.reach.expect("it reads the others");
        let reads: Vec<_> = reach.projects.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(reads, ["api", "app"]);
        assert_eq!(task.by_lead.unwrap().label, "shop");
    }
    // Without a number, the one that waits is shown.
    assert_eq!(shows(&it, None, None).await.unwrap().number, 2);
}

/// Nook knows how to give other repositories only to an agent with a `kind`.
#[tokio::test]
async fn the_lead_and_the_person_are_told_of_an_agent_that_reads_only_its_own_project() {
    let (it, run) = shop().await;
    let plain = "[[agent]]\nname = \"plain\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n";
    let settings = format!("{}{plain}", super::super::fixture::TOML);
    it.app
        .repo
        .write_nook_toml(&settings)
        .commit("a plain agent");
    let toml = PLAN.replacen("[[task]]\n", "[[task]]\nagent = \"plain\"\n", 1);
    let asked = AskedPlan {
        project_name: Some("app".to_owned()),
        ..asked("call-1", &toml)
    };

    let drafted = drafts(&it, &run, asked).await.unwrap();

    let limit = "Add a table: its agent reads only its own project, because Nook cannot give the \
                 others to an agent of its kind";
    assert_eq!(drafted.limits, [limit]);
    let adds = it
        .app
        .scheduler
        .add_lead_plan(it.lead.clone(), 1, 1, Vec::new(), true);
    let Response::TasksRequested { tasks: planned } = adds.await.unwrap() else {
        panic!("it answers with the tasks");
    };
    let limits: Vec<_> = planned.iter().map(RequestedTask::limit).collect();
    assert_eq!(limits, [Some(limit.to_owned()), None]);
    adds_plan(&it, (1, 1), false).await.unwrap();
    let reads = tasks(&it, "app").into_iter().map(|it| it.reach.is_some());
    assert_eq!(reads.collect::<Vec<_>>(), [false, true]);
}

#[tokio::test]
async fn a_plan_whose_tasks_cannot_be_read_hides_no_other_one() {
    let (it, run) = shop().await;
    for (name, call) in [("api", "call-1"), ("app", "call-2")] {
        drafts(&it, &run, for_project(name, call)).await.unwrap();
    }
    let database = it.app.nook.database(&project("api"));
    fs::write(&database, "this is no database, and long enough to be read").unwrap();

    let said = it.show().await.plans;
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].starts_with("Nook cannot tell now"), "{said:?}");
    assert!(
        said[1].starts_with("The lead has drafted plan 2"),
        "{said:?}"
    );
    assert_eq!(shows(&it, None, None).await.unwrap().number, 2);
    shows(&it, None, Some(1)).await.unwrap_err();
}

async fn leaves_group(it: &Talks, name: &ProjectName) {
    let to = Some(ToGroup::None);
    let leaves = it.app.scheduler.arrange_project(name.clone(), None, to);
    leaves.await.unwrap();
}

#[tokio::test]
async fn no_plan_is_added_for_a_project_that_has_left_the_group() {
    let (it, run) = shop().await;
    for (name, call) in [("api", "call-1"), ("app", "call-2")] {
        drafts(&it, &run, for_project(name, call)).await.unwrap();
    }

    leaves_group(&it, &project("api")).await;

    let error = adds_plan(&it, (1, 1), false).await.unwrap_err();
    assert!(
        error.contains("is not in the group shop anymore"),
        "{error}"
    );
    assert_eq!(tasks(&it, "api"), []);
    // The conversation is over because of that. Only what can still be added is named.
    until("the conversation is over", || it.record().talk.is_none()).await;
    it.app.scheduler.start_project(app()).await.unwrap();
    let (lead, _) = it.start_heard().await;
    assert_eq!(lead.conversation, 2);
    let [said] = &lead.plans[..] else {
        panic!("only one plan is named: {:?}", lead.plans);
    };
    assert!(
        said.contains("has drafted plan 2, with 2 tasks for app"),
        "{said}"
    );
    stops(&it, "app").await;
    assert_eq!(adds_plan(&it, (1, 2), false).await.unwrap(), [1, 2]);
}

/// Another project can get the same name.
#[tokio::test]
async fn a_plan_of_a_project_that_was_removed_is_not_one_of_the_next_project() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    exits(&it, &run).await;
    unregister(&it.app.nook, &app()).unwrap();
    let error = shows(&it, None, None).await.unwrap_err();
    assert!(error.contains("app"), "{error}");
    adds_plan(&it, (1, 1), false).await.unwrap_err();
    turns_down(&it, 1).await.unwrap_err();

    let file = it.app.nook.lead_record(&it.lead);
    let mut record = it.record();
    record.is_removed = true;
    record.write(&file).unwrap();
    register(&it.app.nook, it.app.repo.path(), None).unwrap();
    // Before the removal is finished.
    let kept = fs::read(it.app.nook.lead_plans(&it.lead, 1)).unwrap();
    refuses_the_first_conversation(&it).await;
    let error = shows(&it, None, None).await.unwrap_err();
    assert!(error.contains("was cleared"), "{error}");
    assert_eq!(it.status().await.plans, [""; 0]);

    let (lead, _) = next_talk(&it).await;
    assert_eq!(lead.conversation, 2);
    assert_eq!(lead.plans, [""; 0]);
    refuses_the_first_conversation(&it).await;
    // Also while no conversation goes on, when the last one with plans is looked for.
    it.app.scheduler.clear_lead(it.lead.clone()).await.unwrap();
    assert_eq!(it.status().await.plans, [""; 0]);
    let error = shows(&it, None, None).await.unwrap_err();
    assert!(error.contains("was cleared"), "{error}");
    assert_eq!(tasks(&it, "app"), []);
    let now = fs::read(it.app.nook.lead_plans(&it.lead, 1)).unwrap();
    assert_eq!(now, kept);
}

/// Nook itself says that a person can move away a record that it cannot read.
#[tokio::test]
async fn a_plan_of_a_removed_project_is_refused_also_if_its_record_was_moved_away() {
    let (it, run) = lead().await;
    drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    exits(&it, &run).await;
    fs::remove_file(it.app.nook.lead_record(&it.lead)).unwrap();
    unregister(&it.app.nook, &app()).unwrap();
    it.app.scheduler.finish_removal(&it.lead).unwrap();
    register(&it.app.nook, it.app.repo.path(), None).unwrap();

    refuses_the_first_conversation(&it).await;
    assert_eq!(it.status().await.plans, [""; 0]);
    let (lead, run) = next_talk(&it).await;
    assert_eq!((lead.conversation, lead.plans), (2, vec![]));
    stops(&it, "app").await;
    it.prompts(&run).await;
    let own = drafts(&it, &run, asked("call-1", PLAN)).await.unwrap();
    assert_eq!((own.conversation, own.state), (2, PlanState::Open));
}

/// The documents say that a person can delete it if they need the space.
#[tokio::test]
async fn the_number_of_a_conversation_that_was_deleted_is_not_used_again_by_a_later_project() {
    let (it, run) = lead().await;
    exits(&it, &run).await;
    fs::remove_dir_all(it.app.nook.lead_conversation(&it.lead, 1)).unwrap();
    unregister(&it.app.nook, &app()).unwrap();
    it.app.scheduler.finish_removal(&it.lead).unwrap();
    register(&it.app.nook, it.app.repo.path(), None).unwrap();

    let (lead, _) = next_talk(&it).await;
    assert_eq!(lead.conversation, 2);
}

/// Nobody can do anything with the plan 1 there, which was for an earlier project.
async fn refuses_the_first_conversation(it: &Talks) {
    for error in [
        shows(it, Some(1), None).await.unwrap_err(),
        shows(it, Some(1), Some(1)).await.unwrap_err(),
        adds_plan(it, (1, 1), true).await.unwrap_err(),
        adds_plan(it, (1, 1), false).await.unwrap_err(),
        turns_down(it, 1).await.unwrap_err(),
    ] {
        let says = "conversation 1 was about an earlier project of the same name, which was \
                    removed, so its plans are not for this one";
        assert_eq!(error, says);
    }
}

/// Another client can leave out what it did not show.
#[tokio::test]
async fn no_task_is_made_from_an_issue_whose_text_the_person_was_not_shown() {
    let (it, run) = lead().await;
    let home = it.app.home.path();
    let github = FakeGitHub::new(home);
    github.set_issues(&[
        (52, "Limit the login", "Three tries.", &[]),
        (53, "Say why", "It says nothing.", &[]),
    ]);
    let gh = home.join("github/bin/gh");
    let script = format!("#!/bin/sh\nexec '{}' \"$@\"\n", gh.display());
    write_executable(&home.join("bin/gh"), &script);
    it.app
        .repo
        .git(&["remote", "add", "origin", FakeGitHub::URL]);
    let toml = "[[task]]\nissue = 52\n\n[[task]]\nprompt = \"Be short.\"\nissue = 53\n";
    drafts(&it, &run, asked("call-1", toml)).await.unwrap();
    let mut read = Vec::new();
    for number in [52, 53] {
        let named = it.app.scheduler.named_issue(app(), number).await.unwrap();
        read.push(named.issue.cleaned());
    }

    // Only to look needs nothing.
    let checked = adds_having_read(&it, (1, 1), Vec::new(), true).await;
    assert_eq!(checked.unwrap(), [1, 2]);
    let only_one = vec![read[0].clone()];
    let error = adds_having_read(&it, (1, 1), only_one, false).await;
    let says = "the plan is not right, line 6: you were not shown the text of issue #53, which its \
                agent gets";
    assert_eq!(error.unwrap_err(), says);
    assert_eq!(tasks(&it, "app"), []);

    let added = adds_having_read(&it, (1, 1), read, false).await;
    assert_eq!(added.unwrap(), [1, 2]);
}
