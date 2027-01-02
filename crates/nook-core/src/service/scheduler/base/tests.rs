//! Protects `docs/task-model.md#where-a-task-starts`.

mod halfway;
mod settings;
mod update;

use std::collections::BTreeMap;
use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_protocol::base::{SettingsFrom, StartedFrom, WhyHere};
use nook_protocol::worktree::{KeptBecause, Outcome};
use nook_test_support::{git, wait_until_exists};
use tokio::time::{Instant, advance, pause, resume, timeout};

use super::fixture::{OnGitHub, TOML, home_settings, start_of};
use super::{Answer, LIMIT};
use crate::records::github_base::{Known, heard, whom_to_ask};
use crate::records::pull_request::event::samples::sample_status;
use crate::records::status::TaskDetails;
use crate::records::task::TaskState;
use crate::repository::bases::has_commit;
use crate::repository::git::STARTS;
use crate::run::refs::pulled::newest_of;
use crate::run::start::base::Asked;
use crate::service::protocol::Response;
use crate::service::scheduler::fixture::until;
use crate::service::scheduler::follow::Fetches;
use crate::service::scheduler::{Scheduler, Work};
use crate::system::environment::Environment;

const WRITES: &str = "echo mine > added";

fn here(why: WhyHere) -> StartedFrom {
    StartedFrom::Here { why }
}

const fn on_github(newer: u32, is_from_now: bool) -> StartedFrom {
    StartedFrom::GitHub { newer, is_from_now }
}

#[track_caller]
fn started(details: &TaskDetails, commit: &str, from: &StartedFrom) {
    assert_eq!(details.task.state, TaskState::Passed, "{details:?}");
    assert_eq!(start_of(details), (commit, Some(from)));
}

#[tokio::test]
async fn a_task_starts_at_what_github_has_if_the_branch_here_is_a_part_of_that() {
    let on = OnGitHub::new();
    let same = on.main();
    started(&on.run(WRITES).await, &same, &on_github(0, true));

    let theirs = on.others_push("code", "theirs\n");
    let task = on
        .run("test \"$(cat code)\" = theirs; echo mine > added")
        .await;
    started(&task, &theirs, &on_github(1, true));
    assert_eq!(on.main(), same, "the branch here never moves by itself");
}

#[tokio::test]
async fn a_default_branch_with_another_name_than_main_is_used_and_named() {
    let on = OnGitHub::with_default_branch("develop");
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let develop = || on.app.repo.git(&["rev-parse", "develop"]);
    let here = develop();
    let theirs = on.others_push("code", "theirs\n");

    let task = on.run(WRITES).await;
    started(&task, &theirs, &on_github(1, true));
    let base = task.start.as_ref().unwrap().base.as_ref().unwrap();
    assert_eq!(base.branch, "develop");
    let told = task.start.as_ref().unwrap().explain(None);
    assert!(told.contains("Started at develop on GitHub"), "{told}");
    assert_eq!(develop(), here);

    let status = scheduler.base_status(project).await.unwrap();
    assert_eq!(status.update(), "Update develop");
    let updated = on.update().await.unwrap();
    assert_eq!(updated.to_string(), "Updated develop with 1 commit");
    assert_eq!(develop(), theirs);
    let status = scheduler.base_status(project).await.unwrap();
    assert!(!status.can_update());
}

/// The first answer names the branch, so it takes a second question.
#[tokio::test]
async fn a_base_branch_that_github_newly_names_is_asked_for_at_once() {
    for is_here in [true, false] {
        let on = OnGitHub::new();
        if is_here {
            on.app.repo.git(&["branch", "develop"]);
        }
        let base = format!("{TOML}[worktree]\nbase = \"develop\"\n");
        on.others_push("nook.toml", &base);
        let theirs = on.others_push_to("develop", "code", "theirs\n");
        let only_there = |is_from_now| StartedFrom::OnlyOnGitHub { is_from_now };
        let (online, offline) = if is_here {
            (on_github(2, true), on_github(2, false))
        } else {
            (only_there(true), only_there(false))
        };
        let first = on.run(WRITES).await;
        started(&first, &theirs, &online);

        on.is_offline();
        started(&on.run(WRITES).await, &theirs, &offline);

        on.answers();
        let mut new = on.app.new_task();
        new.work = Work::Prompt("echo more > more".to_owned());
        new.after = vec![first.task.id];
        let id = on.app.scheduler.request(new).await.unwrap().id;
        let next = on.app.end(id).await;
        assert_eq!(next.state, TaskState::Passed, "{}", next.reason);

        let project = on.app.project.clone();
        let cleaned = on.app.scheduler.clean(project, id).await.unwrap();
        let base = "develop".to_owned();
        let kept = Outcome::BranchKept(KeptBecause::Unmerged { base });
        assert_eq!(cleaned.outcome, kept);
    }
}

