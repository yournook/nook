use std::fs;

use nook_agent::{Kind, Limit, LimitKind, Report};
use nook_test_support::{CountedIssue, FakeGitHub};
use tokio::time::timeout;

use super::super::add_task::tests::{adds, asked as asked_for_a_task};
use super::super::fixture::{CHOSEN, CODEX, FROM_NOOK, Run, Talks, app, project};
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
    let (runs, has_program) = (it.runs(), it.seat().program().is_some());
    assert!(!looks(it).await);
    // Whoever starts one has the lead for itself until it runs. Its script may not have begun then.
    nobody_has(it).await;
    assert_eq!(it.seat().program().is_some(), has_program);
    assert_eq!(it.runs(), runs);
}

/// Lets the program of `run` end by itself.
pub(in crate::scheduler::lead) async fn exits(it: &Talks, run: &Run) {
    run.begins("exit 0");
    it.until_over().await;
}

/// The lead of `run` answers the message of Nook with a list that leaves out all of these issues.
async fn leaves_out(it: &Talks, run: &Run, issues: &[u64]) {
    it.hears_nook(run).await;
    reads(it, run).await;
    let list = asked(&format!("leaves-{}", it.runs()), &[], issues);
    suggests(it, run, list).await.unwrap();
    it.ends_turn(run).await;
}

/// What the program of `run` was started with as its message.
pub(in crate::scheduler::lead) fn message(run: &Run) -> String {
    let args = run.args();
    let at = args.iter().position(|arg| arg.starts_with(FROM_NOOK));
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
    // Each of the two parts is enough.
    let sets = it.app.scheduler.let_lead(of_app.clone(), None, Some(true));
    let may = sets.await.unwrap();
    assert_eq!((may.issues, may.small_things), (FromIssues::Off, true));
    assert_eq!(leads(&it), std::slice::from_ref(&of_app));
    let sets = it.app.scheduler.let_lead(of_app.clone(), None, Some(false));
    sets.await.unwrap();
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
    assert_eq!((may.issues, may.small_things), (FromIssues::Add, false));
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

    let told = it.hears_nook(&run).await;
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
    it.hears_nook(&again).await;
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
    it.hears_nook(&run).await;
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
    it.hears_nook(&run).await;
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

/// Nobody has talked with the lead yet, so there are no notes that could say it.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn what_keeps_nook_from_beginning_a_conversation_is_in_the_status() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    github.fail(Some("no network"));
    wakes_nobody(&it).await;
    let leads = it.app.scheduler.leads().await.unwrap();
    let status = leads.into_iter().find(|status| status.of == it.lead);
    let status = status.unwrap();
    assert!(status.lead.is_none());
    let says = "Nook could not look for new issues of app the last time: ";
    assert!(status.plans[0].starts_with(says), "{:?}", status.plans);
    // Nobody has asked GitHub again, so it holds also while Nook waits for the plan.
    is_near(&it, true);
    assert!(looks(&it).await);
    assert!(troubles(&it)[0].starts_with(says), "{:?}", troubles(&it));
}

/// The lead is not given the text of one that is too long, and cannot name it in a list.
/// docs/lead.md#what-it-may-do-without-being-asked
/// Whoever breaks an answer off does not want the same again, but who turns it on after that does.
#[tokio::test]
async fn an_answer_that_is_broken_off_after_a_change_of_the_settings_counts_for_nothing() {
    for is_changed in [false, true] {
        let (it, _github) = with(FromIssues::Suggest, &TWO).await;
        let run = wakes(&it).await;
        it.hears_nook(&run).await;
        if is_changed {
            lets(&it, FromIssues::Off).await;
            lets(&it, FromIssues::Suggest).await;
        }
        it.hears(&run, Said::Interrupted).await.unwrap();
        exits(&it, &run).await;
        if is_changed {
            let run = wakes(&it).await;
            assert!(message(&run).contains("\nin app: #3, #4\n"));
        } else {
            wakes_nobody(&it).await;
        }
    }
}

