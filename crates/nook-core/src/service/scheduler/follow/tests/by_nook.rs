//! What is recorded for the question whether Nook may merge a task by itself. What follows from it
//! is decided in `nook-protocol`, see `pull_request/by_nook.rs`. These tests protect
//! `docs/task-model.md#what-nook-merges-by-itself`.

use std::process::Stdio;
use std::slice;

use nook_protocol::by_hand::CommitBy;
use nook_protocol::event::{BranchLeft, HoldBy, MergeHeld, Origin, StartedBy};
use nook_protocol::pull_request::{ByNook, Held, MergeHold, Wait};
use nook_test_support::{run_until_stopped, wait_until_exists};
use tokio::process::Command;

use super::no_answer::until;
use super::*;
use crate::records::prompt::NewPrompt;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::system::launch::Output;
use crate::system::supervisor::Role;

const MINE: &str = "echo mine > code";

/// Only such a task can be retried.
const FAILS: &str = "exit 1";

impl Fixture {
    /// Both files ask for it.
    pub(super) fn merging_by_itself() -> Self {
        let fixture = Self::new();
        let on = "[pull_request]\nauto_merge = true\n";
        let project = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
        fixture.repo.write_nook_toml(&format!("{project}{on}"));
        fixture.repo.commit("merge what passed");
        let remote = fixture.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "main"];
        fixture.repo.git(&push);
        fs::write(fixture.home.nook_dir().join("nook.toml"), on).unwrap();
        fixture
    }

    /// Like [`Fixture::merging_by_itself`], with more in the settings of the project.
    fn merging_with(change: impl FnOnce(&str) -> String) -> Self {
        let fixture = Self::merging_by_itself();
        let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
        fixture.repo.write_nook_toml(&change(&settings));
        fixture.repo.commit("other settings");
        fixture
    }

    fn started_by(&self, number: u64) -> Option<StartedBy> {
        let events = self.store().events(id(number)).unwrap();
        match &events[0].event {
            Event::TaskCreated(created) => created.started_by,
            other => panic!("{other:?}"),
        }
    }
}

/// What holds the task back if not all of it is from a person and an agent.
fn origin(task: &Task) -> Option<String> {
    let holds = match task.merge_by_nook(false) {
        ByNook::Held(holds) => holds,
        ByNook::NotYet(Wait::Readiness) => return None,
        other => panic!("{other:?}"),
    };
    Some(match holds[..] {
        [Held::By(Origin::Commit { by, .. })] => format!("a commit, {by:?}"),
        [Held::By(Origin::Files { names, more })] => format!("{names:?} and {more}"),
        [Held::By(Origin::Unseen { why })] => why.clone(),
        _ => format!("{holds:?}"),
    })
}

#[tokio::test]
async fn a_run_records_that_its_settings_ask_for_the_merge_and_into_which_branch() {
    let fixture = Fixture::merging_by_itself();
    let task = fixture.run(MINE).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let events = fixture.store().events(id(1)).unwrap().into_iter();
    let asks = events.filter_map(|recorded| match recorded.event {
        Event::ConfigRecorded(config) => Some((config.auto_merge, config.base_branch)),
        _ => None,
    });
    let asks: Vec<_> = asks.collect();
    assert_eq!(asks, [(true, Some("main".to_owned()))]);
    assert_eq!(task.merge_by_nook(false), ByNook::NotYet(Wait::Readiness));
}

/// Each of them starts a task while the program of a lead runs.
#[tokio::test]
async fn a_task_says_whether_a_person_or_a_lead_started_it() {
    let fixture = Fixture::merging_by_itself();
    let supervisor = fixture.scheduler.supervisor();
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    let output = Output::To([Stdio::null(), Stdio::null()]);
    let role = Role::Lead { asks: true };
    let (lead, _waits) = supervisor.launch(&command, output, Some(role)).unwrap();
    let engine = Engine::new(fixture.scheduler.clone());

    let peers = [Peer::with_id(lead.pgid), Peer::own()];
    for (number, peer) in (1..).zip(peers) {
        let new = NewTask::new(project(), Work::Prompt(MINE.to_owned()));
        let reply = engine.handle(Request::Run(new), peer).await;
        let Reply::One(Response::Task(task)) = reply else {
            panic!("{reply:?}");
        };
        assert_eq!(task.id, id(number));
    }
    supervisor.stop(lead.pgid).await.unwrap();

    let by_lead = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    let by_person = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(fixture.started_by(1), Some(StartedBy::Lead));
    assert_eq!(fixture.started_by(2), Some(StartedBy::Person));
    let held = ByNook::Held(vec![Held::By(&Origin::Lead)]);
    assert_eq!(by_lead.merge_by_nook(false), held);
    let waits = by_person.merge_by_nook(false);
    assert_eq!(waits, ByNook::NotYet(Wait::Readiness));
}