#[tokio::test]
async fn commits_of_the_person_that_github_does_not_have_count() {
    for theirs in [false, true] {
        let on = OnGitHub::new();
        if theirs {
            on.others_push("code", "theirs\n");
        }
        let mine = on.app.repo.write("mine", "").commit("not pushed");
        let own = here(WhyHere::OwnCommits { count: 1 });
        started(&on.run(WRITES).await, &mine, &own);
    }
}

#[tokio::test]
async fn a_task_starts_here_if_github_has_no_such_branch_or_is_not_asked() {
    type Change = fn(&OnGitHub);
    let changes: [(Change, WhyHere); 3] = [
        (
            |on| {
                on.app.repo.git(&["remote", "remove", "origin"]);
            },
            WhyHere::NotOnGitHub,
        ),
        (OnGitHub::has_no_main, WhyHere::NoBranch),
        (
            |on| home_settings(&on.app.home, "[worktree]\ntake_in_base = false\n"),
            WhyHere::TurnedOff,
        ),
    ];
    for (change, why) in changes {
        let on = OnGitHub::new();
        on.others_push("code", "theirs\n");
        let asks = why != WhyHere::TurnedOff;
        change(&on);
        let before = on.questions();
        let task = on.run(WRITES).await;
        started(&task, &on.main(), &here(why));
        assert!(asks || on.questions() == before, "nobody is asked");
    }
}

#[tokio::test]
async fn a_github_that_does_not_answer_stops_no_start() {
    let on = OnGitHub::new();
    let first = on.main();
    on.is_offline();
    started(&on.run(WRITES).await, &first, &here(WhyHere::NoAnswer));

    on.answers();
    let theirs = on.others_push("code", "theirs\n");
    started(&on.run(WRITES).await, &theirs, &on_github(1, true));
    on.is_offline();
    on.others_push("code", "later\n");
    // What it said before is still newer than the branch here.
    started(&on.run(WRITES).await, &theirs, &on_github(1, false));
}

#[tokio::test]
async fn a_start_waits_no_longer_than_the_limit_and_the_next_one_has_the_answer() {
    let on = OnGitHub::new();
    let theirs = on.others_push("code", "theirs\n");
    on.hangs_once();
    let mut new = on.app.new_task();
    new.work = Work::Prompt(WRITES.to_owned());
    let id = on.app.scheduler.request(new).await.unwrap().id;
    on.until_it_hangs().await;

    pause();
    advance(LIMIT).await;
    resume();
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    // Before its gates, it has taken in what GitHub answered in the end.
    let details = on.details(id).await;
    assert_eq!(start_of(&details).1, Some(&here(WhyHere::NoAnswer)));

    on.goes_on();
    // Until then, the next run would join the question.
    let is_over = || !on.app.scheduler.asking().contains_key(&on.app.project);
    until("the question is over", is_over).await;
    assert!(Known::read(&on.app.nook, &on.app.project).has_named("main", &theirs));
    on.is_offline();
    started(&on.run(WRITES).await, &theirs, &on_github(1, false));
}

#[tokio::test]
async fn runs_that_start_at_the_same_time_share_one_question() {
    let on = OnGitHub::new();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    on.hangs_once();
    let mut questions = [(); 5].map(|()| scheduler.ask_for_base(project));
    on.until_it_hangs().await;
    questions[4] = scheduler.ask_for_base(project);
    on.goes_on();
    for mut question in questions {
        let answer = question.wait_for(Option::is_some).await.unwrap().clone();
        assert!(matches!(answer, Some(Answer::Kept)), "{answer:?}");
    }
    assert_eq!(on.questions(), 1);

    let asked = scheduler.ask_before_a_run(project).await;
    assert_eq!((asked, on.questions()), (Asked::Answered, 2));
}

#[tokio::test]
async fn a_task_that_needs_another_one_starts_as_before() {
    let on = OnGitHub::new();
    let first = on.app.run(WRITES).await;
    on.others_push("code", "theirs\n");
    let mut new = on.app.new_task();
    new.after = vec![first.id];
    let id = on.app.scheduler.request(new).await.unwrap().id;
    on.app.end(id).await;
    let details = on.details(id).await;
    assert_eq!(start_of(&details).1, None, "{details:?}");
    assert_eq!(details.start.unwrap().contains, [first.id]);
}

