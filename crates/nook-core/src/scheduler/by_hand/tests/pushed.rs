//! Tests of a person who pushes what they committed. What counts as a push is decided in
//! `crate::by_hand::pushed`, whose tests have every case.

use super::*;
use crate::decision;
use crate::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::pull_request::{PullRequestState, PullRequestStatus};
use crate::scheduler::old_git::tests::put_old_git;

/// Like [`app`], with a repository to push to.
fn app_with_origin(settings: &str) -> App {
    let app = app(settings);
    add_remote(&app, "origin");
    app
}

fn add_remote(app: &App, name: &str) {
    let place = app.home.path().join(format!("{name}.git"));
    let place = place.to_str().unwrap();
    app.repo.git(&["init", "--quiet", "--bare", place]);
    app.repo.git(&["remote", "add", name, place]);
}

/// Pushes what the worktree of `task` has to its branch.
fn push(task: &Task) {
    push_with(task, &["origin", "HEAD"]);
}

fn push_with(task: &Task, args: &[&str]) {
    git(&task.worktree, &[&["push", "--quiet"], args].concat());
}

/// GitHub says that the pull request of the task `id` is in `state` and has `commit`.
fn record_status(app: &App, id: TaskId, state: PullRequestState, commit: &str) {
    let status = PullRequestStatus {
        state,
        commit: commit.to_owned(),
        // The repository does not have the one of the sample.
        base_commit: None,
        ..sample_status()
    };
    let pull_request = sample_pull_request();
    let mut store = app.open_store();
    store.record_push(id, pull_request, Some(status)).unwrap();
}

/// What the agent left that keeps the gates from passing.
fn correct(task: &Task) {
    for file in ["broken", "slow", "doubtful"] {
        let _ = fs::remove_file(task.worktree.join(file));
    }
}

impl App {
    /// One round, which starts the gates of the task `id`. Returns it at the end of that run, which
    /// is its last one of `runs`.
    async fn starts(&self, id: TaskId, runs: u32) -> Task {
        self.round().await;
        let task = self.end(id).await;
        assert_eq!(task.runs, runs, "{}", task.reason);
        task
    }

    /// Two rounds, which leave the task `id` where it is.
    async fn starts_nothing(&self, id: TaskId) -> Task {
        let before = self.open_store().task(id).unwrap();
        self.round().await;
        let after = self.look(id).await;
        assert_eq!(
            (after.state, after.runs, &after.commit),
            (before.state, before.runs, &before.commit),
            "{}",
            after.reason
        );
        after
    }

    async fn push_waits(&self, id: TaskId) -> Option<String> {
        self.worktree_now(id).await.push_waits
    }

    fn at_most_one_task(&self) {
        let toml = fs::read_to_string(self.repo.path().join("nook.toml")).unwrap();
        let toml = format!("max_parallel = 1\n{toml}");
        self.repo.write_nook_toml(&toml).commit("one slot");
    }
}

#[tokio::test]
async fn a_push_starts_the_gates_in_each_state_and_no_agent_starts() {
    for with_pull_request in [false, true] {
        let app = app_with_origin("");
        for from in STATES {
            let task = ended(&app, from).await;
            let id = task.id;
            if with_pull_request {
                record_status(&app, id, PullRequestState::Open, "c0ffee");
            }
            // What others did meanwhile stays out of the branch that was pushed.
            app.repo.write("on-main", id.to_string()).commit("go on");
            correct(&task);
            let first = commit(&task, "first");
            let second = commit(&task, "second");
            let waits = app.starts_nothing(id).await;
            assert_eq!(waits.by_hand.unwrap().describe(), "2 commits by you");

            push(&task);
            if with_pull_request {
                // GitHub was asked before the push, so it names an older commit of the task.
                record_status(&app, id, PullRequestState::Open, &first);
            }
            let passed = app.starts(id, 2).await;
            assert_eq!(passed.state, TaskState::Passed, "{}", passed.reason);
            assert_eq!(passed.commit.as_ref(), Some(&second));
            assert_eq!(git(&task.worktree, &["rev-parse", "HEAD"]), second);
            let details = app.shown(id).await;
            assert_eq!(agents(&details), 1);
            assert_eq!(details.commits_by_hand.len(), 2);
            let of_the_run = details.checks.iter().filter(|check| check.run == 2);
            let checked: Vec<_> = of_the_run.map(|check| &check.result.commit).collect();
            assert_eq!(checked, [&second, &second]);
            let said = app.events(id).into_iter().find_map(|event| match event {
                Event::StateChanged(change) if change.reason.contains("by hand") => {
                    Some(change.reason)
                }
                _ => None,
            });
            assert_eq!(
                said.as_deref(),
                Some(
                    "the branch was pushed by hand, so the gates run on what it has now: \
                     2 commits by you"
                )
            );
            // That push is over.
            assert_eq!(app.starts_nothing(id).await.by_hand, None);
        }
    }
}