/// Nobody has read what it asks for, and it can have written something in the worktree before.
#[tokio::test]
async fn an_agent_that_a_lead_starts_in_a_task_of_a_person_keeps_nook_from_merging_it() {
    let fixture = Fixture::merging_by_itself();
    fixture.run(FAILS).await;
    let person = &fixture.scheduler;
    let lead = person.for_a_lead();
    let text = || Some(FAILS.to_owned());
    let over = async |started: Result<Task, crate::Error>| {
        started.unwrap();
        person.wait(&project(), id(1)).await.unwrap();
        fixture.changed_holds().len()
    };
    let change = |held, what| MergeHeld {
        held,
        by: HoldBy::Nobody,
        what,
    };
    let (held, released) = (change(true, Some(Origin::Lead)), change(false, None));

    over(person.retry(project(), id(1), text(), None).await).await;
    assert_eq!(fixture.changed_holds(), []);

    assert_eq!(
        over(lead.retry(project(), id(1), None, None).await).await,
        1
    );
    // It is held already, and a text of a person is no release.
    assert_eq!(
        over(lead.retry(project(), id(1), text(), None).await).await,
        1
    );
    assert_eq!(
        over(person.retry(project(), id(1), text(), None).await).await,
        1
    );
    assert_eq!(fixture.changed_holds(), slice::from_ref(&held));

    person
        .hold_merge(project(), id(1), false, None)
        .await
        .unwrap();
    assert_eq!(fixture.changed_holds(), [held.clone(), released.clone()]);
    lead.start_conversation(project(), id(1)).await.unwrap();
    fixture.told().await;
    assert_eq!(fixture.changed_holds(), [held.clone(), released, held]);

    // What it types while the agent runs is not recorded anywhere.
    person
        .hold_merge(project(), id(1), false, None)
        .await
        .unwrap();
    let size = NonZeroU16::new(80).unwrap();
    let size = TerminalSize {
        rows: size,
        cols: size,
    };
    let attached = lead.attach(project(), id(1), size).await.unwrap();
    assert_eq!(fixture.changed_holds().len(), 5);
    attached.keyboard.send(b"true\r".to_vec()).await;
    person.wait(&project(), id(1)).await.unwrap();
}

/// It leaves something that is not committed, and passes the next time.
const LEAVES_SOMETHING: &str = "[ -e tried ] && exit 0; echo mine > code; echo x > tried; exit 1";

impl Fixture {
    /// A person retries the task, without a text.
    async fn passes_after_a_retry(&self) -> Task {
        let retried = self.scheduler.retry(project(), id(1), None, None);
        retried.await.unwrap();
        self.passes().await
    }

    async fn passes(&self) -> Task {
        let task = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        task
    }

    fn head(&self) -> String {
        nook_test_support::git(&self.task().worktree, &["rev-parse", "HEAD"])
    }

    fn files_left(&self) -> PathBuf {
        NookDir::new(self.home.nook_dir()).files_left(&project(), id(1))
    }
}