#[tokio::test]
async fn a_start_a_retry_and_a_recheck_have_the_gates_of_github() {
    let on = OnGitHub::new();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let theirs = TOML.replace("\"test\"", "\"theirs\"");
    on.others_push("nook.toml", &theirs.replace("\"true\"", "\"false\""));
    let has_theirs = |details: &TaskDetails| {
        let last = details.checks.last().unwrap();
        assert_eq!(last.result.name, "theirs", "{details:?}");
        let from = SettingsFrom::GitHub {
            branch: "main".to_owned(),
            newer: 1,
        };
        assert_eq!(details.settings_from, Some(from));
    };
    let first = on.run(WRITES).await;
    let id = first.task.id;
    has_theirs(&first);

    scheduler
        .recheck(project.clone(), id, Vec::new())
        .await
        .unwrap();
    on.app.end(id).await;
    has_theirs(&on.details(id).await);

    scheduler
        .retry(project.clone(), id, None, None)
        .await
        .unwrap();
    on.app.end(id).await;
    has_theirs(&on.details(id).await);

    let status = scheduler.base_status(project).await.unwrap();
    assert_eq!(
        status.on_github.map(|it| (it.ahead, it.behind)),
        Some((0, 1))
    );
    assert!(status.settings.is_some());
}

#[tokio::test]
async fn a_recheck_asks_github_only_if_nothing_is_known_of_it() {
    let on = OnGitHub::with(&TOML.replace("\"true\"", "\"false\""));
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    on.is_offline();
    let id = on.run(WRITES).await.task.id;
    on.answers();
    for is_known in [false, true] {
        let before = on.questions();
        let recheck = scheduler.recheck(project.clone(), id, Vec::new());
        recheck.await.unwrap();
        on.app.end(id).await;
        assert_eq!(on.questions() == before, is_known);
    }
}

#[tokio::test]
async fn a_task_passes_if_the_base_branch_is_updated_meanwhile() {
    let on = OnGitHub::new();
    let theirs = on.others_push("code", "theirs\n");
    for is_online in [true, false] {
        let go = on.app.home.path().join("go");
        let waits = wait_until_exists(&format!("'{}'", go.display()));
        let id = {
            let mut new = on.app.new_task();
            new.work = Work::Prompt(format!(
                "echo {is_online} > added; : > '{}/runs'; {waits}",
                on.app.home.path().display()
            ));
            on.app.scheduler.request(new).await.unwrap().id
        };
        let runs = on.app.home.path().join("runs");
        until("the agent runs", || runs.exists()).await;
        let to = if is_online {
            theirs.clone()
        } else {
            on.others_push("code", "later\n")
        };
        assert_eq!(on.update().await.unwrap().to, to);
        assert_eq!(on.main(), to);
        if !is_online {
            on.is_offline();
        }
        fs::write(&go, "").unwrap();
        let task = on.app.end(id).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        fs::remove_file(&go).unwrap();
        fs::remove_file(&runs).unwrap();
    }
}

/// Here, the branch does not have it yet.
#[tokio::test]
async fn what_others_pushed_of_an_earlier_task_is_not_merged_again() {
    let on = OnGitHub::new();
    let first = on.app.run(WRITES).await;
    on.pushed_as_main(first.commit.as_deref().unwrap());
    let theirs = on.others_push("code", "theirs\n");
    let mut new = on.app.new_task();
    new.after = vec![first.id];
    let id = on.app.scheduler.request(new).await.unwrap().id;
    on.app.end(id).await;
    assert_eq!(start_of(&on.details(id).await).0, theirs);
}

#[tokio::test]
async fn an_update_of_a_task_brings_what_github_has_now() {
    let on = OnGitHub::new();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let first = on.app.run(WRITES).await;
    on.pushed_as_main(first.commit.as_deref().unwrap());
    let (first, worktree) = (first.id, first.worktree);
    on.others_push("code", "theirs\n");
    on.update().await.unwrap();
    let mut new = on.app.new_task();
    new.work = Work::Prompt("echo second > second".to_owned());
    new.after = vec![first];
    let second = scheduler.request(new).await.unwrap().id;
    assert_eq!(on.app.end(second).await.state, TaskState::Passed);

    // Without an answer, the first one does not get what the second one has started with.
    on.is_offline();
    let adds = ["commit", "-q", "--allow-empty", "-m", "by a person"];
    git(&worktree, &adds);
    let seen = Some(git(&worktree, &["rev-parse", "HEAD"]));
    let again = scheduler.recheck_seen(project.clone(), first, Vec::new(), seen);
    again.await.unwrap();
    assert_eq!(on.app.end(first).await.state, TaskState::Passed);
    on.answers();
    let later = on.others_push("code", "later\n");
    scheduler.ask_github(project).await;

    scheduler.update(project.clone(), second).await.unwrap();
    assert_eq!(on.app.end(second).await.state, TaskState::Passed);
    let start = on.details(second).await.start.unwrap().commit;
    let repo = on.app.repo.path();
    let base = git(repo, &["merge-base", &start, &later]);
    assert_eq!(base, later);
}

