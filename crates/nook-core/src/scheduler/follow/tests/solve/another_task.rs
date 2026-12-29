//! Tests of a run that takes in another task whose pull request GitHub merges by itself. They protect
//! `docs/task-model.md#a-task-whose-pull-request-merges-by-itself`.

use super::super::start::EVERY_WAY;
use super::*;
use crate::conflicts::{Comes, FoundConflicts};

const THEIRS: &str = "echo theirs > code";

impl Fixture {
    /// Lets GitHub merge the pull request of the task, which has ended, once its checks have passed.
    /// Returns the commit of the task.
    async fn merges_by_itself(&mut self, number: u64) -> String {
        self.approve(number).await;
        self.push(id(number)).await;
        let task = self.task_of(number);
        let pull_request = task.pull_request.unwrap().number;
        self.github.set_auto_merge(pull_request, true);
        self.round().await;
        task.commit.unwrap()
    }

    fn task_of(&self, number: u64) -> Task {
        self.store().task(id(number)).unwrap()
    }

    /// Task 1 with such a pull request, where an agent runs `solves` if it is asked. Returns its commit
    /// too.
    async fn with_other(solves: &str, settings: &str) -> (Self, String) {
        let mut fixture = Self::solving(solves, "true", settings);
        fixture.run(THEIRS).await;
        let commit = fixture.merges_by_itself(1).await;
        (fixture, commit)
    }

    /// Checks that the task has solved its conflict with task 1, and comes after it.
    #[track_caller]
    fn comes_after_the_first(&self, task: &Task, theirs: &str) {
        self.is_solved(task, theirs);
        assert_eq!(task.after, [id(1)]);
        let had = task.earlier.iter().map(|it| (it.task, it.had.as_deref()));
        assert_eq!(had.collect::<Vec<_>>(), [(id(1), Some(theirs))]);
        assert_eq!(self.times_asked(task.id.get()), 1);
    }

    /// Checks that the task went through its gates without task 1.
    #[track_caller]
    fn is_alone(&self, task: &Task, theirs: &str, why: &str) {
        let passed = [TaskState::Passed, TaskState::NeedsReview];
        assert!(passed.contains(&task.state), "{why}: {}", task.reason);
        assert_eq!((&task.after, &task.taken_in), (&vec![], &vec![]), "{why}");
        let commit = task.commit.as_ref().unwrap();
        let base = self.repo.git(&["merge-base", theirs, commit]);
        assert_ne!(base, theirs, "{why}");
    }
}

/// #644, the second row of the table: "Takes in the commit of that pull request, and the task comes
/// after the other one from then on, as with `nook run --after`"
#[tokio::test]
async fn a_pull_request_that_merges_by_itself_is_taken_in_before_the_gates() {
    let (fixture, theirs) = Fixture::with_other(SOLVES, "").await;

    fixture.request_after(&[], MINE).await;
    let task = fixture.end(2).await;

    fixture.comes_after_the_first(&task, &theirs);
    let details = fixture.details_of(2).await;
    assert_eq!(start(&details), (&*theirs, vec![1]));
    assert_eq!(changed(&details), ["code"]);
    // The gates and the risk checks see only what the task changed itself.
    let patch = fixture.diff();
    assert!(patch.contains("-theirs\n+both 2"), "{patch}");
    let asked = fs::read_to_string(fixture.at("asked-2")).unwrap();
    assert!(asked.contains(&format!("`git merge {theirs}`")), "{asked}");
    assert!(asked.contains("task 1"), "{asked}");

    let waits = "it waits for the merge of task 1";
    assert_eq!(task.too_early().as_deref(), Some(waits));
    // Nothing of it went to GitHub, and nothing was pushed for the other one.
    assert_eq!(fixture.github.branch("nook/2"), None);
    assert_eq!(fixture.github.branch("nook/1"), Some(theirs));
}

#[tokio::test]
async fn a_merge_that_the_agent_did_not_commit_says_with_which_task_it_was() {
    let (fixture, theirs) = Fixture::with_other("$merge >&2 || true; echo both > code", "").await;
    fixture.request_after(&[], MINE).await;
    fixture.comes_after_the_first(&fixture.end(2).await, &theirs);
    let subject = fixture.repo.git(&["log", "-1", "--format=%s", "nook/2"]);
    assert!(subject.ends_with(" (conflict with task 1)"), "{subject}");
}

