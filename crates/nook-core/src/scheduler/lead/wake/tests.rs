use nook_agent::{Kind, Limit, LimitKind, Report};
use nook_test_support::{CountedIssue, FakeGitHub};
use tokio::time::timeout;

use super::super::add_task::tests::{adds, asked as asked_for_a_task};
use super::super::fixture::{Run, Talks, app, project};
use super::super::hear::WOKEN;
use super::super::issues::tests::{
    another_makes, asked, github, made, reads, reads_with, sends, stops, suggests, task,
};
use super::*;
use crate::lead::protocol::LeadState;
use crate::operation::Said;
use crate::scheduler::fixture::{DEADLINE, until};
use crate::usage::{Answer, Finding, Usage};

pub(in crate::scheduler::lead) const TWO: [CountedIssue; 2] =
    [CountedIssue::new(3), CountedIssue::new(4)];

/// A lead with which nobody has talked and that may do this with the issues, which are on GitHub.
pub(in crate::scheduler::lead) async fn with(
    may: FromIssues,
    issues: &[CountedIssue],
) -> (Talks, FakeGitHub) {
    let it = Talks::new();
    let github = github(&it);
    github.set_counted_issues(issues);
    lets(&it, may).await;
    (it, github)
}

pub(in crate::scheduler::lead) async fn lets(it: &Talks, issues: FromIssues) {
    let lets = it
        .app
        .scheduler
        .let_lead(it.lead.clone(), Some(issues), None);
    assert_eq!(lets.await.unwrap().issues, issues);
}

/// Waits until everybody who has something to do with the lead is done.
async fn nobody_has(it: &Talks) {
    let alone = timeout(DEADLINE, async { it.seat().alone().await }).await;
    drop(alone.expect("they are done"));
}

/// One look of the daemon. Returns whether it waits for the plan.
pub(in crate::scheduler::lead) async fn looks(it: &Talks) -> bool {
    nobody_has(it).await;
    let looks = it.app.scheduler.go_on_by_itself(it.lead.clone());
    timeout(DEADLINE, looks).await.expect("it ends")
}

/// One look of the daemon, which has to wake the lead. Its hook has said that it started.
pub(in crate::scheduler::lead) async fn wakes(it: &Talks) -> Run {
    let number = it.runs() + 1;
    let looks_until_then = async {
        // Nook can still look after something from before, and the next look is early enough then.
        while it.seat().program().is_none() {
            assert!(!looks(it).await);
            nobody_has(it).await;
        }
    };
    let woken = timeout(DEADLINE, looks_until_then).await;
    woken.expect("the lead is woken");
    let run = Run(it.app.home.path().join(format!("run-{number}")));
    until("the lead is woken", || run.0.join("started").exists()).await;
    it.hears(&run, Said::Started).await.unwrap();
    it.remembers(&run.session());
    run
}

/// One look of the daemon that starts no program.
pub(in crate::scheduler::lead) async fn wakes_nobody(it: &Talks) {
    let runs = it.runs();
    assert!(!looks(it).await);
    // Whoever starts one has the lead for itself until it runs.
    nobody_has(it).await;
    assert_eq!(it.runs(), runs);
}

/// Lets the program of `run` end by itself.
pub(in crate::scheduler::lead) async fn exits(it: &Talks, run: &Run) {
    run.begins("exit 0");
    it.until_over().await;
}

/// The lead of `run` answers the message of Nook with a list that leaves out all of these issues.
async fn leaves_out(it: &Talks, run: &Run, issues: &[u64]) {
    it.prompts(run).await;
    reads(it, run).await;
    let list = asked(&format!("leaves-{}", it.runs()), &[], issues);
    suggests(it, run, list).await.unwrap();
    it.ends_turn(run).await;
}

/// What the program of `run` was started with as its message.
fn message(run: &Run) -> String {
    let args = run.args();
    let at = args
        .iter()
        .position(|arg| arg.starts_with("This message is from Nook"));
    args[at.expect("it has a message")..].join("\n")
}