/// What is said of the start is about the commit of that time.
#[tokio::test]
async fn the_details_keep_the_first_commit_if_a_newer_one_was_taken_in() {
    let on = OnGitHub::new();
    let first = on.main();
    let home = on.app.home.path().to_owned();
    let waits = wait_until_exists(&format!("'{}'", home.join("go").display()));
    let mut new = on.app.new_task();
    let runs = home.join("runs");
    let script = format!("echo mine > added; : > '{}'; {waits}", runs.display());
    new.work = Work::Prompt(script);
    let id = on.app.scheduler.request(new).await.unwrap().id;
    until("the agent runs", || runs.exists()).await;
    let later = on.others_push("code", "theirs\n");
    fs::write(home.join("go"), "").unwrap();
    assert_eq!(on.app.end(id).await.state, TaskState::Passed);
    let start = on.details(id).await.start.unwrap();
    assert_eq!((start.first, start.commit), (Some(first), later));
    assert_eq!(start.base.unwrap().from, on_github(0, true));

    let next = on.run(WRITES).await;
    assert_eq!(next.start.unwrap().first, None);
}

#[tokio::test]
async fn a_client_hears_of_a_pull_also_if_nothing_runs() {
    let on = OnGitHub::new();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let theirs = on.others_push("code", "theirs\n");
    on.run(WRITES).await;
    let mut client = scheduler.subscribe(project.clone(), None).await.unwrap();
    let limit = Duration::from_secs(30);
    // So time passes only while nobody has anything to do.
    pause();
    let told = loop {
        // The same wait goes on after the pull, because a new one begins with a look.
        let mut next = std::pin::pin!(client.next());
        if timeout(Duration::from_secs(1), &mut next).await.is_err() {
            let args = ["update-ref", "refs/heads/main", &theirs];
            on.app.repo.git(&args);
            break timeout(limit, next).await.expect("it is told").unwrap();
        }
    };
    let [Response::ProjectBase { base: Some(base) }] = &*told else {
        panic!("{told:?}");
    };
    assert_eq!((&base.here, base.behind()), (&theirs, None));
}

/// Time passes only while nobody has anything to do.
#[tokio::test]
async fn a_client_hears_of_an_update_at_once() {
    let on = OnGitHub::new();
    let theirs = on.others_push("code", "theirs\n");
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let mut client = scheduler.subscribe(project.clone(), None).await.unwrap();
    let is_theirs = |told: &Response| matches!(told, Response::ProjectBase { base: Some(base) } if base.here == theirs);
    client.next().await.unwrap();
    pause();
    let mut since = None;
    let update = async {
        on.update().await.unwrap();
        since = Some(Instant::now());
    };
    let hears = async {
        while !client.next().await.unwrap().iter().any(is_theirs) {}
        Instant::now()
    };
    let ((), told) = tokio::join!(update, hears);
    assert_eq!(told, since.unwrap());
}

/// Every client has it read every second while a task runs.
#[tokio::test]
async fn to_read_the_base_branch_again_starts_no_git() {
    let on = OnGitHub::new();
    on.others_push("code", "theirs\n");
    on.run(WRITES).await;
    let read = || {
        let before = STARTS.get();
        let scheduler = &on.app.scheduler;
        let status = scheduler.read_base_status(&on.app.project).unwrap();
        (status, STARTS.get() - before)
    };
    let (first, _) = read();
    assert!(first.can_update());
    assert_eq!(read(), (first, 0));
}

