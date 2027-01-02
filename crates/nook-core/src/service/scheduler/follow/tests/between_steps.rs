//! Time passes between two steps of Nook, and the worktree is there all along. What somebody does in
//! it then is merged by a person. These tests protect
//! `docs/task-model.md#what-nook-merges-by-itself`.

use std::slice;

use nook_protocol::by_hand::CommitBy;
use nook_protocol::event::Origin;
use nook_test_support::{APPLE_DOUBLE, DS_STORE, wait_until_exists};

use super::by_nook::{FAILS, MINE};
use super::no_answer::until;
use super::*;
use crate::system::lock::ProjectLock;

/// The gate "test" passes once the home has this file.
const GOOD: &str = "good";

fn files(names: &[&str]) -> Origin {
    Origin::Files {
        names: names.iter().map(ToString::to_string).collect(),
        more: 0,
    }
}

fn origins(task: &Task) -> Vec<Origin> {
    let others = task.others_in_it().iter();
    others.map(|it| it.origin.clone()).collect()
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

    async fn release_only(&self, shown: u64) {
        let shown = vec![shown];
        let released = self.scheduler.hold_merge(project(), id(1), false, shown);
        released.await.unwrap();
    }

    /// The number of the reason that came last.
    fn last_number(&self) -> u64 {
        self.task().others_in_it().last().unwrap().number
    }

    async fn fails_again(&self) {
        let text = Some(FAILS.to_owned());
        let retried = self.scheduler.retry(project(), id(1), text, None);
        retried.await.unwrap();
        self.ends(TaskState::Error).await;
    }

    #[track_caller]
    fn assert_from_others(&self, others: &[Origin], what: &str) {
        let task = self.task();
        assert_eq!(origins(&task), others, "{what}: {}", task.reason);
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

/// Nobody can tell it from what the gate writes, but it is known once another agent would get it,
/// whatever that does with it.
#[tokio::test]
async fn what_changes_while_a_gate_runs_is_noticed_before_the_next_agent_starts() {
    for (by_gate, is_stopped, next) in [
        (true, false, None),
        (false, false, None),
        (false, true, None),
        (false, false, Some("echo more >> new")),
        (false, false, Some("rm new; echo again > code")),
    ] {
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
        let next = next.map(str::to_owned);
        let retried = fixture.scheduler.retry(project(), id(1), next, None);
        retried.await.unwrap();
        fixture.ends(TaskState::Passed).await;
        let origin = if is_stopped {
            Origin::InGates {
                names: vec!["new".to_owned()],
                more: 0,
                is_interrupted: true,
            }
        } else {
            files(&["new"])
        };
        fixture.assert_from_others(&[origin], "the next agent got it");
    }
}

/// Nook refuses both if the worktree has anything else than the commit, and somebody can still
/// change something before they begin. Here, they remove what a gate left.
#[tokio::test]
async fn a_change_before_the_setup_of_a_recheck_or_before_an_update_is_noticed() {
    const LEAVES: &str =
        "&& { [ ! -e \"$HOME/leaves\" ] || echo x > new; } && [ -e \"$HOME/good\" ]";
    for (is_update, is_changed) in [(false, false), (false, true), (true, false), (true, true)] {
        let fixture = Fixture::merging_with(|it| {
            let gate = it.replace("&& true", LEAVES);
            // Without it, the comparison before the gate would find the same.
            format!("{gate}[worktree]\nsetup = \"true\"\n")
        });
        fixture.make(GOOD);
        fixture.request("echo first > code").await;
        fixture.ends(TaskState::Passed).await;
        let leaves = fixture.home.path().join("leaves");
        if is_changed {
            fs::write(&leaves, "").unwrap();
        }
        if !is_update {
            fs::remove_file(fixture.home.path().join(GOOD)).unwrap();
        }
        fixture.request_after(&[1], "echo two > two").await;
        let scheduler = &fixture.scheduler;
        scheduler.wait(&project(), id(2)).await.unwrap();
        fixture.make(GOOD);
        let _ = fs::remove_file(&leaves);
        if is_update {
            fixture.change_the_first("echo better > code").await;
        }
        let worktree = fixture.store().task(id(2)).unwrap().worktree;
        if is_changed {
            fs::remove_file(worktree.join("new")).unwrap();
        }
        if is_update {
            scheduler.update(project(), id(2)).await.unwrap();
        } else {
            let nook = NookDir::new(fixture.home.nook_dir());
            fs::write(nook.setup_again(&project(), id(2)), "").unwrap();
            let rechecked = scheduler.recheck_seen(project(), id(2), Vec::new(), None);
            rechecked.await.unwrap();
        }
        let task = scheduler.wait(&project(), id(2)).await.unwrap();
        let code = fs::read_to_string(worktree.join("code")).unwrap();
        assert_eq!(code == "better\n", is_update);
        let new = [files(&["new"])];
        let others = if is_changed { &new[..] } else { &[] };
        assert_eq!(origins(&task), others, "{is_update}");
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

    let by_lead = fixture.task().others_in_it()[0].number;
    fixture.release_only(by_lead).await;
    fixture.assert_from_others(slice::from_ref(&new), "they did not see the file");
    let shown = fixture.last_number();
    lead.retry(project(), id(1), text(), None).await.unwrap();
    fixture.ends(TaskState::Error).await;
    fixture.release_only(shown).await;
    fixture.assert_from_others(&[Origin::Lead], "it came later");
    fixture.release().await;
    fixture.assert_from_others(&[], "all of them");

    // Another client still shows the first edit, and its person agrees to that.
    fs::write(fixture.task().worktree.join("new"), "again\n").unwrap();
    fixture.fails_again().await;
    fixture.release_only(shown).await;
    fixture.assert_from_others(&[new], "the same file was changed again");
}

/// The next agent works with each of them, and a person who releases the task has to hear of it.
#[tokio::test]
async fn files_are_compared_also_while_others_hold_the_task() {
    let fixture = Fixture::merging_by_itself();
    fixture.request(FAILS).await;
    fixture.ends(TaskState::Error).await;
    fixture.write_by_hand("new");
    fixture.fails_again().await;
    fixture.fails_again().await;
    let [new, newer, code] = ["new", "newer", "code"].map(|name| files(&[name]));
    fixture.assert_from_others(slice::from_ref(&new), "an edit is named once");
    let shown = fixture.last_number();

    fixture.write_by_hand("newer");
    fixture.fails_again().await;
    fixture.assert_from_others(&[new, newer.clone()], "a second edit");
    // Nothing has found this one yet.
    fixture.write_by_hand("code");
    fixture.release_only(shown).await;
    fixture.assert_from_others(slice::from_ref(&newer), "they saw the first one");
    fixture.fails_again().await;
    fixture.assert_from_others(&[newer, code], "a release accepts only what was shown");
}

/// Nobody knows then what the files were. Somebody who takes them as they are ends that.
#[tokio::test]
async fn after_nook_could_not_look_files_are_compared_only_from_the_release_on() {
    let fixture = Fixture::merging_by_itself();
    fixture.request(FAILS).await;
    fixture.ends(TaskState::Error).await;
    fs::remove_file(fixture.files_left()).unwrap();
    fixture.fails_again().await;
    let why = "nothing says how the last step left them".to_owned();
    let unseen = [Origin::Unseen { why }];
    fixture.assert_from_others(&unseen, "nobody knows");
    fixture.write_by_hand("new");
    fixture.fails_again().await;
    fixture.assert_from_others(&unseen, "nothing was compared");
    assert!(!fixture.files_left().exists());

    fixture.release().await;
    fixture.fails_again().await;
    fixture.assert_from_others(&[], "the person took all of it");
    fixture.write_by_hand("code");
    fixture.fails_again().await;
    fixture.assert_from_others(&[files(&["code"])], "after the release");
}

/// The person has not seen the edit, because nothing has found it yet.
#[tokio::test]
async fn the_end_of_a_hold_by_a_person_accepts_no_edit() {
    let fixture = Fixture::merging_by_itself();
    fixture.request(FAILS).await;
    fixture.ends(TaskState::Error).await;
    let held = { &fixture.scheduler }.hold_merge(project(), id(1), true, Vec::new());
    held.await.unwrap();
    fixture.write_by_hand("new");
    fixture.release().await;
    fixture.assert_from_others(&[], "nothing was compared");

    let retried = fixture.scheduler.retry(project(), id(1), None, None);
    retried.await.unwrap();
    fixture.ends(TaskState::Error).await;
    fixture.assert_from_others(&[files(&["new"])], "the next run");
}

/// Such a file would keep the worktree, or stop a gate, as often as somebody looks at the files.
#[tokio::test]
async fn a_file_that_macos_writes_by_itself_changes_nothing() {
    let fixture = Fixture::with_two_gates("true");
    fixture.request(MINE).await;
    fixture.until_event(has_begun).await;
    for (name, text) in [(".DS_Store", DS_STORE), ("._code", APPLE_DOUBLE)] {
        fs::write(fixture.task().worktree.join(name), text).unwrap();
    }
    fixture.make("go");
    fixture.ends(TaskState::Passed).await;
    let shown = fixture.details().await;
    assert_eq!(shown.worktree_now.unwrap_or_default().uncommitted, [""; 0]);

    let commit = fixture.task().commit.unwrap();
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    dropped.await.unwrap();
    assert!(!fixture.task().worktree.exists());
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/1"]), commit);
}