#[tokio::test]
async fn nobody_is_woken_while_nook_cannot_read_what_the_lead_was_told() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    leaves_out(&it, &run, &[3, 4]).await;
    exits(&it, &run).await;
    let file = it.app.nook.lead_woken(&it.lead, 1);
    fs::write(&file, "{").unwrap();
    wakes_nobody(&it).await;
    let says = troubles(&it).join("\n");
    let expected = "Nook cannot look now for what is new: could not read ";
    assert!(says.starts_with(expected), "{says}");
}

#[tokio::test]
async fn an_issue_that_no_list_names_does_not_wake_the_lead_for_ever() {
    let long = CountedIssue {
        body: "a".repeat(49 * 1024).leak(),
        ..CountedIssue::new(9)
    };
    let (it, _github) = with(FromIssues::Suggest, &[CountedIssue::new(3), long]).await;
    // The first list has something new, and the others do not.
    for call in ["call-1", "call-2", "call-3"] {
        let run = wakes(&it).await;
        it.hears_nook(&run).await;
        reads(&it, &run).await;
        let list = asked(call, &[], &[3]);
        suggests(&it, &run, list).await.unwrap();
        it.ends_turn(&run).await;
        exits(&it, &run).await;
    }
    wakes_nobody(&it).await;
    let said = it.show().await.said;
    assert!(said.contains(&NEVER_ANSWERED.to_owned()), "{said:?}");
    wakes_nobody(&it).await;
}

/// A list from which the person was to choose must not become tasks.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_that_may_add_tasks_since_it_was_woken_is_told_so_before_it_does() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    it.hears_nook(&run).await;
    reads(&it, &run).await;
    lets(&it, FromIssues::Add).await;
    let list = asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    let error = suggests(&it, &run, list).await.unwrap_err();
    assert!(error.contains("the person has changed what"), "{error}");
    assert_eq!(made(&it), [0; 0]);
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    let again = wakes(&it).await;
    assert!(message(&again).contains("\nin app: #3, #4\n"));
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
        it.hears_nook(&run).await;
        exits(&it, &run).await;
    }
    wakes_nobody(&it).await;
    assert!(it.record().said.contains(&NEVER_ANSWERED.to_owned()));
    wakes_nobody(&it).await;
    // Something else is told, and as often.
    github.set_counted_issues(&[
        CountedIssue::new(3),
        CountedIssue::new(4),
        CountedIssue::new(5),
    ]);
    never_answers(&it, "#5").await;
    // So is one that was closed meanwhile.
    github.set_counted_issues(&[CountedIssue::new(3)]);
    wakes_nobody(&it).await;
    github.set_counted_issues(&TWO);
    never_answers(&it, "#4").await;
    // Whoever begins a new conversation wants all of it to be tried again.
    let clears = || it.app.scheduler.clear_lead(it.lead.clone());
    clears().await.unwrap();
    let run = wakes(&it).await;
    exits(&it, &run).await;
    clears().await.unwrap();
    never_answers(&it, "#3, #4").await;
}

/// The lead is woken for these issues as often as Nook tries it, and ends each time without an answer.
async fn never_answers(it: &Talks, issues: &str) {
    for _ in 0..MOST_STARTS {
        let run = wakes(it).await;
        let says = message(&run);
        assert!(says.contains(&format!("\nin app: {issues}\n")), "{says}");
        exits(it, &run).await;
    }
    wakes_nobody(it).await;
}

/// What is new can be another thing each time, such as while GitHub answers only now and then.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_that_never_answers_is_not_woken_for_ever_because_something_else_is_new() {
    let [three, four] = TWO;
    let (it, github) = with(FromIssues::Suggest, &[three]).await;
    for issues in [[three], [four]] {
        github.set_counted_issues(&issues);
        let run = wakes(&it).await;
        exits(&it, &run).await;
    }
    github.set_counted_issues(&[three]);
    wakes_nobody(&it).await;
    assert!(it.record().said.contains(&NEVER_ANSWERED.to_owned()));
}