/// The agent of the next run commits it as its own. Git does not say who wrote it: the person, a
/// lead, or anybody else.
#[tokio::test]
async fn what_no_agent_wrote_is_merged_by_a_person() {
    type Change = fn(&Fixture);
    let cases: [(&str, Option<&str>, Change); 9] = [
        ("nothing", None, |_| ()),
        ("an ignored file", None, |it| {
            fs::write(it.task().worktree.join(".git-ignored"), "x").unwrap();
        }),
        ("a file of macOS", None, |it| {
            fs::write(it.task().worktree.join(".DS_Store"), "x").unwrap();
        }),
        ("an edit", Some("[\"code\"] and 0"), |it| {
            fs::write(it.task().worktree.join("code"), "by hand\n").unwrap();
        }),
        ("a new file", Some("[\"new\"] and 0"), |it| {
            fs::write(it.task().worktree.join("new"), "by hand\n").unwrap();
        }),
        ("a commit", Some("a commit, Person"), |it| {
            it.commit_by_hand("more");
        }),
        (
            "a commit without a change",
            Some("a commit, Person"),
            |it| {
                let empty = ["commit", "--quiet", "--allow-empty", "-m", "by hand"];
                nook_test_support::git(&it.task().worktree, &empty);
            },
        ),
        (
            "a commit that Git cannot compare",
            Some("bad object 0000"),
            |it| {
                let empty = ["commit", "--quiet", "--allow-empty", "-m", "by hand"];
                nook_test_support::git(&it.task().worktree, &empty);
                let left = BranchLeft {
                    commit: "0".repeat(40),
                    is_quiet: true,
                };
                it.store().record(id(1), Event::BranchLeft(left)).unwrap();
            },
        ),
        (
            "nobody knows how the agent left it",
            Some("nothing says how the last step left them"),
            |it| {
                fs::remove_file(it.files_left()).unwrap();
            },
        ),
    ];
    for (what, expected, change) in cases {
        let fixture = Fixture::merging_by_itself();
        fixture.repo.write(".gitignore", ".git-ignored\n");
        fixture.repo.commit("ignore a file");
        assert_eq!(fixture.run(LEAVES_SOMETHING).await.state, TaskState::Error);
        change(&fixture);
        let task = fixture.passes_after_a_retry().await;
        let held = origin(&task);
        // Git says why.
        let is_expected = match (&held, expected) {
            (Some(held), Some(expected)) => held.contains(expected),
            (held, expected) => held.is_none() && expected.is_none(),
        };
        assert!(is_expected, "{what}: {held:?}");

        // The person has read it.
        { &fixture.scheduler }
            .hold_merge(project(), id(1), false, None)
            .await
            .unwrap();
        assert_eq!(origin(&fixture.task()), None, "{what}");
    }
}

/// The run is there already, and only its agent has not started.
#[tokio::test]
async fn what_somebody_writes_while_a_run_waits_is_merged_by_a_person() {
    for is_committed in [false, true] {
        let fixture = Fixture::merging_by_itself();
        assert_eq!(fixture.run(LEAVES_SOMETHING).await.state, TaskState::Error);
        let scheduler = &fixture.scheduler;
        let stopped = scheduler.stop_project(project(), None, false);
        stopped.await.unwrap();
        let waits = scheduler.retry(project(), id(1), None, None).await.unwrap();
        assert_eq!(waits.state, TaskState::Queued);
        let origin = if is_committed {
            Origin::Commit {
                hash: fixture.commit_by_hand("more"),
                by: CommitBy::Person,
            }
        } else {
            fs::write(waits.worktree.join("code"), "by hand\n").unwrap();
            Origin::Files {
                names: vec!["code".to_owned()],
                more: 0,
            }
        };
        scheduler.start_project(project()).await.unwrap();
        let held = ByNook::Held(vec![Held::By(&origin)]);
        let task = fixture.passes().await;
        assert_eq!(task.merge_by_nook(false), held, "{is_committed}");
    }
}

/// Nobody asked for this run right then, and it goes on with the edit.
#[tokio::test]
async fn an_edit_before_a_retry_that_nook_begins_is_merged_by_a_person() {
    for is_edited in [false, true] {
        let fixture = Fixture::merging_with(|settings| {
            format!("{settings}[retry]\nmax = 1\nwait = \"1h\"\non = [\"agent\"]\n")
        });
        // Here, its text is not only what the person wrote.
        write_executable(
            &agent(&fixture.home),
            &format!("#!/bin/sh\n{LEAVES_SOMETHING}"),
        );
        let task = fixture.run("x").await;
        if is_edited {
            fs::write(task.worktree.join("code"), "by hand\n").unwrap();
        }
        let (scheduler, planned) = (fixture.scheduler.clone(), task.planned_start().unwrap());
        let start = move || scheduler.start_planned(&project(), id(1), planned, planned.at);
        spawn_blocking(start).await.unwrap();
        let expected = is_edited.then_some("[\"code\"] and 0");
        assert_eq!(origin(&fixture.passes().await).as_deref(), expected);
    }
}