#[tokio::test]
async fn one_push_starts_the_gates_once_also_after_a_restart() {
    let mut app = app_with_origin("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    commit(&task, "broken");
    push(&task);
    let failed = app.starts(id, 2).await;
    assert_eq!(failed.state, TaskState::Failed, "{}", failed.reason);
    app.starts_nothing(id).await;
    kill(&app).await;
    restart(&mut app).await;
    app.starts_nothing(id).await;

    correct(&task);
    commit_all(&task, "Correct it");
    app.starts_nothing(id).await;
    push(&task);
    assert_eq!(app.starts(id, 3).await.state, TaskState::Passed);
}

#[tokio::test]
async fn a_push_that_the_daemon_did_not_get_to_is_for_the_next_one() {
    let mut app = app_with_origin("");
    let task = app.run("echo x > code").await;
    commit(&task, "added");
    app.look(task.id).await;
    push(&task);
    kill(&app).await;
    restart(&mut app).await;
    assert_eq!(app.starts(task.id, 2).await.state, TaskState::Passed);
}

#[tokio::test]
async fn the_next_daemon_does_not_begin_again_what_a_push_had_begun() {
    let (mut app, task) = killed_when_taking_over(|task| drop(commit(task, "added"))).await;
    add_remote(&app, "origin");
    push(&task);
    restart(&mut app).await;
    let ended = app.end(task.id).await;
    assert_eq!((ended.state, ended.runs), (TaskState::Passed, 2));
    app.starts_nothing(task.id).await;
}

#[tokio::test]
async fn what_is_not_committed_is_kept_and_the_gates_start_once_it_is_gone_or_pushed_too() {
    for commits_the_rest in [false, true] {
        let app = app_with_origin("");
        let task = app.run("echo x > code").await;
        let id = task.id;
        let new = commit(&task, "added");
        push(&task);
        let rest = task.worktree.join("rest");
        fs::write(&rest, "work of a person\n").unwrap();
        fs::write(task.worktree.join("code"), "changed\n").unwrap();
        assert_eq!(app.push_waits(id).await, None);

        app.round().await;
        let waits = app.open_store().task(id).unwrap();
        assert_eq!((waits.state, waits.runs), (TaskState::Passed, 1));
        assert_eq!(fs::read_to_string(&rest).unwrap(), "work of a person\n");
        let now = app.worktree_now(id).await;
        assert_eq!(now.uncommitted, ["code", "rest"]);
        let why = now.push_waits.unwrap();
        assert!(why.contains(" M code") && why.contains("?? rest"), "{why}");

        let expected = if commits_the_rest {
            // After the second try, a round is left out, but not for another commit.
            app.round().await;
            let all = commit_all(&task, "Add the rest");
            assert_eq!(app.push_waits(id).await, None, "it is not pushed yet");
            push(&task);
            all
        } else {
            fs::remove_file(&rest).unwrap();
            git(&task.worktree, &["checkout", "--quiet", "code"]);
            new
        };
        let passed = app.starts(id, 2).await;
        assert_eq!(passed.state, TaskState::Passed, "{}", passed.reason);
        assert_eq!(passed.commit, Some(expected));
        assert_eq!(app.shown(id).await.worktree_now, None);
    }
}

/// A file was saved after the last look, so the run ended before it had a gate.
#[tokio::test]
async fn a_run_that_ended_before_its_gates_does_not_use_the_push_up() {
    let (mut app, task) = killed_when_taking_over(|task| drop(commit(task, "added"))).await;
    let id = task.id;
    add_remote(&app, "origin");
    push(&task);
    let later = task.worktree.join("later");
    fs::write(&later, "").unwrap();
    restart(&mut app).await;
    let ended = app.end(id).await;
    assert_eq!((ended.state, ended.runs), (TaskState::Error, 2));

    app.starts_nothing_at_first(id, "?? later").await;
    fs::remove_file(&later).unwrap();
    assert_eq!(app.starts(id, 3).await.state, TaskState::Passed);
}

#[tokio::test]
async fn no_gate_starts_after_a_push_in_a_worktree_that_was_never_set_up() {
    let app = app_with_origin("[worktree]\nsetup = \"test -e added\"\n");
    let task = app.run("echo x > code").await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    commit(&task, "added");
    push(&task);
    app.starts_nothing_at_first(task.id, "was never ready")
        .await;
}

#[tokio::test]
async fn a_push_of_something_else_starts_nothing() {
    let app = app_with_origin("");
    add_remote(&app, "fork");
    let task = app.run("echo x > code").await;
    let id = task.id;
    commit(&task, "added");
    push_with(&task, &["origin", "HEAD:another"]);
    push_with(&task, &["fork", "HEAD"]);
    app.starts_nothing(id).await;

    // Pushed, but there is more in the worktree by now.
    push(&task);
    let more = commit(&task, "more");
    app.starts_nothing(id).await;
    assert_eq!(app.push_waits(id).await, None);
    push(&task);
    assert_eq!(app.starts(id, 2).await.commit, Some(more));
}

#[tokio::test]
async fn a_branch_that_was_rewritten_and_pushed_waits_for_the_person() {
    let app = app_with_origin("");
    let task = app.run("echo x > code").await;
    push(&task);
    let id = task.id;
    git(&task.worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    let new = commit(&task, "other");
    push_with(&task, &["--force", "origin", "HEAD"]);
    let waits = app.starts_nothing(id).await;
    let found = waits.by_hand.unwrap();
    assert_eq!(found.describe(), "the branch was rewritten");
    assert_eq!(app.takes_over(id).await.commit, Some(new));
}

#[tokio::test]
async fn what_is_pushed_while_the_gates_run_gets_a_run_of_its_own() {
    let app = app_with_origin("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    commit(&task, "slow");
    push(&task);
    app.round().await;
    app.until_gate_runs(id).await;
    let again = commit(&task, "again");
    push(&task);
    app.round().await;
    app.let_go();
    let ended = app.end(id).await;
    assert_eq!((ended.state, ended.runs), (TaskState::Error, 2));

    let passed = app.starts(id, 3).await;
    assert_eq!(passed.state, TaskState::Passed, "{}", passed.reason);
    assert_eq!(passed.commit, Some(again));
    assert_eq!(agents(&app.shown(id).await), 1);
}

#[tokio::test]
async fn a_closed_or_merged_pull_request_comes_first() {
    let app = app_with_origin("");
    for state in [PullRequestState::Closed, PullRequestState::Merged] {
        let task = app.run("echo x > code").await;
        let new = commit(&task, "added");
        push(&task);
        record_status(&app, task.id, state, &new);
        app.starts_nothing(task.id).await;
    }
}

#[tokio::test]
async fn a_branch_that_cannot_be_read_starts_nothing_and_keeps_no_other_task_back() {
    let app = app_with_origin("");
    let first = app.run("echo x > code").await;
    let second = app.run("echo y > code").await;
    let new = commit(&first, "added");
    push(&first);
    commit(&second, "added");
    push(&second);
    // The branch names an object that is not there, on both sides.
    let refs = app.repo.path().join(".git/refs");
    let here = refs.join("heads").join(&first.branch);
    let there = refs.join("remotes/origin").join(&first.branch);
    for name in [&here, &there] {
        fs::write(name, format!("{}\n", "1".repeat(40))).unwrap();
    }
    assert_eq!(app.starts(second.id, 2).await.state, TaskState::Passed);
    assert_eq!(app.open_store().task(first.id).unwrap().runs, 1);

    for name in [&here, &there] {
        fs::write(name, format!("{new}\n")).unwrap();
    }
    assert_eq!(app.starts(first.id, 2).await.commit, Some(new));
}

#[tokio::test]
async fn a_worktree_that_is_away_is_not_an_answer() {
    let app = app_with_origin("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    commit(&task, "added");
    push(&task);
    let aside = app.home.path().join("aside");
    fs::rename(&task.worktree, &aside).unwrap();
    let log = app.log_of_a_round().await;
    let said = "the gates do not start after a push yet";
    assert_eq!(log.matches(said).count(), 1, "{log}");
    assert_eq!(app.open_store().task(id).unwrap().runs, 1);
    let waits = app.open_store().task(id).unwrap();
    assert!(app.scheduler.why_push_waits(&app.project, &waits).is_some());
    let log = app.log_of_a_round().await;
    assert!(!log.contains(said), "it is the same reason: {log}");

    fs::rename(&aside, &task.worktree).unwrap();
    // The next round is left out, because the second try failed too.
    app.starts_nothing_yet(id).await;
    assert_eq!(app.starts(id, 2).await.state, TaskState::Passed);
}

impl App {
    /// What one round says in the log.
    async fn log_of_a_round(&self) -> String {
        let (scheduler, project) = (self.scheduler.clone(), self.registered());
        let round = move || logged(|| drop(scheduler.look_after(&project, &Round::default()))).1;
        spawn_blocking(round).await.unwrap()
    }

    /// One round, which leaves out the task `id`.
    async fn starts_nothing_yet(&self, id: TaskId) {
        let before = self.events(id);
        self.round().await;
        assert_eq!(self.events(id), before);
    }
}

#[tokio::test]
async fn a_push_waits_for_a_stopped_project_and_for_a_slot() {
    let app = app_with_origin("");
    app.at_most_one_task();
    let task = app.run("echo x > code").await;
    let id = task.id;
    commit(&task, "added");
    push(&task);
    let project = || app.project.clone();
    let stopped = app.scheduler.stop_project(project(), None, false);
    stopped.await.unwrap();
    app.starts_nothing_at_first(id, "stopped").await;
    app.scheduler.start_project(project()).await.unwrap();
    assert_eq!(app.starts(id, 2).await.state, TaskState::Passed);

    commit(&task, "more");
    push(&task);
    let holds = request(&app, "echo x > slow").await;
    app.until_gate_runs(holds).await;
    app.starts_nothing_at_first(id, "slot").await;
    app.let_go();
    app.end(holds).await;
    assert_eq!(app.starts(id, 3).await.state, TaskState::Passed);
}

#[tokio::test]
async fn a_rejection_while_a_push_waits_for_a_slot_keeps_the_gates_from_starting() {
    let app = app_with_origin("");
    app.at_most_one_task();
    let task = app.run("echo x > doubtful").await;
    let id = task.id;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let new = commit(&task, "added");
    push(&task);
    let holds = request(&app, "echo x > slow").await;
    app.until_gate_runs(holds).await;
    app.starts_nothing_at_first(id, "slot").await;
    let reject = Verdict::Rejected {
        reason: "wrong".to_owned(),
    };
    let decided = app
        .scheduler
        .decide(app.project.clone(), id, None, reject)
        .await;
    assert_eq!(decided.unwrap().0.state, TaskState::Failed);
    app.let_go();
    app.end(holds).await;
    let rejected = app.starts_nothing(id).await;
    assert_eq!(rejected.by_hand.unwrap().commit, new);
    assert!(app.shown(id).await.decision.is_some());
    // It does not wait for anything but the person.
    assert_eq!(app.push_waits(id).await, None);

    assert_eq!(app.takes_over(id).await.commit, Some(new));
    // What they push after that says again that the work is done.
    commit(&task, "more");
    push(&task);
    app.starts(id, 3).await;
}

/// No round comes between the push and the decision.
#[tokio::test]
async fn a_rejection_right_after_a_push_keeps_the_gates_from_starting() {
    let app = app_with_origin("");
    let task = app.run("echo x > doubtful").await;
    let id = task.id;
    let new = commit(&task, "added");
    push(&task);
    assert_eq!(app.open_store().task(id).unwrap().by_hand, None);
    app.decide(id, reject()).await.unwrap();
    let rejected = app.starts_nothing(id).await;
    assert_eq!(rejected.state, TaskState::Failed);
    assert_eq!(rejected.by_hand.unwrap().commit, new);
    commit(&task, "more");
    push(&task);
    app.starts(id, 2).await;
}

#[tokio::test]
async fn an_approval_right_after_a_push_is_refused_and_the_gates_start() {
    let app = app_with_origin("");
    let task = app.run("echo x > doubtful").await;
    let new = commit(&task, "added");
    push(&task);
    let approve = Verdict::Approved { reason: None };
    app.decide(task.id, approve).await.unwrap_err();
    assert_eq!(app.starts(task.id, 2).await.commit, Some(new));
}

/// What Nook finds once it can read the branch again may be from before the decision.
#[tokio::test]
async fn a_branch_that_cannot_be_read_keeps_no_person_from_rejecting() {
    let app = app_with_origin("");
    let task = app.run("echo x > doubtful").await;
    let id = task.id;
    let new = commit(&task, "added");
    push(&task);
    // The branch names an object that is not there.
    let refs = app.repo.path().join(".git/refs/heads");
    let branch = refs.join(&task.branch);
    fs::write(&branch, format!("{}\n", "1".repeat(40))).unwrap();
    app.decide(id, reject()).await.unwrap();
    fs::write(&branch, format!("{new}\n")).unwrap();
    let rejected = app.starts_nothing(id).await;
    assert_eq!(rejected.state, TaskState::Failed);
    assert_eq!(rejected.by_hand.unwrap().commit, new);
    commit(&task, "more");
    push(&task);
    app.starts(id, 2).await;
}

/// An approval has looked at the branch itself.
#[tokio::test]
async fn only_a_rejection_says_that_the_branch_was_not_read() {
    let app = app_with_origin("");
    let approve = Verdict::Approved { reason: None };
    for (verdict, is_branch_read, says_so) in [
        (approve.clone(), false, false),
        (approve, true, false),
        (reject(), false, true),
        (reject(), true, false),
    ] {
        let id = app.run("echo x > doubtful").await.id;
        let mut store = app.scheduler.open_store(&app.project).unwrap();
        let lock = app.nook.project_lock(&app.project);
        let (repo, about) = (app.registered().git_dir, (id, is_branch_read));
        decision::decide(&mut store, &lock, &repo, about, None, verdict).unwrap();
        let Some(Event::StateChanged(change)) = app.events(id).pop() else {
            panic!("it decides");
        };
        assert_eq!(change.branch_unread, says_so);
    }
}

fn reject() -> Verdict {
    Verdict::Rejected {
        reason: "wrong".to_owned(),
    }
}

impl App {
    pub(super) async fn decide(&self, id: TaskId, verdict: Verdict) -> Result<Task, Error> {
        let decided = { &self.scheduler }.decide(self.project.clone(), id, None, verdict);
        decided.await.map(|(task, _)| task)
    }

    /// The first round in which the task `id` cannot start, because of `why`.
    async fn starts_nothing_at_first(&self, id: TaskId, why: &str) {
        let before = self.open_store().task(id).unwrap();
        let after = self.look(id).await;
        assert_eq!((after.state, after.runs), (before.state, before.runs));
        let says = self.push_waits(id).await.unwrap();
        assert!(says.contains(why), "{says}");
    }
}

#[tokio::test]
async fn an_old_git_refuses_the_gates_after_a_push_as_after_c() {
    let bin = |app: &App| app.home.path().join("bin");
    let app = app_with_origin("");
    fs::create_dir(bin(&app)).unwrap();
    let toml = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    let path = format!("PATH = \"{}:/usr/bin:/bin\"", bin(&app).display());
    let toml = format!("{toml}[env]\n{path}\n");
    app.repo.write_nook_toml(&toml).commit("another path");
    let task = app.run("echo x > code").await;
    commit(&task, "added");
    push(&task);
    put_old_git(&bin(&app));
    app.starts_nothing_at_first(task.id, "too old").await;
}

/// The two come in any order, and exactly one run comes of them.
#[tokio::test]
async fn a_push_and_c_in_the_same_moment_start_the_gates_once() {
    let app = app_with_origin("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    let new = commit(&task, "added");
    app.look(id).await;
    push(&task);
    let ((), _) = tokio::join!(app.round(), app.take_over(id, &new));
    let passed = app.end(id).await;
    assert_eq!((passed.state, passed.runs), (TaskState::Passed, 2));
    assert_eq!(passed.commit, Some(new));
    app.starts_nothing(id).await;
}

/// The round has read the task and the refs, and something else happens before it acts.
#[tokio::test]
async fn everything_is_looked_at_again_right_before_the_gates_start() {
    let app = app_with_origin("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    let new = commit(&task, "added");
    push(&task);
    app.at_most_one_task();
    let holds = request(&app, "echo x > slow").await;
    app.until_gate_runs(holds).await;
    let read = app.look(id).await;
    app.let_go();
    app.end(holds).await;
    app.scheduler.0.push_waits.lock().unwrap().clear();

    let follow = || {
        let project = app.registered();
        app.scheduler.follow_push(&project, &read, Some(&new))
    };
    let more = commit(&task, "more");
    follow().unwrap();
    let after = app.open_store().task(id).unwrap();
    assert_eq!((after.state, after.runs), (TaskState::Passed, 1));
    // The new commit is known now, and it is not the one that waits.
    assert_eq!(after.by_hand.as_ref().unwrap().commit, more);
    assert_eq!(app.scheduler.why_push_waits(&app.project, &after), None);

    app.scheduler.0.push_waits.lock().unwrap().clear();
    app.takes_over(id).await;
    let before = app.events(id);
    follow().unwrap();
    assert_eq!(app.events(id), before, "`c` came first");
}

#[tokio::test]
async fn an_active_and_a_dropped_task_take_nothing_over_after_a_push() {
    let app = app_with_origin("");
    let id = request(&app, "echo x > slow").await;
    app.until_gate_runs(id).await;
    let task = app.open_store().task(id).unwrap();
    commit(&task, "added");
    push(&task);
    let before = app.events(id);
    app.round().await;
    assert_eq!(app.events(id), before);
    app.stop(id).await;
    app.end(id).await;
    let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
    dropped.await.unwrap();
    let before = app.events(id);
    app.round().await;
    assert_eq!(app.events(id), before);
}

#[tokio::test]
async fn an_approval_from_before_a_push_does_not_count() {
    let app = app_with_origin("");
    let task = app.run("echo x > doubtful").await;
    let id = task.id;
    let approve = Verdict::Approved { reason: None };
    let decided = app
        .scheduler
        .decide(app.project.clone(), id, None, approve)
        .await;
    assert_eq!(decided.unwrap().0.state, TaskState::Passed);
    commit(&task, "added");
    push(&task);
    let ended = app.starts(id, 2).await;
    assert_eq!(ended.state, TaskState::NeedsReview, "{}", ended.reason);
    assert_eq!(app.shown(id).await.decision, None);
}