/// Codex has no place for a message among the arguments of a lead, and gets it behind them.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_with_codex_is_woken_in_a_new_conversation_and_in_one_that_goes_on() {
    let it = Talks::with(CODEX);
    let github = github(&it);
    github.set_counted_issues(&TWO);
    lets(&it, FromIssues::Suggest).await;
    for number in 1..=2 {
        assert!(!looks(&it).await);
        let run = Run(it.app.home.path().join(format!("run-{number}")));
        until("the lead is woken", || run.0.join("started").exists()).await;
        assert_eq!(troubles(&it), [""; 0]);
        let args = run.args();
        let at = args.iter().position(|arg| arg.starts_with(FROM_NOOK));
        let before = &args[..at.expect("it has the message")];
        assert_eq!(before.last().unwrap(), "--");
        assert_eq!(run.option("--model").as_deref(), Some("large"));
        let goes_on = (number == 2).then_some(CHOSEN);
        assert_eq!(run.option("resume").as_deref(), goes_on);
        assert!(message(&run).contains("\nin app: #3, #4\n"));

        it.codex_remembers(CHOSEN);
        it.hears_in(&run, CHOSEN, Said::Started).await.unwrap();
        let text = run.told();
        let hears = it.hears_text(&run, CHOSEN, Some(&text), Said::Prompted);
        hears.await.unwrap();
        assert_eq!(it.program().made_woken(), Some(0));
        exits(&it, &run).await;
    }
}

/// The hook can miss the message of Nook. Whatever the person asks for then is theirs.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_message_of_the_person_is_not_taken_for_that_of_nook() {
    let (it, _github) = with(FromIssues::Add, &TWO).await;
    let run = wakes(&it).await;
    stops(&it, "app").await;
    let _there = it.attach().await;
    let told = it.prompts_with(&run, "Which issues can begin?").await;
    assert!(!told.contains(WOKEN), "{told}");
    adds(&it, &run, asked_for_a_task("call-0")).await.unwrap();
    reads(&it, &run).await;
    let list = asked("call-1", &[task(3, &[]), task(4, &[])], &[]);
    let told = suggests(&it, &run, list).await.unwrap();
    assert!(told.contains("no task is made"), "{told}");
    it.ends_turn(&run).await;
    looks(&it).await;
    assert_eq!(made(&it), [0; 0]);
}

/// Whoever has seen a list and chosen nothing of it does not want Nook to do it.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn what_the_lead_has_listed_for_the_person_wakes_nobody_until_it_changes() {
    let (it, github) = with(FromIssues::Add, &TWO).await;
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    it.prompts(&run).await;
    reads(&it, &run).await;
    let list = asked("call-1", &[task(3, &[])], &[4]);
    suggests(&it, &run, list).await.unwrap();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    wakes_nobody(&it).await;
    assert_eq!(made(&it), [0; 0]);

    let four = CountedIssue {
        body: "It is broken since Monday.",
        ..CountedIssue::new(4)
    };
    github.set_counted_issues(&[CountedIssue::new(3), four]);
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #4\n"));
    // It changes once more before the lead reads it, and that is what counts then.
    let four = CountedIssue {
        body: "It is broken since Sunday.",
        ..four
    };
    github.set_counted_issues(&[CountedIssue::new(3), four]);
    leaves_out(&it, &run, &[3, 4]).await;
    exits(&it, &run).await;
    wakes_nobody(&it).await;
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn what_nook_found_for_a_conversation_that_is_over_counts_for_no_other() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    let talks = async || {
        let (_, run) = it.start_heard().await;
        exits(&it, &run).await;
    };
    talks().await;
    let lead = it.lead.clone();
    let looks_for = it.app.scheduler.blocking(move |this| {
        let turn = this.0.leads.wakes().turn(&lead);
        this.news_for(&lead, turn)
            .0
            .expect("there is something new")
    });
    let wake = looks_for.await;
    let clears = it.app.scheduler.clear_lead(it.lead.clone());
    clears.await.unwrap();
    let wakes_with = async || {
        let runs = it.runs();
        let (scheduler, lead) = (&it.app.scheduler, it.lead.clone());
        scheduler.wake(lead, wake.clone(), Vec::new()).await;
        nobody_has(&it).await;
        assert!(it.seat().program().is_none());
        assert_eq!(it.runs(), runs);
    };
    wakes_with().await;
    talks().await;
    wakes_with().await;
    // Nor does an answer that was broken off just before that.
    let (lead, of_first) = (it.lead.clone(), wake.clone());
    let notes = it.app.scheduler.blocking(move |this| {
        this.note_all_told(&lead, 1, &of_first, &[]);
    });
    notes.await;
    assert_eq!(it.record().conversation(), 2);
    let run = wakes(&it).await;
    assert!(message(&run).contains("\nin app: #3, #4\n"));
}

