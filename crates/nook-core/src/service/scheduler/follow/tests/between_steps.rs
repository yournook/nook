//! Time passes between two steps of Nook, and the worktree is there all along. What somebody does in
//! it then is merged by a person. These tests protect
//! `docs/task-model.md#what-nook-merges-by-itself`.

use std::slice;

use nook_protocol::by_hand::CommitBy;
use nook_protocol::event::Origin;
use nook_test_support::wait_until_exists;

use super::by_nook::{FAILS, MINE};
use super::no_answer::until;
use super::*;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::Request;
use crate::system::lock::ProjectLock;

/// The gate "test" passes once the home has this file.
const GOOD: &str = "good";

fn files(names: &[&str]) -> Origin {
    Origin::Files {
        names: names.iter().map(ToString::to_string).collect(),
        more: 0,
    }
}

fn waits_for_its_turn(event: &Event) -> bool {
    matches!(event, Event::CheckWaiting(_))
}

fn has_begun(event: &Event) -> bool {
    matches!(event, Event::CheckStarted(_))
}

impl Fixture {
    /// The gate "first" waits until the home has the file `go`, and runs `then`.
    fn with_two_gates(then: &str) -> Self {
        Self::merging_with(|settings| {
            let waits = wait_until_exists("\"$HOME/go\"");
            let first = format!("[[gate]]\nname = \"first\"\ncommand = '''{waits}; {then}'''\n");
            settings.replacen("[[gate]]", &format!("{first}[[gate]]"), 1)
        })
    }

    fn with_gate_to_open() -> Self {
        let fixture = Self::merging_with(|settings| {
            settings.replace("&& true", &format!("&& [ -e \"$HOME/{GOOD}\" ]"))
        });
        // Or else Nook would not take the base branch in.
        let remote = fixture.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "main"];
        fixture.repo.git(&push);
        fixture
    }

    fn make(&self, name: &str) {
        fs::write(self.home.path().join(name), "").unwrap();
    }

    fn write_by_hand(&self, name: &str) {
        fs::write(self.task().worktree.join(name), "by hand\n").unwrap();
    }

    async fn request(&self, script: &str) {
        let new = NewTask::new(project(), Work::Prompt(script.to_owned()));
        self.scheduler.request(new).await.unwrap();
    }

    async fn until_event(&self, is_it: fn(&Event) -> bool) {
        let store = self.store();
        until(move || {
            let events = store.events(id(1)).unwrap();
            events.iter().any(|recorded| is_it(&recorded.event))
        })
        .await;
    }

    async fn ends(&self, state: TaskState) {
        let task = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, state, "{}", task.reason);
    }

    async fn release(&self, shown: Option<Vec<Origin>>) {
        let request = Request::HoldMerge {
            project: project(),
            task: id(1),
            held: false,
            shown,
        };
        let engine = Engine::new(self.scheduler.clone());
        engine.handle(request, Peer::own()).await;
    }

    #[track_caller]
    fn assert_from_others(&self, others: &[Origin], what: &str) {
        let task = self.task();
        assert_eq!(task.others_in_it(), others, "{what}: {}", task.reason);
    }
}

/// Nook waits for the lock of the project there, as while it makes the worktree of another task.
#[tokio::test]
async fn what_somebody_does_after_the_agent_and_before_the_commit_of_nook_is_noticed() {
    for what in ["nothing", "an edit", "a commit"] {
        let fixture = Fixture::merging_by_itself();
        let waits = wait_until_exists("\"$home/go\"");
        let script = format!("{MINE}; touch \"$home/started\"; {waits}");
        fixture.request(&script).await;
        let started = fixture.home.path().join("started");
        until(move || started.exists()).await;
        let left = fixture.files_left();
        fs::remove_file(&left).unwrap();
        let nook = NookDir::new(fixture.home.nook_dir());
        let lock = ProjectLock::acquire(&nook.project_lock(&project())).unwrap();
        fixture.make("go");
        until(move || left.exists()).await;
        let others = match what {
            "an edit" => {
                fixture.write_by_hand("new");
                vec![files(&["new"])]
            }
            "a commit" => vec![Origin::Commit {
                hash: fixture.commit_by_hand("new"),
                by: CommitBy::Unknown,
            }],
            _ => Vec::new(),
        };
        drop(lock);
        fixture.ends(TaskState::Passed).await;
        fixture.assert_from_others(&others, what);
    }
}