/// A squash and a rebase leave the commit that was taken in out of the base branch.
#[tokio::test]
async fn its_pull_request_shows_only_its_own_changes_however_and_whenever_the_other_is_merged() {
    for how in EVERY_WAY {
        for is_before in [true, false] {
            let why = format!("{how:?} {is_before}");
            let (mut fixture, theirs) = Fixture::with_other("", "").await;
            fixture.solves(&fixture.holds("solving", SOLVES));
            let work = fixture.holds("works", MINE);
            fixture.request_after(&[], &work).await;
            fixture.until_held("works").await;
            if is_before {
                // Nook has not heard of it when it looks.
                fixture.github.merge(1, how);
            }
            fixture.go("works");
            fixture.until_held("solving").await;
            if !is_before {
                fixture.github.merge(1, how);
            }
            fixture.round().await;
            assert_eq!(fixture.task().state, TaskState::Merged, "{why}");
            fixture.go("solving");
            let task = fixture.end(2).await;
            fixture.comes_after_the_first(&task, &theirs);

            if how != Merge::Commit {
                fixture.scheduler.update(project(), id(2)).await.unwrap();
                let task = fixture.end(2).await;
                assert_eq!(task.update_conflict, None, "{why}");
            }
            if fixture.task_of(2).state == TaskState::NeedsReview {
                fixture.approve(2).await;
            }
            assert_eq!(fixture.task_of(2).too_early(), None, "{why}");
            fixture.push(id(2)).await;

            let remote = fixture.github.repository();
            let diff = ["diff", "main...nook/2"];
            let diff = nook_test_support::git(&remote, &diff);
            assert!(diff.contains("-theirs\n+both 2"), "{why}: {diff}");
            fixture.round().await;
            assert_eq!(fixture.task_of(2).pull_request_problems(), [], "{why}");
        }
    }
}

/// Lets as many tasks as there are in `order` change the same file, and their agents end in this order.
/// Each one gets a pull request that merges by itself if it may have one, and none is merged.
async fn end_in(order: &[u64]) {
    let mut fixture = Fixture::solving(SOLVES, "true", "");
    exclusive(&fixture, 10);
    for number in 1..=order.len() {
        let name = format!("works-{number}");
        let script = fixture.holds(&name, &format!("echo {number} > code"));
        fixture.request_after(&[], &script).await;
        fixture.until_held(&name).await;
    }
    let (first, later) = order.split_first().unwrap();
    fixture.go(&format!("works-{first}"));
    fixture.end(*first).await;
    let theirs = fixture.merges_by_itself(*first).await;
    for &number in later {
        fixture.go(&format!("works-{number}"));
        let task = fixture.end(number).await;
        fixture.is_solved(&task, &theirs);
        assert_eq!(task.after, [id(*first)], "{order:?} {number}");
        assert_eq!(fixture.times_asked(number), 1, "{order:?} {number}");
        assert!(task.too_early().is_some(), "{order:?} {number}");
    }
}

#[tokio::test]
async fn two_tasks_end_in_each_order() {
    for order in [[1, 2], [2, 1]] {
        end_in(&order).await;
    }
}

#[tokio::test]
async fn three_tasks_end_in_each_order_that_begins_with_the_first() {
    for order in [[1, 2, 3], [1, 3, 2]] {
        end_in(&order).await;
    }
}

#[tokio::test]
async fn three_tasks_end_in_each_order_that_begins_with_the_second() {
    for order in [[2, 1, 3], [2, 3, 1]] {
        end_in(&order).await;
    }
}

#[tokio::test]
async fn three_tasks_end_in_each_order_that_begins_with_the_last() {
    for order in [[3, 1, 2], [3, 2, 1]] {
        end_in(&order).await;
    }
}

/// The agent keeps the slot, and the dependency that comes later does not send the task back to wait.
#[tokio::test]
async fn in_one_slot_the_next_task_begins_once_the_first_has_solved_it() {
    let mut fixture = Fixture::solving("", "true", "");
    exclusive(&fixture, 1);
    fixture.run(THEIRS).await;
    let theirs = fixture.merges_by_itself(1).await;
    fixture.solves(&fixture.holds("solving", SOLVES));
    fixture.request_after(&[], "echo 2 > code").await;
    fixture.request_after(&[], "echo 3 > code").await;
    fixture.until_held("solving").await;
    assert_eq!(fixture.task_of(3).state, TaskState::Queued);
    fixture.go("solving");

    for number in [2, 3] {
        let task = fixture.end(number).await;
        fixture.comes_after_the_first(&task, &theirs);
        let changes = fixture.changes(number);
        assert!(changes.iter().all(|it| it.to != TaskState::Queued));
    }
}