/// What was told while Nook asked GitHub is not told once more.
#[tokio::test]
async fn a_list_that_is_made_while_nook_looks_leaves_nothing_to_wake_for() {
    let (it, _github) = with(FromIssues::Suggest, &TWO).await;
    let (_, run) = it.start_heard().await;
    it.remembers(&run.session());
    let lead = it.lead.clone();
    let looks_for = it.app.scheduler.blocking(move |this| {
        let turn = this.0.leads.wakes().turn(&lead);
        this.news_for(&lead, turn)
            .0
            .expect("there is something new")
    });
    let wake = looks_for.await;
    it.prompts(&run).await;
    reads(&it, &run).await;
    suggests(&it, &run, asked("call-1", &[], &[3, 4]))
        .await
        .unwrap();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    let (scheduler, lead) = (&it.app.scheduler, it.lead.clone());
    scheduler.wake(lead, wake, Vec::new()).await;
    nobody_has(&it).await;
    assert_eq!(it.runs(), 1);
}

/// A list of the first five of these issues, for which it has room, and that leaves out the others.
fn full(call: &str, issues: &[u64]) -> crate::lead::protocol::AskedSuggestion {
    let (first, others) = issues.split_at(5);
    let tasks: Vec<_> = first.iter().map(|it| task(*it, &[])).collect();
    let mut list = asked(call, &tasks, others);
    for left in &mut list.left_out {
        left.no_room = true;
    }
    list
}

const LATER: &str = "\nin app: #8, #9, #10, #11, #12, #13, #14\n";

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_hears_again_of_the_issues_without_room_once_tasks_have_started_or_are_gone() {
    let all: Vec<u64> = (3..=14).collect();
    let issues: Vec<_> = all.iter().copied().map(CountedIssue::new).collect();
    let (it, _github) = with(FromIssues::Add, &issues).await;
    let run = wakes(&it).await;
    stops(&it, "app").await;
    it.hears_nook(&run).await;
    reads(&it, &run).await;
    suggests(&it, &run, full("call-1", &all)).await.unwrap();
    assert_eq!(made(&it), all[..5]);
    // It says nothing of those that come back.
    assert_eq!(it.show().await.did.len(), 5);
    it.ends_turn(&run).await;
    exits(&it, &run).await;

    let waits = async || {
        let lead = it.lead.clone();
        let looks_for = it.app.scheduler.blocking(move |this| {
            let open = (8..=14).map(|number| (number, String::new())).collect();
            this.without_room(&lead, 1, &app(), FromIssues::Add, &open)
        });
        looks_for.await.unwrap().len()
    };
    assert_eq!(waits().await, 7);
    for task in super::super::issues::tests::tasks_of(&it, "app") {
        let drops = it.app.scheduler.drop_task(app(), task.id, None);
        drops.await.unwrap();
    }
    assert_eq!(waits().await, 0);
    it.app.scheduler.start_project(app()).await.unwrap();
    let run = wakes(&it).await;
    let says = message(&run);
    assert!(says.contains(LATER), "{says}");
}