/// Nook commits what the agent left, also a merge, and takes the base branch in.
#[tokio::test]
async fn what_nook_does_between_the_steps_holds_nothing_back() {
    const LEAVES_A_MERGE: &str = "git switch -q -c side; echo side > side; git add side; \
         git commit -q -m side; git switch -q -; echo mine > code; git commit -q -am mine; \
         git merge -q --no-ff --no-commit side; git branch -q -D side";
    let fixture = Fixture::with_gate_to_open();
    fixture.request(LEAVES_A_MERGE).await;
    fixture.ends(TaskState::Failed).await;
    fixture.assert_from_others(&[], "the first run");

    fixture.commit_on_github(|repo| {
        repo.write("theirs", "theirs\n");
        repo.delete("guarded");
    });
    fixture.make(GOOD);
    let again = Some("echo again > code".to_owned());
    let retried = fixture.scheduler.retry(project(), id(1), again, None);
    let worktree = retried.await.unwrap().worktree;
    fixture.ends(TaskState::Passed).await;
    assert!(worktree.join("theirs").exists());
    fixture.assert_from_others(&[], "the second run");
}

/// The gate that waits finds another worktree than the one that Nook has committed.
#[tokio::test]
async fn an_edit_while_a_gate_waits_is_noticed_before_the_gate_starts_or_at_the_next_run() {
    for is_stopped in [false, true] {
        let fixture = Fixture::merging_with(|settings| {
            settings.replace("[[gate]]", "[[gate]]\nexclusive = true")
        });
        let scheduler = &fixture.scheduler;
        let turn = scheduler.0.line.join((project(), id(9)));
        fixture.request(MINE).await;
        fixture.until_event(waits_for_its_turn).await;

        fixture.write_by_hand("new");
        if is_stopped {
            scheduler.interrupt_active(project(), id(1)).unwrap();
            fixture.ends(TaskState::Error).await;
            fixture.assert_from_others(&[], "nothing was compared");
            drop(turn);
            fixture.passes_after_a_retry().await;
        } else {
            drop(turn);
            fixture.ends(TaskState::Error).await;
        }
        fixture.assert_from_others(&[files(&["new"])], "the gate waited");
    }
}

/// Nobody can tell it from what the gate writes, but it is known once it gets into a commit.
#[tokio::test]
async fn what_changes_while_a_gate_runs_is_noticed_once_nook_commits_it() {
    for (by_gate, is_stopped) in [(true, false), (false, false), (false, true)] {
        let then = if by_gate { "echo x > new" } else { "true" };
        let fixture = Fixture::with_two_gates(then);
        fixture.request(MINE).await;
        fixture.until_event(has_begun).await;
        if !by_gate {
            fixture.write_by_hand("new");
        }
        if is_stopped {
            let scheduler = &fixture.scheduler;
            scheduler.interrupt_active(project(), id(1)).unwrap();
        } else {
            fixture.make("go");
        }
        fixture.ends(TaskState::Error).await;
        fixture.assert_from_others(&[], "a gate ran");

        fixture.make("go");
        let retried = fixture.scheduler.retry(project(), id(1), None, None);
        retried.await.unwrap();
        fixture.ends(TaskState::Passed).await;
        fixture.assert_from_others(&[files(&["new"])], "the next commit has it");
    }
}

/// The setup runs before the gates then, and what it writes is not compared.
#[tokio::test]
async fn an_edit_before_the_setup_of_a_recheck_is_noticed() {
    for is_edited in [false, true] {
        let fixture = Fixture::with_gate_to_open();
        fixture.request(MINE).await;
        fixture.ends(TaskState::Failed).await;
        fixture.make(GOOD);
        let nook = NookDir::new(fixture.home.nook_dir());
        fs::write(nook.setup_again(&project(), id(1)), "").unwrap();
        if is_edited {
            fixture.write_by_hand("new");
        }
        let rechecked = { &fixture.scheduler }.recheck_seen(project(), id(1), Vec::new(), None);
        rechecked.await.unwrap();
        let (state, others) = if is_edited {
            (TaskState::Error, vec![files(&["new"])])
        } else {
            // It failed before, on the same commit.
            (TaskState::NeedsReview, Vec::new())
        };
        fixture.ends(state).await;
        fixture.assert_from_others(&others, "a recheck");
    }
}