/// No lock of the project and no turn of the gate is held meanwhile.
#[tokio::test]
async fn a_task_without_a_conflict_stays_independent_and_ends_while_another_solves_one() {
    let mut fixture = Fixture::solving("", "true", "");
    exclusive(&fixture, 10);
    fixture.run(THEIRS).await;
    let theirs = fixture.merges_by_itself(1).await;
    fixture.solves(&fixture.holds("solving", SOLVES));
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;

    fixture.request_after(&[], "echo x > apart").await;
    let third = fixture.end(3).await;

    fixture.is_alone(&third, &theirs, "no conflict");
    assert_eq!(fixture.times_asked(3), 0);
    assert_eq!(fixture.task_of(2).state, TaskState::Running);
    fixture.go("solving");
    fixture.comes_after_the_first(&fixture.end(2).await, &theirs);
}

#[tokio::test]
async fn nothing_is_taken_in_if_the_settings_or_github_do_not_say_so() {
    let off = "[worktree]\ntake_in_base = false\n";
    for (why, settings, is_on) in [
        ("the setting is off", off, true),
        ("no auto-merge", "", false),
    ] {
        let (mut fixture, theirs) = Fixture::with_other(SOLVES, settings).await;
        fixture.github.set_auto_merge(1, is_on);
        fixture.round().await;

        fixture.request_after(&[], MINE).await;

        fixture.is_alone(&fixture.end(2).await, &theirs, why);
        assert_eq!(fixture.times_asked(2), 0, "{why}");
    }
}

/// What GitHub said to another daemon can be days old.
#[tokio::test]
async fn an_answer_from_before_the_start_of_the_daemon_does_not_count() {
    let (mut fixture, theirs) = Fixture::with_other(SOLVES, "").await;
    fixture.killed().await;
    fixture.request_after(&[], MINE).await;
    fixture.is_alone(&fixture.end(2).await, &theirs, "nobody asked");

    // GitHub says the same, so nothing new is recorded.
    fixture.round().await;
    fixture.request_after(&[], MINE).await;
    let task = fixture.end(3).await;
    fixture.comes_after_the_first(&task, &theirs);
}

/// Without a conversation, the task would be left with a conflict that it does not have to have yet.
#[tokio::test]
async fn nothing_is_taken_in_if_the_agent_cannot_be_asked() {
    let mut fixture = Fixture::new();
    fs::remove_file(fixture.home.nook_dir().join("nook.toml")).unwrap();
    fixture.run(THEIRS).await;
    fixture.push(id(1)).await;
    fixture.github.set_auto_merge(1, true);
    fixture.round().await;
    let theirs = fixture.task().commit.unwrap();

    fixture.request_after(&[], MINE).await;
    let task = fixture.end(2).await;

    fixture.is_alone(&task, &theirs, "no conversation");
    assert_eq!(task.update_conflict, None);
}

/// The base branch conflicts too, which is found right after that. So by then the other task was not
/// taken in, and it is not half recorded either.
#[tokio::test]
async fn in_a_stopped_project_nothing_is_taken_in() {
    let (fixture, theirs) = Fixture::with_other(SOLVES, "").await;
    let work = fixture.holds("works", MINE);
    fixture.request_after(&[], &work).await;
    fixture.until_held("works").await;
    fixture.commit_on_github(|main| {
        main.write("code", "newer\n");
    });
    let stop = fixture.scheduler.stop_project(project(), None, false);
    stop.await.unwrap();
    fixture.go("works");
    let store = fixture.store();
    let recorded = move || {
        let task = store.task(id(2)).unwrap();
        task.base_conflict().cloned().ok_or(task.state)
    };
    let recorded = spawn_blocking(move || wait_until(LONG, recorded));
    let conflict = recorded.await.unwrap();
    assert_eq!(
        (conflict.whose(), conflict.taken_in),
        ("main".to_owned(), None)
    );

    fixture.scheduler.start_project(project()).await.unwrap();

    let task = fixture.end(2).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    fixture.is_alone(&task, &theirs, "stopped");
}