/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_that_only_suggests_goes_on_once_the_person_has_chosen() {
    let all: Vec<u64> = (3..=14).collect();
    let issues: Vec<_> = all.iter().copied().map(CountedIssue::new).collect();
    let (it, _github) = with(FromIssues::Suggest, &issues).await;
    let run = wakes(&it).await;
    it.hears_nook(&run).await;
    reads(&it, &run).await;
    suggests(&it, &run, full("call-1", &all)).await.unwrap();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    // A new list would take the place of the one from which they have not chosen yet.
    wakes_nobody(&it).await;

    let (_, run) = it.start_heard().await;
    stops(&it, "app").await;
    let there = it.attach().await;
    sends(&it, &run, "2").await;
    assert_eq!(made(&it), [4]);
    drop(there);
    exits(&it, &run).await;
    let drops = it.app.scheduler.drop_task(app(), made_id(&it), None);
    drops.await.unwrap();
    it.app.scheduler.start_project(app()).await.unwrap();
    let run = wakes(&it).await;
    let says = message(&run);
    assert!(says.contains(LATER), "{says}");
}

/// What it could not read is no less new than before.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn a_lead_that_github_did_not_answer_hears_of_the_issues_again() {
    let (it, github) = with(FromIssues::Suggest, &TWO).await;
    let run = wakes(&it).await;
    it.hears_nook(&run).await;
    github.fail(Some("no network"));
    reads_with(&it, &run, None, None).await.unwrap_err();
    it.ends_turn(&run).await;
    exits(&it, &run).await;
    github.fail(None);
    let again = wakes(&it).await;
    assert!(message(&again).contains("\nin app: #3, #4\n"));
    // It has a list this time, and ends before anybody hears of the end of its answer.
    it.hears_nook(&again).await;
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
        it.hears_nook(&run).await;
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
    it.hears_nook(&run).await;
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
    it.hears_nook(&run).await;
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

/// GitHub is asked at each look, and what is used of the plan changes often.
#[tokio::test]
async fn a_change_of_the_plan_is_a_reason_to_look_only_for_a_lead_that_waits_for_it() {
    let (it, github) = with(FromIssues::Suggest, &[]).await;
    let meter = Arc::new(Meter::new(kinds()));
    let mut tasks = tokio::task::JoinSet::new();
    let looks = it.app.scheduler.clone();
    tasks.spawn(looks.wake_leads(Duration::from_hours(1), Arc::clone(&meter)));
    for kind in kinds() {
        let meter = Arc::clone(&meter);
        let cannot_tell = || std::future::ready(Finding::NotUsed);
        tasks.spawn(async move { meter.run(kind, true, cannot_tell).await });
    }
    until("the first look", || !github.requests().is_empty()).await;
    // From now on the time goes on only while nothing has anything to do.
    tokio::time::pause();
    sleep(Duration::from_secs(1)).await;
    let asked = github.requests();
    meter.refresh();
    sleep(Duration::from_secs(1)).await;
    assert_eq!(github.requests(), asked);
    sleep(Duration::from_hours(1)).await;
    assert!(github.requests().len() > asked.len(), "it still looks");
}

/// A person who breaks the answer off after the list was made does not want the same again, but what had
/// no room is still to come.
/// docs/lead.md#what-it-may-do-without-being-asked
#[tokio::test]
async fn an_answer_that_is_broken_off_after_its_list_leaves_the_issues_without_room() {
    let all: Vec<u64> = (3..=14).collect();
    let issues: Vec<_> = all.iter().copied().map(CountedIssue::new).collect();
    let (it, _github) = with(FromIssues::Add, &issues).await;
    let run = wakes(&it).await;
    stops(&it, "app").await;
    it.hears_nook(&run).await;
    reads(&it, &run).await;
    suggests(&it, &run, full("call-1", &all)).await.unwrap();
    it.hears(&run, Said::Interrupted).await.unwrap();
    exits(&it, &run).await;
    for task in super::super::issues::tests::tasks_of(&it, "app") {
        let drops = it.app.scheduler.drop_task(app(), task.id, None);
        drops.await.unwrap();
    }
    it.app.scheduler.start_project(app()).await.unwrap();
    let says = message(&wakes(&it).await);
    assert!(says.contains(LATER), "{says}");
}