/// There, Git gets what is missing as soon as something asks for it.
#[tokio::test]
async fn a_look_at_a_partial_clone_never_waits_for_github() {
    let on = OnGitHub::new();
    on.is_partial();
    let (scheduler, project) = (&on.app.scheduler, &on.app.project);
    let here = on.main();
    for is_asked in [true, false] {
        let theirs = on.others_push("nook.toml", &format!("{TOML}# {is_asked}\n"));
        if is_asked {
            let (name, git_dir) = (project.clone(), on.app.repo.path().join(".git"));
            let asks = move |this: &Scheduler| {
                let (nook, environment) = (&this.0.nook, &this.0.environment);
                let remote = whom_to_ask(nook, &name, &git_dir, environment).unwrap();
                newest_of(&remote.unwrap(), &["main"]).unwrap();
            };
            scheduler.blocking(asks).await;
        } else {
            let mut status = sample_status();
            status.base = "main".into();
            status.base_commit = Some(theirs.clone());
            let name = project.clone();
            let hears = move |this: &Scheduler| {
                let (at, mut fetches) = (SystemTime::now(), Fetches::default());
                this.try_hear_base(&name, "yournook/app", &status, at, &mut fetches);
            };
            scheduler.blocking(hears).await;
        }
        let later = on.others_push("code", &format!("{is_asked}\n"));
        let asked = on.questions();
        let has = |what: &str| has_commit(&on.app.repo.path().join(".git"), what).unwrap();
        assert!(has(&format!("{theirs}:nook.toml")), "{is_asked}");
        assert!(!has(&later));
        assert_eq!(on.questions(), asked);
    }
    let status = scheduler.base_status(project).await.unwrap();
    assert_eq!(status.here, here);
    assert!(status.can_update());
}

#[tokio::test]
async fn an_agent_that_moves_an_updated_branch_further_needs_a_person() {
    let on = OnGitHub::new();
    let theirs = on.others_push("code", "theirs\n");
    on.update().await.unwrap();
    assert_eq!(on.main(), theirs);
    let task = on
        .run("echo mine > added; git -C \"$repo\" commit -q --allow-empty -m own")
        .await;
    assert_eq!(
        task.task.state,
        TaskState::NeedsReview,
        "{}",
        task.task.reason
    );
    let signals: Vec<_> = task.signals.iter().map(|it| &*it.detail).collect();
    assert!(signals.iter().any(|it| it.contains("main")), "{signals:?}");
}

/// What nook knows once GitHub has named these commits for `main`.
fn known_from<'a>(
    on: &OnGitHub,
    answers: impl IntoIterator<Item = (&'a String, SystemTime)>,
) -> Known {
    let (nook, project, repo) = (&on.app.nook, &on.app.project, on.app.repo.path());
    let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
    let remote = whom_to_ask(nook, project, repo, &environment).unwrap();
    let origin = remote.unwrap().origin;
    for (commit, at) in answers {
        let named = BTreeMap::from([("main".to_owned(), commit.clone())]);
        heard(nook, project, &origin, &named, at).unwrap();
    }
    Known::read(nook, project)
}

/// The commit of `main` that counts if GitHub said `first`, and then `then`.
fn named_last(on: &OnGitHub, [first, then]: [(&String, SystemTime); 2]) -> String {
    let repo = on.app.repo.path();
    git(repo, &["fetch", "-q", "../others", "main"]);
    let known = known_from(on, [first, then]).on_github(repo, "main", &on.main());
    known.unwrap().unwrap().commit
}

#[test]
fn nothing_that_was_asked_before_counts_after_a_later_answer() {
    let on = OnGitHub::new();
    let (old, new) = (on.main(), on.others_push("code", "theirs\n"));
    let at = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
    assert_eq!(named_last(&on, [(&new, at(2)), (&old, at(1))]), new);
    assert_eq!(named_last(&on, [(&old, at(3)), (&new, at(3))]), new);
}

#[test]
fn a_commit_that_github_names_again_and_again_takes_the_place_of_no_other() {
    let on = OnGitHub::new();
    let [first, then] = ["1", "2"].map(|digit| digit.repeat(40));
    let at = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
    let again = (2..200).map(|second| (&then, at(second)));
    let known = known_from(&on, std::iter::once((&first, at(1))).chain(again));
    assert!(known.has_named("main", &first));
    assert_eq!(known.last("main"), Some(&*then));
}

#[test]
fn a_commit_of_github_that_git_has_lost_is_not_known() {
    let on = OnGitHub::new();
    let lost = "1".repeat(40);
    let known = known_from(&on, [(&lost, SystemTime::now())]);
    let on_github = known.on_github(on.app.repo.path(), "main", &on.main());
    assert_eq!(on_github.unwrap(), None);
}

#[test]
fn a_clock_that_was_ahead_does_not_keep_later_answers_from_counting() {
    let on = OnGitHub::new();
    let (old, new) = (on.main(), on.others_push("code", "theirs\n"));
    let now = SystemTime::now();
    let ahead = now + Duration::from_hours(24);
    assert_eq!(named_last(&on, [(&old, ahead), (&new, now)]), new);
}