/// The next step would take what is there then for what the gates left.
#[tokio::test]
async fn an_edit_that_ends_the_gates_holds_the_task_back_at_once() {
    for is_stopped in [false, true] {
        let fixture = Fixture::merging_with(|settings| {
            let waits = wait_until_exists("\"$HOME/go\"");
            let first = format!("[[gate]]\nname = \"first\"\ncommand = '''{waits}'''\n");
            settings.replacen("[[gate]]", &format!("{first}[[gate]]"), 1)
        });
        let scheduler = &fixture.scheduler;
        let new = NewTask::new(project(), Work::Prompt(MINE.to_owned()));
        scheduler.request(new).await.unwrap();
        let store = fixture.store();
        until(move || {
            let events = store.events(id(1)).unwrap();
            let mut events = events.iter().map(|recorded| &recorded.event);
            events.any(|event| matches!(event, Event::CheckStarted(_)))
        })
        .await;
        fs::write(fixture.task().worktree.join("new"), "by hand\n").unwrap();
        if is_stopped {
            scheduler.interrupt_active(project(), id(1)).unwrap();
        } else {
            fs::write(fixture.home.path().join("go"), "").unwrap();
        }
        let task = scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        let held = MergeHeld {
            held: true,
            by: HoldBy::Nobody,
            what: Some(Origin::Files {
                names: vec!["new".to_owned()],
                more: 0,
            }),
        };
        assert_eq!(fixture.changed_holds(), [held], "{}", task.reason);
    }
}

/// Nobody but the person who wrote the settings says what it does.
#[tokio::test]
async fn what_the_setup_commits_before_an_agent_ran_holds_nothing_back() {
    for is_by_hand in [false, true] {
        let fixture = Fixture::merging_with(|settings| {
            let commit = "git commit -q --allow-empty -m setup && [ -e \"$HOME/good\" ]";
            format!("{settings}[worktree]\nsetup = '''{commit}'''\n")
        });
        let task = fixture.run(MINE).await;
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        if is_by_hand {
            fixture.commit_by_hand("more");
        }
        fs::write(fixture.home.path().join("good"), "").unwrap();
        let expected = is_by_hand.then_some("a commit, Person");
        let task = fixture.passes_after_a_retry().await;
        assert_eq!(origin(&task).as_deref(), expected);
    }
}

/// Its run ends before the gates, so the commit is not recorded, and the earlier one is lost.
#[tokio::test]
async fn an_agent_may_rewrite_its_own_commit() {
    const REWRITES: &str = "if [ ! -e \"$home/once\" ]; then touch \"$home/once\"; echo mine > code; \
                            elif [ ! -e \"$home/good\" ]; then touch \"$home/good\"; \
                            git commit -q --amend -m again; exit 1; fi";
    let fixture =
        Fixture::merging_with(|settings| settings.replace("&& true", "&& [ -e \"$HOME/good\" ]"));
    assert_eq!(fixture.run(REWRITES).await.state, TaskState::Failed);
    let retried = fixture.scheduler.retry(project(), id(1), None, None);
    retried.await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let found = fixture.store().history(id(1)).unwrap();
    assert_ne!(found.recorded_commit(), Some(&*fixture.head()));
    assert_eq!(origin(&fixture.passes_after_a_retry().await), None);
}

/// Its worktree is gone, and the branch stays.
#[tokio::test]
async fn a_commit_on_the_branch_of_a_dropped_task_is_merged_by_a_person() {
    for is_by_hand in [false, true] {
        let fixture = Fixture::merging_by_itself();
        let passed = fixture.run(MINE).await;
        assert_eq!(passed.state, TaskState::Passed, "{}", passed.reason);
        let dropped = fixture.scheduler.drop_task(project(), id(1), None);
        dropped.await.unwrap();
        if is_by_hand {
            let repo = &fixture.repo;
            repo.git(&["switch", "--quiet", "nook/1"]);
            repo.write("more", "by hand\n");
            repo.commit("by hand");
            repo.git(&["switch", "--quiet", "main"]);
        }
        let retried =
            fixture
                .scheduler
                .retry(project(), id(1), Some("echo again > code".to_owned()), None);
        retried.await.unwrap();
        let task = fixture.passes().await;
        let expected = is_by_hand.then_some("a commit, Unknown");
        assert_eq!(origin(&task).as_deref(), expected);
    }
}