/// The agents that can tell how much of their plan is used. The lead of the tests is the first one.
fn kinds() -> [Kind; 2] {
    ["claude-code", "codex"].map(|kind| kind.parse().unwrap())
}

/// Lets Claude Code say that a limit of its plan is near, or not.
pub(in crate::scheduler::lead) fn is_near(it: &Talks, is_near: bool) {
    let report = Report {
        limits: vec![Limit {
            kind: LimitKind::Week,
            name: "week".to_owned(),
            percent: 90,
            resets_at: None,
            is_active: true,
            is_near,
        }],
        credits: None,
    };
    let answer = Answer {
        at: SystemTime::now(),
        finding: Finding::Reported(report),
    };
    let usage = Usage {
        answer: Some(answer),
        ..Usage::unknown(kinds()[0])
    };
    it.app.scheduler.0.leads.wakes().set_usages(vec![usage]);
}

fn troubles(it: &Talks) -> Vec<String> {
    it.app.scheduler.0.leads.wakes().troubles(&it.lead)
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn only_the_leads_whose_person_wants_something_of_them_are_looked_after() {
    let (mut it, _api) = Talks::shop();
    let of_app = LeadKey::Project(app());
    let leads = |it: &Talks| it.app.scheduler.leads_to_wake();
    assert_eq!(leads(&it), []);
    // Nothing is done about a task that needs a person yet.
    let sets = it.app.scheduler.let_lead(of_app.clone(), None, Some(true));
    let may = sets.await.unwrap();
    assert_eq!((may.issues, may.small_things), (FromIssues::Off, true));
    assert_eq!(leads(&it), []);

    lets(&it, FromIssues::Suggest).await;
    let both = [of_app.clone(), it.lead.clone()];
    assert_eq!(leads(&it), both[1..]);
    it.lead = of_app.clone();
    lets(&it, FromIssues::Add).await;
    assert_eq!(leads(&it), both);
    // The other part stays as it was, and to ask changes nothing.
    let asks = it.app.scheduler.let_lead(of_app, None, None);
    let may = asks.await.unwrap();
    assert_eq!((may.issues, may.small_things), (FromIssues::Add, true));
    lets(&it, FromIssues::Off).await;
    assert_eq!(leads(&it), both[1..]);

    let nobody = LeadKey::Project(project("gone"));
    let add = Some(FromIssues::Add);
    let sets = it.app.scheduler.let_lead(nobody, add, None);
    sets.await.unwrap_err();
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_woken_lead_suggests_tasks_and_is_told_nothing_twice() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    let says = message(&run);
    assert!(says.contains("\nin app: #3, #4\n"), "{says}");
    assert!(
        says.contains("The person chooses from that list later."),
        "{says}"
    );
    assert!(run.args().contains(&"--verbose".to_owned()));

    let told = it.prompts_with(&run, "1").await;
    assert!(told.starts_with(WOKEN), "{told}");
    // It gives no right to anything else.
    adds(&it, &run, asked_for_a_task("call-0"))
        .await
        .unwrap_err();
    let text = reads(&it, &run).await;
    assert_eq!(text.matches(" begin issue #").count(), 2, "{text}");
    let list = asked("call-1", &[task(3, &[])], &[4]);
    let told = suggests(&it, &run, list).await.unwrap();
    assert!(
        told.starts_with("The list is kept, and no task is made."),
        "{told}"
    );
    adds(&it, &run, asked_for_a_task("call-2"))
        .await
        .unwrap_err();
    // While it works, and while its program still runs, nobody starts another one.
    wakes_nobody(&it).await;
    it.ends_turn(&run).await;
    assert_eq!(it.program().shown(), LeadState::Answered);
    // The turn is over, and no message of Nook is left.
    let error = suggests(&it, &run, asked("call-3", &[task(3, &[])], &[4])).await;
    error.unwrap_err();
    wakes_nobody(&it).await;
    exits(&it, &run).await;
    assert_eq!(made(&it), [0; 0]);

    // Nothing has changed.
    wakes_nobody(&it).await;
    let four = CountedIssue {
        body: "It is broken since Monday.",
        ..CountedIssue::new(4)
    };
    github.set_counted_issues(&[CountedIssue::new(3), four]);
    let again = wakes(&it).await;
    let says = message(&again);
    assert!(says.contains("\nin app: #4\n"), "{says}");
    // It goes on in the same conversation.
    assert_eq!(again.option("--resume"), Some(run.session()));
    assert_eq!(it.record().conversation(), 1);
    it.prompts(&again).await;
    it.ends_turn(&again).await;

    // The person chooses as always.
    let _there = it.attach().await;
    stops(&it, "app").await;
    let told = sends(&it, &again, "1").await;
    assert!(
        told.starts_with("Nook has added task 1 from the issues #3."),
        "{told}"
    );
    assert_eq!(made(&it), [3]);
}

/// An issue that was closed and is open again is news, and one that is a task is none.
#[tokio::test]
async fn an_issue_that_is_a_task_wakes_nobody_whatever_becomes_of_it() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    stops(&it, "app").await;
    leaves_out(&it, &run, &[3, 4]).await;
    exits(&it, &run).await;
    another_makes(&it, 3).await;
    let drops = it.app.scheduler.drop_task(app(), made_id(&it), None);
    drops.await.unwrap();
    it.app.scheduler.start_project(app()).await.unwrap();
    let changed = CountedIssue {
        title: "Fix it well",
        ..CountedIssue::new(3)
    };
    github.set_counted_issues(&[changed, CountedIssue::new(4)]);
    wakes_nobody(&it).await;

    github.set_counted_issues(&[changed]);
    wakes_nobody(&it).await;
    github.set_counted_issues(&[changed, CountedIssue::new(4)]);
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #4\n"));
}