/// As if the disk was full, or the daemon was killed after the merge and before the record.
#[tokio::test]
async fn a_merge_that_is_not_recorded_leaves_the_task_as_it_was() {
    let (fixture, theirs) = Fixture::with_other(SOLVES, "").await;
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON events
                       WHEN NEW.kind = 'state_changed'
                           AND NEW.data LIKE '%its agent is asked once%'
                       BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    let store = fixture.store();
    store.conn().execute_batch(refuses).unwrap();

    fixture.request_after(&[], MINE).await;

    let task = fixture.end(2).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!((&task.after, &task.update_conflict), (&vec![], &None));
    assert_eq!(task.commit, Some(fixture.head_of(2)));
    assert_eq!(fixture.file_at("nook/2", "code"), "mine");
    assert!(!fixture.at("asked-2").exists(), "no agent started");

    let accepts = "DROP TRIGGER refusal";
    store.conn().execute_batch(accepts).unwrap();
    let task = fixture.retried(2).await;
    fixture.comes_after_the_first(&task, &theirs);
}

#[tokio::test]
async fn a_daemon_that_is_killed_after_the_record_leaves_a_conflict_that_a_person_can_have_solved()
{
    let (mut fixture, theirs) = Fixture::with_other("", "").await;
    fixture.solves(&fixture.holds("solving", ":"));
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;

    fixture.killed().await;

    let task = fixture.end(2).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!(task.after, [id(1)]);
    assert_eq!(task.base_conflict().unwrap().taken_in, Some(id(1)));
    assert_eq!(task.commit, Some(fixture.head_of(2)));
    assert_eq!(fixture.file_at("nook/2", "code"), "mine");

    let script = format!("git merge -q {theirs} >&2 || true; echo both > code");
    let retried = { &fixture.scheduler }.retry(project(), id(2), Some(script), None);
    retried.await.unwrap();
    fixture.comes_after_the_first(&fixture.end(2).await, &theirs);
}

/// The task started from a newer base branch, so what is to be merged is a commit that Nook made of
/// that and of the other task. Without it, no commit says what the changes of the task are.
#[tokio::test]
async fn a_fix_ends_the_conflict_after_somebody_merged_the_branch_of_the_other_task_instead() {
    let (fixture, theirs) = Fixture::with_other("true", "").await;
    fixture.go_on_here();
    fixture.request_after(&[], MINE).await;
    let task = fixture.end(2).await;
    let start = &task.base_conflict().unwrap().built_on.start;
    assert_ne!(*start, theirs);

    let verdict = Verdict::Rejected {
        reason: "it is not solved".to_owned(),
    };
    let decided = fixture.scheduler.decide(project(), id(2), None, verdict);
    decided.await.unwrap();
    let script = "git merge -q nook/1 >&2 || true; echo both > code".to_owned();
    let retried = { &fixture.scheduler }.retry(project(), id(2), Some(script), None);
    retried.await.unwrap();
    let by_hand = fixture.end(2).await;
    assert_eq!(by_hand.state, TaskState::NeedsReview, "{}", by_hand.reason);
    assert!(by_hand.base_conflict().is_some());

    let plan = fixture.scheduler.plan_fix(project(), id(2), 0);
    let plan = plan.await.unwrap();
    assert!(plan.prompt.contains(&format!("`git merge {start}`")));
    // It is solved there already, so Git merges it without a conflict.
    let script = format!("git merge -q {start}");
    let fix = { &fixture.scheduler }.fix(project(), id(2), plan.faults(), script, 0, None);
    fix.await.unwrap();
    fixture.comes_after_the_first(&fixture.end(2).await, &theirs);
    assert_eq!(fixture.file_at("nook/2", "code"), "both");
    assert_eq!(changed(&fixture.details_of(2).await), ["code"]);
}