/// The changes of an earlier task come into a worktree where somebody can have worked.
#[tokio::test]
async fn an_edit_before_an_update_is_noticed_and_what_the_update_writes_is_not_one() {
    for is_edited in [false, true] {
        let fixture = Fixture::merging_by_itself();
        fixture.request("echo first > code").await;
        fixture.ends(TaskState::Passed).await;
        fixture.pass_after(&[1], "echo two > two").await;
        fixture.change_the_first("echo better > code").await;
        let second = || fixture.store().task(id(2)).unwrap();
        let scheduler = &fixture.scheduler;
        let stopped = scheduler.stop_project(project(), None, false);
        stopped.await.unwrap();
        scheduler.update(project(), id(2)).await.unwrap();
        if is_edited {
            fs::write(second().worktree.join("new"), "by hand\n").unwrap();
        }
        scheduler.start_project(project()).await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let code = fs::read_to_string(task.worktree.join("code")).unwrap();
        assert_eq!(code, "better\n");
        let new = [files(&["new"])];
        let others = if is_edited { &new[..] } else { &[] };
        assert_eq!(task.others_in_it(), others);
    }
}

/// Nook commits it, and a later run finds that commit.
#[tokio::test]
async fn an_edit_that_nook_commits_when_it_drops_the_task_is_noticed() {
    for is_edited in [false, true] {
        let fixture = Fixture::merging_by_itself();
        fixture.request(MINE).await;
        fixture.ends(TaskState::Passed).await;
        if is_edited {
            fixture.write_by_hand("new");
        }
        let dropped = fixture.scheduler.drop_task(project(), id(1), None);
        dropped.await.unwrap();
        let by_drop = Origin::Commit {
            hash: fixture.repo.git(&["rev-parse", "nook/1"]),
            by: CommitBy::Unknown,
        };
        let again = Some("echo again > code".to_owned());
        let retried = fixture.scheduler.retry(project(), id(1), again, None);
        retried.await.unwrap();
        fixture.ends(TaskState::Passed).await;
        let others = if is_edited { vec![by_drop] } else { Vec::new() };
        fixture.assert_from_others(&others, "the task runs again");
    }
}

/// Each is a reason of its own, and a person decides about what they have read.
#[tokio::test]
async fn a_release_is_for_what_the_person_was_shown() {
    let fixture = Fixture::merging_by_itself();
    fixture.request(FAILS).await;
    fixture.ends(TaskState::Error).await;
    fixture.write_by_hand("new");
    let text = || Some(FAILS.to_owned());
    let lead = fixture.scheduler.for_a_lead();
    lead.retry(project(), id(1), text(), None).await.unwrap();
    fixture.ends(TaskState::Error).await;
    let new = files(&["new"]);
    fixture.assert_from_others(&[Origin::Lead, new.clone()], "both");

    fixture.release(Some(vec![Origin::Lead])).await;
    fixture.assert_from_others(slice::from_ref(&new), "they did not see the file");
    lead.retry(project(), id(1), text(), None).await.unwrap();
    fixture.ends(TaskState::Error).await;
    fixture.release(Some(vec![new])).await;
    fixture.assert_from_others(&[Origin::Lead], "it came later");
    fixture.release(None).await;
    fixture.assert_from_others(&[], "all of them");
}

/// A comparison would say nothing that the person does not have to read already. Their release is
/// for the files as they are at that moment.
#[tokio::test]
async fn files_are_compared_only_as_long_as_they_hold_nothing_back() {
    let fixture = Fixture::merging_by_itself();
    fixture.request(FAILS).await;
    fixture.ends(TaskState::Error).await;
    fixture.write_by_hand("new");
    let retry = async || {
        let text = Some(FAILS.to_owned());
        let retried = fixture.scheduler.retry(project(), id(1), text, None);
        retried.await.unwrap();
        fixture.ends(TaskState::Error).await;
    };
    retry().await;
    let new = [files(&["new"])];
    fixture.assert_from_others(&new, "an edit");

    fs::remove_file(fixture.files_left()).unwrap();
    fixture.write_by_hand("newer");
    retry().await;
    fixture.assert_from_others(&new, "nothing was compared");
    assert!(!fixture.files_left().exists());

    fixture.release(None).await;
    retry().await;
    fixture.assert_from_others(&[], "the person took all of it");
    fixture.write_by_hand("code");
    retry().await;
    fixture.assert_from_others(&[files(&["code"])], "after the release");
}