fn made_id(it: &Talks) -> crate::task::TaskId {
    super::super::issues::tests::tasks_of(it, "app")[0].id
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_whose_person_turns_it_off_while_it_works_does_nothing_more() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    it.prompts(&run).await;
    reads(&it, &run).await;
    lets(&it, FromIssues::Off).await;
    let list = || asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    for error in [
        suggests(&it, &run, list()).await.unwrap_err(),
        reads_with(&it, &run, None, None).await.unwrap_err(),
    ] {
        assert!(error.contains("the person has turned off"), "{error}");
    }
    assert_eq!(it.show().await.said, [""; 0]);
    it.ends_turn(&run).await;
    // What the person asks for has nothing to do with that.
    let _there = it.attach().await;
    it.prompts(&run).await;
    reads(&it, &run).await;
    suggests(&it, &run, list()).await.unwrap();
    it.ends_turn(&run).await;
    exits(&it, &run).await;

    // It has not done what it was told, so it hears of it again once that is turned on.
    lets(&it, FromIssues::Suggest).await;
    let again = wakes(&it).await;
    assert!(message(&again).contains("\nin app: #3, #4\n"));
    leaves_out(&it, &again, &[3, 4]).await;
    exits(&it, &again).await;
    wakes_nobody(&it).await;
    // For another step, all of them are new.
    lets(&it, FromIssues::Add).await;
    let again = wakes(&it).await;
    let says = message(&again);
    assert!(says.contains("\nin app: #3, #4\n"), "{says}");
    assert!(
        says.contains("Nook adds the tasks of that list itself"),
        "{says}"
    );
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_person_who_opens_the_conversation_while_the_lead_is_woken_talks_as_always() {
    let (it, _github) = with(FromIssues::Add, &TWO).await;
    let run = wakes(&it).await;
    stops(&it, "app").await;
    it.prompts(&run).await;
    let lead = it.try_start().await.unwrap();
    assert!(lead.is_running);
    let there = it.attach().await;
    assert_eq!(it.runs(), 1, "it is the same program");
    it.ends_turn(&run).await;
    // They have seen the answer.
    assert_eq!(it.program().shown(), LeadState::Waiting);

    let told = it.prompts_with(&run, "Which ones?").await;
    assert!(!told.contains("from Nook and not"), "{told}");
    adds(&it, &run, asked_for_a_task("call-0")).await.unwrap();
    reads(&it, &run).await;
    let list = asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    let told = suggests(&it, &run, list).await.unwrap();
    // What they asked for is theirs to choose from.
    assert!(
        told.starts_with("The list is kept, and no task is made."),
        "{told}"
    );
    assert_eq!(made(&it), [0; 0]);
    wakes_nobody(&it).await;
    drop(there);
    it.ends_turn(&run).await;
    // A command of the lead could say that a message has come, and nobody is there to send one.
    it.prompts(&run).await;
    adds(&it, &run, asked_for_a_task("call-4"))
        .await
        .unwrap_err();
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn github_that_does_not_answer_wakes_nobody_and_says_so_until_it_does() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    github.fail(Some("no network"));
    wakes_nobody(&it).await;
    let says = "Nook could not look for new issues of app the last time: ";
    assert!(troubles(&it)[0].starts_with(says), "{:?}", troubles(&it));
    github.fail(None);
    let run = wakes(&it).await;
    assert_eq!(troubles(&it), [""; 0]);
    leaves_out(&it, &run, &[3, 4]).await;
    exits(&it, &run).await;

    // What the lead was told of stays known meanwhile.
    github.fail(Some("no network"));
    wakes_nobody(&it).await;
    let shown = it.show().await.said;
    assert!(shown.iter().any(|it| it.starts_with(says)), "{shown:?}");
    github.fail(None);
    wakes_nobody(&it).await;
}

/// GitHub answers about the issues and not about who wrote one of them.
#[tokio::test]
async fn an_issue_of_which_github_does_not_say_whether_it_counts_is_no_news_later() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    // One that nobody was told of is no news before GitHub says that it counts.
    github.hide_permissions(true);
    wakes_nobody(&it).await;
    github.hide_permissions(false);
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #3, #4\n"));
    leaves_out(&it, &run, &[3, 4]).await;
    exits(&it, &run).await;
    github.hide_permissions(true);
    wakes_nobody(&it).await;
    github.hide_permissions(false);
    wakes_nobody(&it).await;
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn one_project_that_cannot_be_asked_keeps_the_lead_of_a_group_from_no_other() {
    let (it, _api) = Talks::shop();
    let github = github(&it);
    github.set_counted_issues(&TWO);
    lets(&it, FromIssues::Suggest).await;
    let run = wakes(&it).await;
    let says = message(&run);
    assert!(
        says.contains("\nin app: #3, #4\n") && !says.contains("in api"),
        "{says}"
    );
    let says = "Nook could not look for new issues of api the last time: ";
    assert!(troubles(&it)[0].starts_with(says), "{:?}", troubles(&it));
}

#[tokio::test]
async fn nobody_is_woken_for_a_project_that_is_stopped() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    stops(&it, "app").await;
    wakes_nobody(&it).await;
    assert_eq!(troubles(&it), [""; 0]);
    it.app.scheduler.start_project(app()).await.unwrap();
    wakes(&it).await;
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn nobody_is_woken_near_the_limit_of_the_plan() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    is_near(&it, true);
    assert!(looks(&it).await);
    nobody_has(&it).await;
    assert_eq!(it.runs(), 0);
    is_near(&it, false);
    wakes(&it).await;
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn an_agent_that_cannot_be_given_a_message_is_not_started_and_the_person_hears_why() {
    let toml = super::super::fixture::TOML.replace("\"--\", \"{prompt}\"", "\"--ide\"");
    let it = Talks::with(&toml);
    let github = github(&it);
    github.set_counted_issues(&TWO);
    lets(&it, FromIssues::Suggest).await;
    looks(&it).await;
    until("Nook has given up the start", || !troubles(&it).is_empty()).await;
    let says = "Nook could not start the lead by itself, and tries it again: the agent \"claude\" does \
                not get a prompt when it runs interactively";
    assert!(troubles(&it)[0].starts_with(says), "{:?}", troubles(&it));
    assert_eq!(it.runs(), 0);
    // The person still can, and reads it there.
    until("nobody has it", || it.seat().try_alone().is_some()).await;
    let (lead, _) = it.start().await;
    assert!(
        lead.said.iter().any(|it| it.starts_with(says)),
        "{:?}",
        lead.said
    );
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_that_ends_before_it_has_answered_is_told_once_more_and_then_not_again() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    for _ in 0..2 {
        let run = wakes(&it).await;
        it.prompts(&run).await;
        exits(&it, &run).await;
    }
    wakes_nobody(&it).await;
    assert!(it.record().said.contains(&NEVER_ANSWERED.to_owned()));
    wakes_nobody(&it).await;
    // Something else is told.
    github.set_counted_issues(&[
        CountedIssue::new(3),
        CountedIssue::new(4),
        CountedIssue::new(5),
    ]);
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #5\n"));
}

/// What it could not read is no less new than before.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_that_github_did_not_answer_hears_of_the_issues_again() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    it.prompts(&run).await;
    github.fail(Some("no network"));
    reads_with(&it, &run, None, None).await.unwrap_err();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    github.fail(None);
    let again = wakes(&it).await;
    assert!(message(&again).contains("\nin app: #3, #4\n"));
    // It has a list this time, and ends before anybody hears of the end of its answer.
    it.prompts(&again).await;
    reads(&it, &again).await;
    let list = asked("call-1", &[], &[3, 4]);
    suggests(&it, &again, list).await.unwrap();
    exits(&it, &again).await;
    wakes_nobody(&it).await;
    assert!(!it.record().said.contains(&NEVER_ANSWERED.to_owned()));
    // What it once knew counts for no later message: it is started twice for each.
    github.set_counted_issues(&[CountedIssue::new(5)]);
    for _ in 0..2 {
        let run = wakes(&it).await;
        it.prompts(&run).await;
        it.ends_turn(&run).await;
        exits(&it, &run).await;
    }
    wakes_nobody(&it).await;
    assert!(it.record().said.contains(&NEVER_ANSWERED.to_owned()));
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_new_conversation_and_one_for_which_it_was_turned_off_and_on_begin_anew() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    it.prompts(&run).await;
    reads(&it, &run).await;
    let list = asked("call-1", &[], &[3, 4]);
    suggests(&it, &run, list).await.unwrap();
    // Both while it still answers.
    lets(&it, FromIssues::Off).await;
    lets(&it, FromIssues::Suggest).await;
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #3, #4\n"));
    leaves_out(&it, &run, &[3, 4]).await;
    exits(&it, &run).await;
    wakes_nobody(&it).await;
    // The same again is no change.
    lets(&it, FromIssues::Suggest).await;
    wakes_nobody(&it).await;

    let clears = it.app.scheduler.clear_lead(it.lead.clone());
    clears.await.unwrap();
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #3, #4\n"));
    assert_eq!(it.record().conversation(), 2);
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn the_next_daemon_tells_the_lead_again_what_it_has_not_answered() {
    let (mut it, _github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    it.prompts(&run).await;
    it.kill_daemon().await;
    it.start_daemon().await;
    // It looks after the lead of the one before first.
    drop(it.seat().alone().await);
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #3, #4\n"));
}

/// The loop looks as soon as a person changes something, and asks how much of the plan is used only
/// while something is on.
#[tokio::test]
async fn the_daemon_begins_and_ends_to_look_when_a_person_says_so() {
    let (it, _github) = with(FromIssues::Off, &TWO).await;
    let meter = Arc::new(Meter::new(kinds()));
    let mut tasks = tokio::task::JoinSet::new();
    let looks = it.app.scheduler.clone();
    tasks.spawn(looks.wake_leads(Duration::from_hours(1), Arc::clone(&meter)));
    for kind in kinds() {
        let meter = Arc::clone(&meter);
        let cannot_tell = || std::future::ready(Finding::NotUsed);
        tasks.spawn(async move { meter.run(kind, true, cannot_tell).await });
    }
    assert_eq!(meter.watching(), 0);
    lets(&it, FromIssues::Suggest).await;
    until("the lead is woken", || it.runs() == 1).await;
    assert_eq!(meter.watching(), 1);
    lets(&it, FromIssues::Off).await;
    until("nobody asks anymore", || meter.watching() == 0).await;
}