/// Nothing was compared then, because that reads every file.
#[tokio::test]
async fn a_task_whose_agent_ran_while_the_setting_was_off_is_merged_by_a_person() {
    let fixture = Fixture::merging_by_itself();
    let settings = fixture.home.nook_dir().join("nook.toml");
    let on = fs::read_to_string(&settings).unwrap();
    fs::write(&settings, "").unwrap();
    assert_eq!(fixture.run(LEAVES_SOMETHING).await.state, TaskState::Error);
    assert!(!fixture.files_left().exists());

    fs::write(&settings, on).unwrap();
    let held = ByNook::Held(vec![Held::By(&Origin::Unwatched)]);
    let task = fixture.passes_after_a_retry().await;
    assert_eq!(task.merge_by_nook(false), held);
}

/// A person who corrects something by hand merges it. A recheck of what the agent made adds
/// nothing, whoever asks for it.
#[tokio::test]
async fn a_recheck_keeps_nook_from_the_merge_only_if_it_takes_commits_over() {
    let fixture = Fixture::merging_by_itself();
    fixture.repo.write_nook_toml(
        &fs::read_to_string(fixture.repo.path().join("nook.toml"))
            .unwrap()
            .replace("&& true", "&& [ -e \"$HOME/good\" ]"),
    );
    fixture.repo.commit("a gate that a person can open");
    assert_eq!(fixture.run(MINE).await.state, TaskState::Failed);
    fs::write(fixture.home.path().join("good"), "").unwrap();
    let is_held_after = async |scheduler: &Scheduler, seen| {
        let started = scheduler.recheck_seen(project(), id(1), Vec::new(), seen);
        started.await.unwrap();
        let task = scheduler.wait(&project(), id(1)).await.unwrap();
        task.hold_merge_because(Origin::Lead).is_none()
    };
    assert!(!is_held_after(&fixture.scheduler.for_a_lead(), None).await);
    let commit = fixture.commit_by_hand("more");
    assert!(is_held_after(&fixture.scheduler, Some(commit)).await);
}

/// The title gets into the message of the merge.
#[tokio::test]
async fn a_title_that_a_lead_gives_a_pull_request_keeps_nook_from_merging_it() {
    let given = Some("Fixes another thing");
    for (by_lead, title, is_held) in [
        (true, given, true),
        (true, None, false),
        (false, given, false),
    ] {
        let fixture = Fixture::merging_by_itself();
        fixture.run(MINE).await;
        let person = &fixture.scheduler;
        let scheduler = if by_lead {
            person.for_a_lead()
        } else {
            person.clone()
        };
        let plan = scheduler.plan_pull_request(project(), id(1)).await.unwrap();
        let title = title.map_or(plan.title, str::to_owned);
        let opened = scheduler.open_pull_request(project(), id(1), plan.target, title, false);
        opened.await.unwrap();
        let held = MergeHeld {
            held: true,
            by: HoldBy::Nobody,
            what: Some(Origin::Lead),
        };
        let expected: &[MergeHeld] = if is_held { &[held] } else { &[] };
        assert_eq!(fixture.changed_holds(), expected);
    }
}

#[tokio::test]
async fn a_text_of_a_lead_for_a_task_that_waits_keeps_nook_from_merging_it() {
    let fixture = Fixture::new();
    let slow = fixture.scheduler.request(NewTask::new(
        project(),
        Work::Prompt(format!("exec {}", run_until_stopped())),
    ));
    let slow = slow.await.unwrap().id;
    let mut waits = NewTask::new(project(), Work::Prompt(MINE.to_owned()));
    waits.after = vec![slow];
    let id = fixture.scheduler.request(waits).await.unwrap().id;
    let edit = async |scheduler: &Scheduler, text: &str| {
        let new = NewPrompt {
            text: text.to_owned(),
            expects: None,
        };
        let task = scheduler.edit_prompt(project(), id, new).await.unwrap();
        task.hold_merge_because(Origin::Lead).is_none()
    };
    assert!(!edit(&fixture.scheduler, "a person").await);
    assert!(edit(&fixture.scheduler.for_a_lead(), "a lead").await);
    fixture
        .scheduler
        .stop_project(project(), None, true)
        .await
        .unwrap();
}