/// The base branch is not merged on top either, which would hide that the task lacks what it needs.
#[tokio::test]
async fn a_conflict_that_the_agent_does_not_solve_needs_a_person_until_a_fix_solves_it() {
    let (fixture, theirs) = Fixture::with_other("true", "").await;
    fixture.request_after(&[], MINE).await;
    let task = fixture.end(2).await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let says = "the last changes of task 1 conflict in code";
    let said = fixture.said_about_base(2).await;
    assert_eq!(said, Some(format!("{says}{IN_VAIN}")));
    assert_eq!(task.after, [id(1)]);
    let refused = fixture.scheduler.update(project(), id(2)).await;
    refused.unwrap_err();

    fixture.commit_on_github(|main| {
        main.write("newer", "x\n");
    });
    let verdict = Verdict::Rejected {
        reason: "it is not solved".to_owned(),
    };
    let decided = fixture.scheduler.decide(project(), id(2), None, verdict);
    decided.await.unwrap();
    let script = Some("echo x > more".to_owned());
    let retried = fixture.scheduler.retry(project(), id(2), script, None);
    retried.await.unwrap();
    let task = fixture.end(2).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(fixture.said_about_base(2).await.as_deref(), Some(says));
    let files = ["ls-tree", "--name-only", "nook/2"];
    assert!(!fixture.repo.git(&files).contains("newer"));

    let plan = fixture.scheduler.plan_fix(project(), id(2), 0);
    let plan = plan.await.unwrap();
    let fault = Fault::BaseConflict {
        base: "task 1".to_owned(),
    };
    assert_eq!(plan.faults(), [fault]);
    assert!(plan.prompt.contains(&format!("`git merge {theirs}`")));
    let script = format!("git merge -q {theirs} >&2 || true; echo both > code");
    let fix = { &fixture.scheduler }.fix(project(), id(2), plan.faults(), script, 0, None);
    fix.await.unwrap();
    fixture.comes_after_the_first(&fixture.end(2).await, &theirs);
}

/// #644, "The changes that it took in are not removed by themselves"
#[tokio::test]
async fn the_task_says_that_the_other_one_changed_its_mind_and_keeps_what_it_has() {
    let (mut fixture, theirs) = Fixture::with_other(SOLVES, "").await;
    fixture.request_after(&[], MINE).await;
    let own = fixture.end(2).await.commit.unwrap();
    let shown = async |fixture: &Fixture| {
        let about = fixture.details_of(2).await.task.about_earlier;
        about.unwrap_or_default()
    };
    assert_eq!(shown(&fixture).await, "");

    fixture.github.set_auto_merge(1, false);
    fixture.round().await;
    let says = "does not merge by itself anymore";
    assert!(shown(&fixture).await.contains(says));

    fixture.github.set_auto_merge(1, true);
    fixture.round().await;
    assert_eq!(shown(&fixture).await, "");

    fixture.commit_to_the_pull_request();
    fixture.round().await;
    let says = "its pull request has other commits";
    assert!(shown(&fixture).await.contains(says));

    fixture.github.close(1);
    fixture.round().await;
    let about = shown(&fixture).await;
    let is_closed = ["closed without a merge", "(dropped)"];
    assert!(is_closed.iter().any(|it| about.contains(it)), "{about}");
    if !fixture.task().state.is_closed() {
        let dropped = fixture.scheduler.drop_task(project(), id(1), None).await;
        dropped.unwrap();
        assert!(shown(&fixture).await.contains("(dropped)"));
    }

    let task = fixture.task_of(2);
    assert_eq!(task.commit.as_ref(), Some(&own));
    assert_eq!(fixture.head_of(2), own);
    let base = fixture.repo.git(&["merge-base", &theirs, &own]);
    assert_eq!(base, theirs, "the branch still has it");
}

/// What the details, `nook status`, and `--json` are made from.
#[tokio::test]
async fn the_details_have_the_conflict_with_the_task_that_was_taken_in() {
    let (fixture, _) = Fixture::with_other("", "").await;
    fixture.solves(&fixture.holds("solving", SOLVES));
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;
    let comes = || {
        let tasks = fixture.store().tasks().unwrap().into_iter();
        let tasks = tasks.map(|task| (task.id, task)).collect();
        // Also if no look has found anything.
        let known = FoundConflicts::default().of(id(2), &tasks).unwrap();
        let with = known.with.into_iter();
        with.map(|with| (with.task.unwrap().id, with.files, with.comes))
            .collect::<Vec<_>>()
    };
    let files = || vec!["code".to_owned()];
    assert_eq!(comes(), [(id(1), files(), Comes::BeingSolved)]);
    fixture.go("solving");
    fixture.end(2).await;
    assert_eq!(comes(), [(id(1), files(), Comes::TakenIn)]);
}