/// So the events say what the person decided about.
#[tokio::test]
async fn a_release_is_recorded_for_each_hold_and_only_a_person_can_ask_for_it() {
    let fixture = Fixture::merging_by_itself();
    fixture.run(FAILS).await;
    let hold = async |scheduler: &Scheduler, held| {
        let held = scheduler.hold_merge(project(), id(1), held, None);
        held.await.unwrap();
        fixture.changed_holds().len()
    };
    let person = &fixture.scheduler;
    let lead = person.for_a_lead();
    assert_eq!(hold(person, false).await, 0, "nothing is held");
    let text = Some(FAILS.to_owned());
    lead.retry(project(), id(1), text, None).await.unwrap();
    person.wait(&project(), id(1)).await.unwrap();
    // What a lead may ask for is said in the protocol, see `Request::allowed`.
    assert_eq!(hold(&lead, true).await, 2);
    assert_eq!(hold(person, true).await, 2, "it is held already");

    assert_eq!(hold(person, false).await, 4);
    let released = [HoldBy::Nobody, HoldBy::Person].map(|by| MergeHeld {
        held: false,
        by,
        what: None,
    });
    assert_eq!(fixture.changed_holds()[2..], released);
}

/// The person would allow something that nobody showed them.
#[tokio::test]
async fn a_release_ends_only_the_reasons_that_the_person_has_seen() {
    let fixture = Fixture::merging_by_itself();
    fixture.run(FAILS).await;
    let person = &fixture.scheduler;
    let lead = person.for_a_lead();
    lead.retry(project(), id(1), None, None).await.unwrap();
    person.wait(&project(), id(1)).await.unwrap();
    let held = person.hold_merge(project(), id(1), true, None);
    let all = held.await.unwrap().merge_holds();
    assert_eq!(all, [MergeHold::ByPerson, MergeHold::By(Origin::Lead)]);

    for (shown, left) in [
        (vec![], vec![MergeHold::By(Origin::Lead)]),
        (vec![Origin::Lead], vec![]),
    ] {
        let released = person.hold_merge(project(), id(1), false, Some(shown));
        assert_eq!(released.await.unwrap().merge_holds(), left);
    }
}

#[tokio::test]
async fn a_task_can_be_held_back_before_it_starts() {
    let fixture = Fixture::merging_by_itself();
    let new = NewTask {
        holds_merge: true,
        ..NewTask::new(project(), Work::Prompt(MINE.to_owned()))
    };
    fixture.scheduler.request(new).await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(task.merge_holds(), [MergeHold::ByPerson]);
}

/// Another check can come after the first one has passed.
#[tokio::test]
async fn a_commit_has_all_of_its_checks_two_minutes_after_the_push_and_not_before() {
    let mut fixture = Fixture::with_pull_request(MINE).await;
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.round().await;
    let status = fixture.status();
    assert!(status.checks_registered && !status.had_time_for_checks);

    fixture.make_earlier(PUSHED, Duration::from_secs(120));
    fixture.round().await;
    assert!(fixture.status().had_time_for_checks);
}

/// GitHub lists the job that waits for the first one only later.
#[tokio::test]
async fn a_pull_request_is_not_ready_while_its_workflow_runs() {
    let mut fixture = Fixture::with_pull_request(MINE).await;
    fixture.github.leave_runs_open(true);
    fixture.github.set_checks(1, &[("first", Some("SUCCESS"))]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "▸ checks run");

    // A person does not wait for the app of somebody else.
    let other = [(0, "first", Some("SUCCESS"))];
    fixture.github.set_checks_of_jobs(1, &other);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
    assert!(fixture.status().has_open_suite);

    fixture.github.leave_runs_open(false);
    fixture.github.set_checks(1, &[("first", Some("SUCCESS"))]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
    assert!(!fixture.status().has_open_suite);
}
