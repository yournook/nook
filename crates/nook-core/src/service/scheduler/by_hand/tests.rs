//! Nothing here waits for the next round: each test looks for commits itself.

use std::fs;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_protocol::event::{
    CommitsFound, Event, ProcessGroupStarted, PullRequest, StateChanged, Verdict,
};
use nook_test_support::{fakes, git};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::{Look, Round};
use crate::records::status::TaskDetails;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::repository::branch::BranchName;
use crate::repository::project::{Project, Registry};
use crate::run::by_hand::{ByHand, CommitBy, WorktreeNow, left};
use crate::service::protocol::{Request, Response};
use crate::service::scheduler::fixture::{App, DEADLINE, HOLD, asked, that_leaves, until};
use crate::service::scheduler::restarted_checks_tests::{kill, restart};
use crate::system::boot::boot_id;
use crate::system::left::group;
use crate::system::logging::logged;
use crate::system::spawn;

mod in_between;

/// The first line of the prompt of a task is what its agent runs, because Nook adds more. The gate
/// `test` fails if there is a file `broken`, and holds if there is a file `slow`. `look` asks a
/// person if there is a file `doubtful`.
fn app(settings: &str) -> App {
    let first_line = "eval \"$(printf %s \"$0\" | head -n 1)\"";
    let app = App::new(&format!(
        "[pull_request]\nauto = false\n{settings}\n\
         [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", '{first_line}', \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"test ! -e slow || {HOLD}; test ! -e broken\"\n\
         [[gate]]\nname = \"look\"\ncommand = \"test ! -e doubtful\"\non_fail = \"review\"\n"
    ));
    app.write_hold();
    fs::write(app.repo.path().join(".gitignore"), "ignored\n").unwrap();
    app.repo.commit("ignore something");
    app
}

/// The commit that a person makes in the worktree of `task` with a new `file`.
fn commit(task: &Task, file: &str) -> String {
    fs::write(task.worktree.join(file), "by hand\n").unwrap();
    commit_all(task, &format!("Add {file}"))
}

fn commit_all(task: &Task, message: &str) -> String {
    git(&task.worktree, &["add", "--all"]);
    git(&task.worktree, &["commit", "--quiet", "-m", message]);
    git(&task.worktree, &["rev-parse", "HEAD"])
}

impl App {
    /// The task `id` after a round like that of the daemon.
    async fn look(&self, id: TaskId) -> Task {
        self.round().await;
        self.open_store().task(id).unwrap()
    }

    /// What a look at the branch of the task `id` finds, which nobody records.
    async fn look_only(&self, id: TaskId) -> Look {
        let (scheduler, project) = (self.scheduler.clone(), self.registered());
        let look = move || scheduler.look_at_branch(&project, Some("main"), id);
        spawn_blocking(look).await.unwrap().unwrap()
    }

    async fn round(&self) {
        let (scheduler, project) = (self.scheduler.clone(), self.registered());
        let round = spawn_blocking(move || scheduler.look_after(&project, &Round::default()));
        round.await.unwrap();
    }

    fn round_after(&self, before: &Round) -> Round {
        self.scheduler.look_after(&self.registered(), before)
    }

    fn registered(&self) -> Project {
        let registry = Registry::load(&self.nook).unwrap();
        registry.find_by_name(&self.project).unwrap()
    }

    /// What a round finds in the branch of the task `id`.
    async fn found(&self, id: TaskId) -> ByHand {
        *self.look(id).await.by_hand.expect("something is found")
    }

    async fn shown(&self, id: TaskId) -> TaskDetails {
        let details = self.scheduler.task_details(&self.project, id);
        details.await.unwrap()
    }

    async fn worktree_now(&self, id: TaskId) -> WorktreeNow {
        self.shown(id).await.worktree_now.unwrap_or_default()
    }

    async fn take_over(&self, id: TaskId, seen: &str) -> Result<Task, String> {
        let (project, seen) = (self.project.clone(), Some(seen.to_owned()));
        let taken = self.scheduler.recheck_seen(project, id, Vec::new(), seen);
        taken.await.map_err(|error| error.to_string())
    }

    /// Takes over what the branch of the task `id` has, and lets the gates run to their end.
    async fn takes_over(&self, id: TaskId) -> Task {
        let seen = self.found(id).await.commit;
        self.take_over(id, &seen).await.unwrap();
        self.end(id).await
    }

    /// Fails to take over what the branch of the task `id` has, which changes nothing.
    async fn refuses(&self, id: TaskId) -> String {
        let seen = self.found(id).await.commit;
        let before = self.events(id);
        let why = self.take_over(id, &seen).await.unwrap_err();
        assert_eq!(self.events(id), before);
        why
    }

    fn events(&self, id: TaskId) -> Vec<Event> {
        let events = self.open_store().events(id).unwrap().into_iter();
        events.map(|recorded| recorded.event).collect()
    }

    /// Waits until the command of the gate `test` of the task `id` runs, which holds.
    async fn until_gate_runs(&self, id: TaskId) {
        let store = self.open_store();
        until("the gate runs", || {
            let is_verifying = store.task(id).unwrap().state == TaskState::Verifying;
            let last = self.events(id).pop();
            is_verifying && matches!(last, Some(Event::ProcessGroupStarted(_)))
        })
        .await;
    }
}

fn nothing() -> CommitsFound {
    CommitsFound {
        by_hand: None,
        kept: Vec::new(),
        without_base: false,
    }
}

fn agents(details: &TaskDetails) -> usize {
    details.agent_runs.len()
}

/// Each state from which commits are taken over, with what the agent does to get there. The gate
/// of the last one is stopped, as in the report.
const STATES: [(TaskState, &str); 4] = [
    (TaskState::Passed, "echo x > code"),
    (TaskState::Failed, "echo x > broken"),
    (TaskState::NeedsReview, "echo x > doubtful"),
    (TaskState::Error, "echo x > slow"),
];

/// Runs a task that ends in `state`.
async fn ended(app: &App, (state, prompt): (TaskState, &str)) -> Task {
    let task = if state == TaskState::Error {
        let mut new = app.new_task();
        new.work = crate::service::scheduler::Work::Prompt(prompt.to_owned());
        let id = app.scheduler.request(new).await.unwrap().id;
        app.until_gate_runs(id).await;
        app.stop(id).await;
        app.end(id).await
    } else {
        app.run(prompt).await
    };
    assert_eq!(task.state, state, "{}", task.reason);
    task
}

#[tokio::test]
async fn commits_of_a_person_are_taken_over_in_each_state_and_no_agent_starts() {
    for with_pull_request in [false, true] {
        let app = app("");
        for from in STATES {
            let task = ended(&app, from).await;
            let id = task.id;
            if with_pull_request {
                let open = PullRequest {
                    number: 1,
                    url: "https://github.com/o/r/pull/1".to_owned(),
                    title: "Add it".to_owned(),
                    commit: "c0ffee".to_owned(),
                };
                let mut store = app.open_store();
                store.record_pull_request(id, open).unwrap();
            }
            for file in ["broken", "slow", "doubtful"] {
                let _ = fs::remove_file(task.worktree.join(file));
            }
            let first = commit(&task, "first");
            let second = commit(&task, "second");

            // A commit alone changes nothing but what is said about the task.
            let seen = app.look(id).await;
            assert_eq!((seen.state, seen.runs), (from.0, 1));
            let found = seen.by_hand.unwrap();
            assert_eq!(found.describe(), "2 commits by you");
            assert_eq!(found.commit, second);
            let hashes = found.commits.iter().map(|commit| &commit.line.hash);
            assert_eq!(hashes.collect::<Vec<_>>(), [&first, &second]);
            assert!(!found.needs_a_yes());

            app.take_over(id, &second).await.unwrap();
            let taken = app.end(id).await;
            assert_eq!(taken.state, TaskState::Passed, "{}", taken.reason);
            assert_eq!(taken.commit.as_ref(), Some(&second));
            assert_eq!(app.look(id).await.by_hand, None);
            let details = app.shown(id).await;
            assert_eq!((details.runs, agents(&details)), (2, 1));
            assert_eq!(details.commits_by_hand, found.commits);
            let files = details.diff.unwrap().files;
            assert!(files.iter().any(|file| file.path == "second"));
            let of_the_run = details.checks.iter().filter(|check| check.run == 2);
            let mut checked = of_the_run.map(|check| &check.result.commit);
            assert!(checked.all(|commit| *commit == second));
        }
    }
}

#[tokio::test]
async fn a_gate_that_fails_on_the_new_commit_fails_the_task_until_a_person_corrects_that() {
    let app = app("[retry]\nmax = 2\nwait = \"1h\"\non = [\"check\"]\n");
    let task = app.run("echo x > code").await;
    commit(&task, "broken");
    let failed = app.takes_over(task.id).await;
    assert_eq!(failed.state, TaskState::Failed, "{}", failed.reason);
    // No agent works on what the person is about to correct.
    assert_eq!(failed.planned_start(), None);
    assert!(failed.needs_person());

    fs::remove_file(task.worktree.join("broken")).unwrap();
    commit_all(&task, "Correct it");
    let passed = app.takes_over(task.id).await;
    assert_eq!(passed.state, TaskState::Passed, "{}", passed.reason);
    assert_eq!(app.shown(task.id).await.commits_by_hand.len(), 2);
}

#[tokio::test]
async fn what_is_not_committed_starts_nothing_and_what_is_ignored_does_not_count() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    fs::write(task.worktree.join("code"), "changed\n").unwrap();
    fs::write(task.worktree.join("ignored"), "").unwrap();
    // Without a commit, there is nothing to take over, but the details say it.
    assert_eq!(app.look(id).await.by_hand, None);
    assert_eq!(app.worktree_now(id).await.uncommitted, ["code"]);

    commit(&task, "added");
    fs::write(task.worktree.join("code"), "changed again\n").unwrap();
    fs::write(task.worktree.join("new"), "").unwrap();
    let why = app.refuses(id).await;
    assert!(why.contains(" M code") && why.contains("?? new"), "{why}");
    let now = app.worktree_now(id).await;
    assert_eq!(now.uncommitted, ["code", "new"]);
    assert_eq!((now.in_the_way, now.not_known), (None, None));
    assert!(task.worktree.join("new").exists());

    commit_all(&task, "Add the rest");
    assert_eq!(app.shown(id).await.worktree_now, None);
    assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
}

/// `nook task log` prints neither, and Git needs a while for a large worktree.
#[tokio::test]
async fn nobody_looks_at_the_worktree_for_a_client_that_wants_only_what_is_recorded() {
    let app = app("");
    let task = app.run("echo x > code").await;
    commit(&task, "added");
    fs::write(task.worktree.join("new"), "").unwrap();
    let before = app.events(task.id);
    let show = async |only_recorded| {
        let request = Request::ShowTask {
            project: app.project.clone(),
            task: task.id,
            only_recorded,
        };
        match asked(&app.scheduler, request).await {
            Response::TaskDetails(details) => *details,
            other => panic!("{other:?}"),
        }
    };

    let recorded = show(true).await;
    assert_eq!((recorded.worktree_now, recorded.task.by_hand), (None, None));
    assert_eq!(recorded.commit, task.commit);
    assert_eq!(app.events(task.id), before);

    let looked = show(false).await;
    assert_eq!(looked.worktree_now.unwrap().uncommitted, ["new"]);
    assert_eq!(looked.task.by_hand.unwrap().count, 1);
}

#[tokio::test]
async fn a_file_that_nook_copied_into_the_worktree_is_not_a_change_of_a_person() {
    let app = app("[worktree]\ncopy = [\".env\"]\n");
    fs::write(app.repo.path().join(".env"), "KEY=1\n").unwrap();
    let task = app.run("echo x > code").await;
    let status = git(&task.worktree, &["status", "--porcelain"]);
    assert_eq!(status, "?? .env");
    assert_eq!(app.shown(task.id).await.worktree_now, None);

    fs::write(task.worktree.join("new"), "").unwrap();
    assert_eq!(app.worktree_now(task.id).await.uncommitted, ["new"]);
    git(&task.worktree, &["add", "new"]);
    git(&task.worktree, &["commit", "--quiet", "-m", "Add new"]);
    assert_eq!(app.takes_over(task.id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn a_branch_that_was_moved_back_or_rewritten_is_said_and_names_what_goes() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    let recorded = task.commit.clone().unwrap();
    git(&task.worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    let found = app.found(id).await;
    assert_eq!(found.describe(), "the branch was moved back");
    let lost: Vec<_> = found.lost.iter().map(|commit| &commit.hash).collect();
    assert_eq!(lost, [&recorded]);
    assert!(found.commits.is_empty() && found.needs_a_yes());

    let new = commit(&task, "other");
    let found = app.found(id).await;
    assert_eq!(found.describe(), "the branch was rewritten");
    assert_eq!(found.lost[0].hash, recorded);
    assert!(found.needs_a_yes());
    let taken = app.takes_over(id).await;
    assert_eq!((taken.state, taken.commit), (TaskState::Passed, Some(new)));
    let files = app.shown(id).await.diff.unwrap().files;
    let files: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(files, ["other"]);
}

#[tokio::test]
async fn another_branch_or_a_merge_is_in_the_way() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    commit(&task, "added");
    let git = |args: &[&str]| git(&task.worktree, args);

    git(&["checkout", "--quiet", "-b", "other"]);
    let another = "the worktree is on refs/heads/other, not on the task's branch";
    let why = app.refuses(id).await;
    assert!(why.contains(another), "{why}");
    let now = app.worktree_now(id).await.in_the_way.unwrap();
    assert!(now.contains(another), "{now}");

    git(&["checkout", "--quiet", "--detach"]);
    let why = app.refuses(id).await;
    assert!(why.contains("the worktree is on a detached HEAD"), "{why}");

    git(&["checkout", "--quiet", &task.branch]);
    git(&["branch", "side", "main"]);
    git(&[
        "merge",
        "--quiet",
        "--no-commit",
        "--no-ff",
        "-s",
        "ours",
        "side",
    ]);
    // The branch had everything of that already, so there is no merge to finish yet.
    app.repo.write("on-main", "x").commit("go on");
    git(&["merge", "--quiet", "--no-commit", "--no-ff", "main"]);
    let merges = "a merge is not finished in the worktree";
    assert_eq!(app.refuses(id).await, merges);
    assert_eq!(app.worktree_now(id).await.in_the_way.unwrap(), merges);

    git(&["merge", "--abort"]);
    assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn a_commit_of_the_agent_is_not_called_the_work_of_a_person() {
    let app = app("");
    let own = "echo x > code; git add code; git commit -q -m own";
    let task = app.run(&format!("{own}; exit 7")).await;
    let id = task.id;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let found = app.found(id).await;
    assert_eq!(found.describe(), "1 commit by the agent");
    assert_eq!(found.commits[0].by, CommitBy::Agent);
    assert!(found.needs_a_yes() && !found.after_run);

    // Both are there, so nobody is named for all of them.
    commit(&task, "added");
    let found = app.found(id).await;
    assert_eq!(found.describe(), "2 newer commits");
    let by: Vec<_> = found.commits.iter().map(|commit| commit.by).collect();
    assert_eq!(by, [CommitBy::Agent, CommitBy::Person]);
    assert!(found.after_run);
    assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
    let by_hand = app.shown(id).await.commits_by_hand;
    assert_eq!(by_hand, found.commits[1..]);
}

#[tokio::test]
async fn nook_cannot_tell_whose_a_commit_is_if_something_of_the_run_still_ran() {
    let (app, task, _process) = that_leaves("").await;
    commit(&task, "added");
    let found = app.found(task.id).await;
    assert_eq!(found.describe(), "1 newer commit");
    assert_eq!(found.commits[0].by, CommitBy::Unknown);
    assert!(found.needs_a_yes() && found.after_run);
}

#[tokio::test]
async fn what_an_earlier_run_left_matters_only_as_long_as_it_runs() {
    for has_ended in [false, true] {
        let (app, task, process) = that_leaves("").await;
        let id = task.id;
        commit(&task, "added");
        if has_ended {
            kill_process(process, Signal::KILL).unwrap();
            until("it has ended", || test_kill_process(process).is_err()).await;
        }
        assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
        commit(&task, "more");
        let says = if has_ended {
            "1 commit by you"
        } else {
            "1 newer commit"
        };
        assert_eq!(app.found(id).await.describe(), says);
    }
}

#[tokio::test]
async fn nook_cannot_tell_whose_a_commit_is_if_the_last_step_still_runs() {
    let app = app("");
    let task = app.run("echo x > code").await;
    // It ends with this test, also if that panics, because its input does.
    let mut step = Command::new("cat");
    step.stdin(Stdio::piped()).process_group(0);
    let mut step = spawn::spawn_blocking(&mut step).unwrap();
    let mut store = app.open_store();
    let begins = StateChanged::new(task.state, Trigger::Talk, "again".to_owned());
    store.change_state(task.id, begins.unwrap()).unwrap();
    let started = ProcessGroupStarted {
        pgid: step.id(),
        boot_id: boot_id().unwrap(),
        leader_started: group::started(step.id()).await,
        mark: None,
    };
    store.record_process_group(task.id, started).unwrap();
    let fails = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "no".to_owned());
    store.change_state(task.id, fails.unwrap()).unwrap();
    let repo = app.repo.path().join(".git");
    app.scheduler
        .note_where_it_left(&app.project, &repo, task.id)
        .await;
    commit(&task, "added");
    assert_eq!(app.found(task.id).await.describe(), "1 newer commit");
    drop(step.stdin.take());
    step.wait().unwrap();
}

/// The agent of a conversation leads a session, in which a group of its own can go on after it.
#[tokio::test]
async fn the_branch_is_quiet_once_nothing_of_the_last_step_runs() {
    let app = app("");
    let id = app.run("echo x > code").await.id;
    let mut store = app.open_store();
    let repo = app.repo.path().join(".git");
    for (first, had_terminal) in [("", false), ("", true), ("setsid fork group", true)] {
        for runs in [true, false] {
            let file = app.home.path().join("pid");
            let mut leader = Command::new(fakes());
            leader.args(["stay", &std::process::id().to_string()]);
            leader.args(first.split_whitespace()).arg("pid").arg(&file);
            if first.is_empty() {
                leader.process_group(0);
            }
            let mut leader = spawn::spawn_blocking(&mut leader).unwrap();
            let written = || fs::read_to_string(&file).ok()?.parse().ok();
            until("it stays", || written().is_some()).await;
            let process = Pid::from_raw(written().unwrap()).unwrap();
            fs::remove_file(&file).unwrap();
            if !runs {
                kill_process(process, Signal::KILL).unwrap();
            }
            if !runs || !first.is_empty() {
                leader.wait().unwrap();
            }
            if !runs {
                until("it has ended", || test_kill_process(process).is_err()).await;
            }

            let state = store.task(id).unwrap().state;
            let begins = StateChanged::new(state, Trigger::Talk, "again".to_owned());
            store.change_state(id, begins.unwrap()).unwrap();
            let started = ProcessGroupStarted {
                pgid: leader.id(),
                boot_id: boot_id().unwrap(),
                leader_started: group::started(leader.id()).await,
                mark: None,
            };
            store.record_process_group(id, started).unwrap();
            let looks = left::look_within(DEADLINE, &store, &repo, id, had_terminal);
            looks.record(&mut store).await;
            let fails =
                StateChanged::new(TaskState::Running, Trigger::AgentFailed, "no".to_owned());
            store.change_state(id, fails.unwrap()).unwrap();

            let left = store.history(id).unwrap().left.unwrap();
            assert_eq!(left.is_quiet, !runs, "{first:?}, {had_terminal}");
            if runs {
                kill_process(process, Signal::KILL).unwrap();
            }
            leader.wait().unwrap();
        }
    }
}

#[tokio::test]
async fn nook_cannot_tell_whose_a_commit_is_if_the_daemon_was_killed_at_the_end_of_the_run() {
    let mut app = app("");
    let id = request(&app, "echo x > slow").await;
    app.until_gate_runs(id).await;
    kill(&app).await;
    // The next daemon cannot run the gates again without the worktree.
    let task = app.open_store().task(id).unwrap();
    let aside = app.home.path().join("aside");
    fs::rename(&task.worktree, &aside).unwrap();
    restart(&mut app).await;
    fs::rename(&aside, &task.worktree).unwrap();
    let task = app.open_store().task(id).unwrap();
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    commit(&task, "added");
    assert_eq!(app.found(id).await.describe(), "1 newer commit");
}

#[tokio::test]
async fn a_run_that_did_nothing_does_not_hide_that_a_person_works_on_the_task() {
    let app = app("");
    let task = app.run("exit 7").await;
    commit(&task, "added");
    // The run ended before an agent or a gate began.
    let repo = app.repo.path().join(".git");
    let noted = app
        .scheduler
        .note_where_it_left(&app.project, &repo, task.id);
    noted.await;
    let found = app.found(task.id).await;
    assert_eq!(found.describe(), "1 commit by you");
    assert!(found.after_run);
}

#[tokio::test]
async fn what_a_person_commits_or_undoes_while_a_retry_waits_is_known_later() {
    let app = app("");
    let toml = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    let toml = format!("max_parallel = 1\n{toml}");
    app.repo.write_nook_toml(&toml).commit("one slot");
    let committed = app.run("exit 7").await;
    let undone = app.run("exit 7").await;
    let start = git(&undone.worktree, &["rev-parse", "HEAD"]);
    commit(&undone, "added");
    let holds = request(&app, "echo x > slow").await;
    app.until_gate_runs(holds).await;
    for task in [&committed, &undone] {
        let retried = app
            .scheduler
            .retry(app.project.clone(), task.id, None, None);
        assert_eq!(retried.await.unwrap().state, TaskState::Queued);
    }
    let new = commit(&committed, "added");
    git(&undone.worktree, &["reset", "--quiet", "--hard", &start]);
    app.let_go();
    app.end(holds).await;
    app.end(committed.id).await;
    app.end(undone.id).await;

    let by_hand = app.shown(committed.id).await.commits_by_hand;
    let by_hand: Vec<_> = by_hand.iter().map(|it| (&*it.line.hash, it.by)).collect();
    assert_eq!(by_hand, [(&*new, CommitBy::Person)]);
    let found = app.found(committed.id).await;
    assert_eq!(found.describe(), "1 commit by you");
    let nothing = app.shown(undone.id).await;
    assert_eq!(
        (nothing.commits_by_hand, nothing.task.by_hand),
        (Vec::new(), None)
    );
}

#[tokio::test]
async fn no_gate_runs_in_a_worktree_that_was_never_set_up() {
    let app = app("[worktree]\nsetup = \"test -e added\"\n");
    let task = app.run("echo x > code").await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    commit(&task, "added");
    let why = app.refuses(task.id).await;
    assert!(why.contains("was never ready"), "{why}");
    // As it says, a retry goes on with them.
    let retried = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    retried.await.unwrap();
    let ended = app.end(task.id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
}

#[tokio::test]
async fn a_repository_inside_of_the_worktree_is_not_taken_over() {
    let app = app("");
    let task = app.run("echo x > doubtful").await;
    let approve = Verdict::Approved { reason: None };
    let decided = app
        .scheduler
        .decide(app.project.clone(), task.id, None, approve);
    assert_eq!(decided.await.unwrap().0.state, TaskState::Passed);
    commit_repository(&task);
    // Nothing is recorded, so the approval still counts.
    let why = app.refuses(task.id).await;
    assert!(why.contains(IS_A_REPOSITORY), "{why}");
    let details = app.shown(task.id).await;
    assert_eq!((details.task.state, details.runs), (TaskState::Passed, 1));
    assert!(details.decision.is_some());
}

const IS_A_REPOSITORY: &str = "vendor is a git repository of its own";

/// The commit of a person with a repository in the worktree of `task`.
fn commit_repository(task: &Task) {
    let inner = task.worktree.join("vendor");
    fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "--quiet"]);
    let empty = ["commit", "--quiet", "--allow-empty", "-m", "start"];
    git(&inner, &empty);
    commit_all(task, "Add vendor");
}

/// Nobody looked before the run began.
#[tokio::test]
async fn a_run_does_not_take_a_repository_over_either() {
    let (mut app, task) = killed_when_taking_over(commit_repository).await;
    restart(&mut app).await;
    let ended = app.end(task.id).await;
    assert_eq!(ended.state, TaskState::Error);
    assert!(ended.reason.contains(IS_A_REPOSITORY), "{}", ended.reason);
}

/// The agent committed before that, and nothing says so. The person did not work on the task.
#[tokio::test]
async fn a_killed_daemon_does_not_cost_the_retry_until_somebody_commits() {
    let mut app = app("[retry]\nmax = 2\nwait = \"1h\"\non = [\"agent\"]\n");
    let own = format!("echo x > code; git add code; git commit -q -m own; {HOLD}");
    let id = request(&app, &own).await;
    let store = app.open_store();
    let started = |id| store.history(id).unwrap().base_commit;
    until("the agent has committed", || {
        let task = store.task(id).unwrap();
        started(id).is_some_and(|start| git(&task.worktree, &["rev-parse", "HEAD"]) != start)
    })
    .await;
    kill(&app).await;
    restart(&mut app).await;

    let ended = app.look(id).await;
    assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
    let found = ended.by_hand.as_ref().unwrap();
    assert_eq!(found.describe(), "1 newer commit");
    assert!(ended.planned_start().is_some());
    commit(&ended, "added");
    let after = app.look(id).await;
    assert_eq!(after.by_hand.as_ref().unwrap().count, 2);
    assert_eq!(after.planned_start(), None);
}

#[tokio::test]
async fn a_look_that_was_slower_than_another_one_does_not_replace_what_that_found() {
    let app = app("");
    let task = app.run("echo x > code").await;
    commit(&task, "first");
    let mut look = app.look_only(task.id).await;
    let older = look.found.clone().unwrap().by_hand;
    commit(&task, "second");
    let now = app.look(task.id).await;
    let mut store = app.open_store();
    let another_run = Task {
        state_event: now.state_event + 1,
        ..now.clone()
    };
    for before in [task, another_run] {
        look.task = before;
        look.record(&mut store).unwrap();
        assert_eq!(store.task(now.id).unwrap(), now);
        // Neither does it hide that from a request.
        assert_eq!(look.show_in(now.clone()), now);
        assert_eq!(look.events(&now), []);
    }
    look.task = now.clone();
    assert_eq!(look.show_in(now.clone()).by_hand, older);
    assert_eq!(look.events(&now).len(), 1);
    look.record(&mut store).unwrap();
    assert_eq!(store.task(now.id).unwrap().by_hand, older);
}

/// The daemon was killed before it recorded where the last step of the run left the branch.
fn lose_where_it_left(app: &App, task: &Task) {
    let begins = StateChanged::new(task.state, Trigger::Recheck, "again".to_owned());
    let mut store = app.open_store();
    store.change_state(task.id, begins.unwrap()).unwrap();
    let step = ProcessGroupStarted {
        pgid: 1,
        boot_id: "another boot".to_owned(),
        leader_started: None,
        mark: None,
    };
    store.record_process_group(task.id, step).unwrap();
    let fails = Trigger::CheckNotStarted;
    let fails = StateChanged::new(TaskState::Verifying, fails, "no".to_owned());
    store.change_state(task.id, fails.unwrap()).unwrap();
}

#[tokio::test]
async fn the_end_of_a_run_records_where_the_branch_is_if_no_step_did() {
    let app = app("");
    let task = app.run("echo x > code").await;
    lose_where_it_left(&app, &task);
    let before = app.events(task.id).len();
    let repo = app.repo.path().join(".git");
    for _ in 0..2 {
        let noted = app
            .scheduler
            .note_where_it_left(&app.project, &repo, task.id);
        noted.await;
        let new = app.events(task.id).split_off(before);
        // Once, because the second time it is known.
        assert!(matches!(&new[..], [Event::BranchLeft(_)]), "{new:?}");
    }
}

/// A request that is refused changes nothing, see `next_start/tests/refused.rs`.
#[tokio::test]
async fn what_a_request_of_a_person_finds_in_the_branch_is_recorded_right_before_its_run() {
    let app = app("");
    let project = || app.project.clone();
    for (is_retry, has_commit) in [(false, false), (false, true), (true, false), (true, true)] {
        let task = app.run("echo x >> code").await;
        let id = task.id;
        lose_where_it_left(&app, &task);
        let seen = has_commit.then(|| commit(&task, "added"));
        let before = app.events(id).len();
        if is_retry {
            let retried = app.scheduler.retry(project(), id, None, None);
            retried.await.unwrap();
        } else {
            let checked = app
                .scheduler
                .recheck_seen(project(), id, Vec::new(), seen.clone());
            checked.await.unwrap();
        }
        app.end(id).await;
        let new = app.events(id).split_off(before);
        let left = |event: &Event| matches!(event, Event::BranchLeft(left) if !left.is_quiet);
        let found =
            |event: &Event| matches!(event, Event::CommitsFound(found) if found.by_hand.is_some());
        assert!(left(&new[0]), "{new:?}");
        assert_eq!(found(&new[1]), has_commit, "{new:?}");
        let state = new
            .iter()
            .position(|it| matches!(it, Event::StateChanged(_)));
        // What is taken over is one more event.
        let is_taken_over = has_commit && !is_retry;
        let expected = 1 + usize::from(has_commit) + usize::from(is_taken_over);
        assert_eq!(state, Some(expected), "{new:?}");
        let listed = app.shown(id).await.commits_by_hand;
        assert_eq!(listed.len(), usize::from(has_commit));
    }
}

async fn request(app: &App, prompt: &str) -> TaskId {
    let mut new = app.new_task();
    new.work = crate::service::scheduler::Work::Prompt(prompt.to_owned());
    app.scheduler.request(new).await.unwrap().id
}

#[tokio::test]
async fn a_commit_during_the_last_gate_keeps_the_task_from_passing_with_the_older_one() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    let slow = commit(&task, "slow");
    // Only `test` runs, and it is the last gate.
    let toml = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    let (one_gate, _) = toml.split_once("[[gate]]\nname = \"look\"").unwrap();
    app.repo.write_nook_toml(one_gate).commit("one gate");
    app.take_over(id, &slow).await.unwrap();
    app.until_gate_runs(id).await;
    commit(&task, "again");
    app.let_go();
    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
    let why = "no gate failed, but the branch \"nook/1\" of task 1 points to";
    assert!(ended.reason.starts_with(why), "{}", ended.reason);
    let details = app.shown(id).await;
    assert_eq!(details.commit, Some(slow.clone()));
    let last = details.checks.last().unwrap();
    assert_eq!(last.result.commit, slow, "the result is of the older one");
    // Whoever did that while the gates ran is not known.
    let found = app.found(id).await;
    assert_eq!(found.describe(), "1 newer commit");
    assert!(found.after_run);
    assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn nook_looks_for_commits_again_and_again() {
    let app = app("");
    let looks = app.scheduler.clone();
    let looks = tokio::spawn(looks.look_for_commits(Duration::from_millis(50)));
    for number in 1..3 {
        let task = app.run("echo x > code").await;
        commit(&task, "added");
        until(&format!("commit {number} is found"), || {
            let task = app.open_store().task(task.id).unwrap();
            task.by_hand.is_some_and(|found| found.count == 1)
        })
        .await;
    }
    looks.abort();
}

#[tokio::test]
async fn a_branch_that_cannot_be_read_is_not_known_and_spoils_no_other_task() {
    let app = app("");
    let first = app.run("echo x > code").await;
    let second = app.run("echo y > code").await;
    commit(&first, "added");
    let found = app.found(first.id).await;
    commit(&second, "added");
    // The branch names an object that is not there.
    let name = app.repo.path().join(".git/refs/heads").join(&first.branch);
    let good = fs::read_to_string(&name).unwrap();
    fs::write(&name, format!("{}\n", "1".repeat(40))).unwrap();

    let what = "could not look for new commits of task 1 of project app";
    let (round, log) = logged(|| app.round_after(&Round::default()));
    assert_eq!(log.matches(what).count(), 1, "{log}");
    let (_, log) = logged(|| app.round_after(&round));
    assert!(!log.contains(what), "only the first round says it: {log}");
    let store = app.open_store();
    assert_eq!(store.task(first.id).unwrap().by_hand, Some(found.into()));
    let of_second = store.task(second.id).unwrap().by_hand.unwrap();
    assert_eq!(of_second.describe(), "1 commit by you");
    let not_known = app.worktree_now(first.id).await.not_known.unwrap();
    assert!(not_known.contains("nook/1"), "{not_known}");

    fs::write(&name, good).unwrap();
    assert_eq!(app.takes_over(first.id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn settings_that_cannot_be_read_hide_nothing_but_who_made_a_commit() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let other = app.run("echo x > code").await;
    lose_where_it_left(&app, &other);
    let good = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    app.repo.write_nook_toml("no = 'project\n").commit("a typo");
    commit(&task, "added");
    fs::write(task.worktree.join("new"), "").unwrap();

    let (round, log) = logged(|| {
        let round = app.round_after(&Round::default());
        app.round_after(&round)
    });
    let what = "could not look for new commits of the base branch of project app";
    assert_eq!(log.matches(what).count(), 1, "{log}");
    assert_eq!(log.matches("could not look").count(), 1, "{log}");
    let store = app.open_store();
    let found = store.task(task.id).unwrap().by_hand.unwrap();
    assert_eq!(found.describe(), "1 newer commit");
    assert!(store.history(other.id).unwrap().left.is_some());
    let now = app.worktree_now(task.id).await;
    assert_eq!((now.uncommitted, now.not_known), (vec!["new".into()], None));

    // The branch does not have to move for the next round to know more.
    app.repo.write_nook_toml(&good).commit("correct it");
    let round = app.round_after(&round);
    let found = store.task(task.id).unwrap().by_hand.unwrap();
    assert_eq!(found.describe(), "1 commit by you");
    assert!(round.seen.contains_key(&task.id));
}

#[tokio::test]
async fn a_commit_of_a_person_that_the_agent_dropped_is_not_listed() {
    let app = app("");
    let drops = "git reset -q --hard HEAD~1 && rm -f broken";
    let script = format!("test -e added && {drops} || touch broken; echo x >> code");
    let task = app.run(&script).await;
    commit(&task, "added");
    let retried = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    retried.await.unwrap();
    let ended = app.end(task.id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    assert!(!task.worktree.join("added").exists());
    assert_eq!(
        app.open_store().history(task.id).unwrap().commits_by_hand,
        []
    );
    assert_eq!(app.shown(task.id).await.commits_by_hand, []);
}

/// Its run recorded no commit, and nobody looked before the commit was gone.
#[tokio::test]
async fn a_commit_that_is_gone_after_a_run_without_a_result_is_not_listed() {
    let app = app("");
    let task = app.run("exit 7").await;
    commit(&task, "added");
    let retried = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    retried.await.unwrap();
    let ended = app.end(task.id).await;
    assert_eq!((ended.state, ended.by_hand), (TaskState::Error, None));
    app.until_over(task.id).await;
    let listed = || app.open_store().history(task.id).unwrap().commits_by_hand;
    assert_eq!(listed().len(), 1);
    git(&task.worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    app.round().await;
    assert_eq!(listed(), []);
}

#[tokio::test]
async fn an_earlier_approval_or_rejection_does_not_count_for_the_new_commit() {
    let approved = Verdict::Approved { reason: None };
    let rejected = Verdict::Rejected {
        reason: "wrong".to_owned(),
    };
    for (verdict, state) in [(approved, TaskState::Passed), (rejected, TaskState::Failed)] {
        let app = app("");
        let task = app.run("echo x > doubtful").await;
        let id = task.id;
        let decided = app
            .scheduler
            .decide(app.project.clone(), id, None, verdict)
            .await;
        assert_eq!(decided.unwrap().0.state, state);
        assert!(app.shown(id).await.decision.is_some());
        commit(&task, "added");
        let taken = app.takes_over(id).await;
        assert_eq!(taken.state, TaskState::NeedsReview, "{}", taken.reason);
        let details = app.shown(id).await;
        assert_eq!(details.decision, None);
        assert_ne!(details.signals, []);
    }
}

#[tokio::test]
async fn a_later_task_learns_of_the_commit() {
    let app = app("");
    let first = app.run("echo x > code").await;
    let mut new = app.new_task();
    new.after = vec![first.id];
    new.work = crate::service::scheduler::Work::Prompt("echo y > later".to_owned());
    let later = app.scheduler.request(new).await.unwrap().id;
    let later = app.end(later).await;
    assert!(!later.is_behind());
    let new = commit(&first, "added");
    assert_eq!(app.takes_over(first.id).await.state, TaskState::Passed);
    let told = app.open_store().task(later.id).unwrap();
    assert!(told.is_behind());
    let earlier = &told.earlier[0];
    assert_eq!((&earlier.had, &earlier.now), (&first.commit, &Some(new)));
}

#[tokio::test]
async fn a_task_that_cannot_run_now_keeps_the_commits_for_later() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    let new = commit(&task, "added");
    let project = app.project.clone();
    app.scheduler
        .stop_project(project.clone(), None, false)
        .await
        .unwrap();
    let why = app.refuses(id).await;
    assert!(why.contains("stopped"), "{why}");
    app.scheduler.start_project(project).await.unwrap();
    let found = app.open_store().task(id).unwrap().by_hand.unwrap();
    assert_eq!(found.commit, new);
    assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
}

/// The daemon was killed right after it recorded that the run takes over what a person `commits`.
async fn killed_when_taking_over(commits: impl Fn(&Task)) -> (App, Task) {
    let app = app("");
    let task = app.run("echo x > code").await;
    commits(&task);
    let found = app.found(task.id).await;
    kill(&app).await;
    let mut store = app.open_store();
    let taken = Event::CommitsTaken(Box::new(found));
    store.record_if(task.id, vec![taken], |_| true).unwrap();
    let reason = "the gates run on the commits".to_owned();
    let change = StateChanged::new(TaskState::Passed, Trigger::Recheck, reason).unwrap();
    store.change_state(task.id, change).unwrap();
    (app, task)
}

#[tokio::test]
async fn the_next_daemon_goes_on_with_the_commits_that_a_run_takes_over() {
    let (mut app, task) = killed_when_taking_over(|task| drop(commit(task, "added"))).await;
    restart(&mut app).await;
    let ended = app.end(task.id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    let details = app.shown(task.id).await;
    assert_eq!(details.runs, 2);
    assert_eq!(details.commits_by_hand.len(), 1);
    let head = git(&task.worktree, &["rev-parse", "HEAD"]);
    assert_eq!(details.commit, Some(head));
    assert_eq!(app.look(task.id).await.by_hand, None);
}

#[tokio::test]
async fn everything_is_looked_at_again_right_before_the_gates_start() {
    let (mut app, task) = killed_when_taking_over(|task| drop(commit(task, "added"))).await;
    let id = task.id;
    fs::write(task.worktree.join("later"), "").unwrap();
    restart(&mut app).await;
    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Error);
    let why = &ended.reason;
    assert!(
        why.starts_with("could not take over the commits: "),
        "{why}"
    );
    assert!(why.contains("?? later"), "{why}");
    // Nothing is lost, and it is still known who made the commit.
    assert_eq!(app.found(id).await.describe(), "1 commit by you");
    let ran = app.shown(id).await.checks;
    assert!(ran.iter().all(|check| check.run == 1), "no gate ran");
    commit_all(&task, "Add the rest");
    assert_eq!(app.takes_over(id).await.state, TaskState::Passed);
}

#[tokio::test]
async fn an_active_and_a_closed_task_have_nothing_to_take_over() {
    let app = app("");
    let id = request(&app, "echo x > slow").await;
    app.until_gate_runs(id).await;
    let task = app.open_store().task(id).unwrap();
    commit(&task, "added");
    fs::write(task.worktree.join("not-committed"), "").unwrap();
    assert_eq!(app.look(id).await.by_hand, None);
    assert_eq!(app.shown(id).await.worktree_now, None);
    let why = app.take_over(id, "c0ffee").await.unwrap_err();
    assert!(why.contains("is verifying"), "{why}");
    // As when the daemon ends while a gate runs.
    let before = app.events(id);
    let repo = app.repo.path().join(".git");
    let noted = app.scheduler.note_where_it_left(&app.project, &repo, id);
    noted.await;
    assert_eq!(app.events(id), before);
    app.stop(id).await;
    app.end(id).await;

    let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
    dropped.await.unwrap();
    let before = app.events(id);
    app.round().await;
    app.shown(id).await;
    assert_eq!(app.events(id), before);
    let why = app.take_over(id, "c0ffee").await.unwrap_err();
    assert!(why.contains("is dropped"), "{why}");

    // Nothing is read for it either, so a repository that is broken says nothing.
    fs::remove_file(app.repo.path().join(".git/HEAD")).unwrap();
    let (_, log) = logged(|| app.round_after(&Round::default()));
    assert!(!log.contains("could not look"), "{log}");
}

#[tokio::test]
async fn a_planned_retry_gives_way_to_the_commits_of_a_person_and_not_to_those_of_the_agent() {
    let retry = "[retry]\nmax = 2\nwait = \"1h\"\non = [\"check\", \"agent\"]\n";
    let app = app(retry);
    let own = "echo x > code; git add code; git commit -q -m own; exit 7";
    for (prompt, starts) in [("echo x > broken", false), (own, true)] {
        let task = app.run(prompt).await;
        let id = task.id;
        let planned = task.planned_start().expect("a retry is planned");
        if !starts {
            commit(&task, "added");
        }
        // Nobody has looked since.
        let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
        spawn_blocking(move || scheduler.start_planned(&project, id, planned, planned.at))
            .await
            .unwrap();
        let after = app.open_store().task(id).unwrap();
        assert_eq!(after.runs, if starts { 2 } else { 1 }, "{after:?}");
        if starts {
            app.end(id).await;
            continue;
        }
        assert_eq!(
            after.by_hand.as_ref().unwrap().describe(),
            "1 commit by you"
        );
        assert_eq!(
            (after.planned_start(), after.start_failed.clone()),
            (None, None)
        );
        assert!(after.needs_person());
    }
}

#[tokio::test]
async fn nook_starts_nothing_by_itself_if_it_cannot_tell_whether_there_are_commits() {
    let app = app("[retry]\nmax = 2\nwait = \"1h\"\n");
    let task = app.run("echo x > broken").await;
    let planned = task.planned_start().expect("a retry is planned");
    // Git cannot say what is between the branch and a commit that is not there anymore.
    git(&task.worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    let recorded = task.commit.clone().unwrap();
    let (dir, file) = recorded.split_at(2);
    let objects = app.repo.path().join(".git/objects");
    fs::remove_file(objects.join(dir).join(file)).unwrap();

    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    let starts = move || scheduler.start_planned(&project, task.id, planned, planned.at);
    spawn_blocking(starts).await.unwrap();
    let after = app.open_store().task(task.id).unwrap();
    assert_eq!((after.runs, after.state), (1, TaskState::Failed));
    assert!(after.start_failed.is_some());

    // A person who asks for the agent gets it.
    let retried = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    assert_eq!(retried.await.unwrap().runs, 2);
}

#[tokio::test]
async fn an_agent_that_a_person_starts_goes_on_with_their_commits() {
    let app = app("");
    let task = app
        .run("echo x >> code; test -e added && rm -f broken || touch broken")
        .await;
    let id = task.id;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    let new = commit(&task, "added");
    let retried = app.scheduler.retry(app.project.clone(), id, None, None);
    retried.await.unwrap();
    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Passed, "{}", ended.reason);
    let by_hand = app.shown(id).await.commits_by_hand;
    assert_eq!(by_hand.len(), 1);
    assert_eq!(
        (&by_hand[0].line.hash, by_hand[0].by),
        (&new, CommitBy::Person)
    );
    git(
        &task.worktree,
        &["merge-base", "--is-ancestor", &new, "HEAD"],
    );
}

#[tokio::test]
async fn only_what_the_person_saw_is_taken_over() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let id = task.id;
    let recheck = async |more_time, seen| {
        let project = app.project.clone();
        let asked = app.scheduler.recheck_seen(project, id, more_time, seen);
        asked.await.unwrap_err().to_string()
    };
    let recorded = task.commit.clone().unwrap();
    let gone = recheck(Vec::new(), Some("c0ffee".to_owned())).await;
    assert!(gone.contains("is passed"), "{gone}");
    let first = commit(&task, "first");
    let not_seen = recheck(Vec::new(), None).await;
    assert!(
        not_seen.contains("has changed: 1 commit by you"),
        "{not_seen}"
    );
    // It is known from then on, so that the person sees it.
    let known = app.open_store().task(id).unwrap().by_hand.unwrap();
    assert_eq!(known.commit, first);

    let second = commit(&task, "second");
    let older = recheck(Vec::new(), Some(first)).await;
    assert!(older.contains("has changed: 2 commits by you"), "{older}");
    let limit = nook_protocol::limit::GateLimit {
        name: "test".to_owned(),
        timeout: DEADLINE,
    };
    let more_time = recheck(vec![limit], Some(second)).await;
    assert!(
        more_time.contains("no gate of task 1 gets more time"),
        "{more_time}"
    );

    // Back where it was.
    git(&task.worktree, &["reset", "--quiet", "--hard", &recorded]);
    assert_eq!(app.look(id).await.by_hand, None);
    let last = app.events(id).pop();
    assert_eq!(last, Some(Event::CommitsFound(nothing())));
}

#[tokio::test]
async fn commits_that_are_gone_again_are_not_rechecked_for_a_person_who_saw_them() {
    let app = app("");
    let task = app.run("echo x > broken").await;
    let new = commit(&task, "added");
    let recorded = task.commit.clone().unwrap();
    git(&task.worktree, &["reset", "--quiet", "--hard", &recorded]);
    let why = app.take_over(task.id, &new).await.unwrap_err();
    assert!(why.contains("the commits that you saw are gone"), "{why}");
}

#[tokio::test]
async fn a_round_looks_closer_only_if_a_branch_moved_or_another_run_has_ended() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let new = commit(&task, "added");
    let finds_after = |ended: u64, head: Option<&String>| {
        let mut before = Round::default();
        before.seen.insert(task.id, (ended, head.cloned()));
        app.round_after(&before);
        let mut store = app.open_store();
        let found = store.task(task.id).unwrap().by_hand;
        let forget = Event::CommitsFound(nothing());
        store.record_if(task.id, vec![forget], |_| true).unwrap();
        found.is_some()
    };
    let ended = task.state_event;
    assert!(!finds_after(ended, Some(&new)));
    assert!(finds_after(ended - 1, Some(&new)));
    assert!(finds_after(ended, task.commit.as_ref()));
    assert!(finds_after(ended, None));
}

#[tokio::test]
async fn a_round_looks_again_once_the_run_is_over_and_once_the_branch_is_gone() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let by_hand = || app.open_store().task(task.id).unwrap().by_hand;
    lose_where_it_left(&app, &task);
    commit(&task, "added");
    app.hang(task.id);
    let round = app.round_after(&Round::default());
    assert_eq!(by_hand(), None);
    app.end_hang(task.id);
    let round = app.round_after(&round);
    assert_eq!(by_hand().unwrap().describe(), "1 newer commit");

    git(&task.worktree, &["checkout", "--quiet", "--detach"]);
    git(&task.worktree, &["branch", "--quiet", "-D", &task.branch]);
    app.round_after(&round);
    assert_eq!(by_hand(), None);
}

#[tokio::test]
async fn nothing_is_said_about_a_worktree_that_nook_could_not_make() {
    let app = app("");
    let id = TaskId::new(1).unwrap();
    let place = app
        .nook
        .task_worktree(&app.project, &BranchName::for_task(id));
    let worktrees = place.parent().unwrap();
    fs::create_dir_all(worktrees.parent().unwrap()).unwrap();
    fs::write(worktrees, "no directory").unwrap();
    let task = app.run("echo x > code").await;
    assert_eq!((task.id, task.state), (id, TaskState::Error));
    assert_eq!(app.shown(id).await.worktree_now, None);
}

#[tokio::test]
async fn a_look_at_a_worktree_that_hangs_ends_and_keeps_only_one_thread() {
    let app = app("");
    let other = app.run("echo x > code").await;
    let task = app.run("echo x > code").await;
    // As if an earlier look still waited for the disk.
    let lock = {
        let mut looks = app.scheduler.0.looks.lock().unwrap();
        let key = (app.project.clone(), task.id);
        std::sync::Arc::clone(looks.entry(key).or_default())
    };
    let held = lock.lock_owned().await;
    fs::write(other.worktree.join("new"), "").unwrap();
    assert_eq!(app.worktree_now(other.id).await.uncommitted, ["new"]);
    tokio::time::pause();
    let read = app.scheduler.look_at_worktree(&app.project, task.id);
    let now = timeout(DEADLINE, read).await.expect("it ends").unwrap();
    assert_eq!(
        now.not_known.as_deref(),
        Some("reading the worktree takes too long")
    );
    drop(held);
    tokio::time::resume();
    assert_eq!(app.shown(task.id).await.worktree_now, None);
}

#[tokio::test]
async fn who_waits_for_a_task_hears_of_its_end_once_the_run_is_over_or_another_one_begins() {
    let app = app("");
    let task = app.run("echo x > broken").await;
    let (id, state) = (task.id, task.state);
    let still_waits = async || {
        tokio::time::pause();
        let waited = timeout(DEADLINE, app.scheduler.wait(&app.project, id)).await;
        tokio::time::resume();
        waited.is_err()
    };
    app.hang(id);
    let over = async {
        assert!(still_waits().await);
        app.end_hang(id);
    };
    let (waited, ()) = tokio::join!(app.scheduler.wait(&app.project, id), over);
    assert_eq!(waited.unwrap().state, state);

    app.hang(id);
    let another = async {
        assert!(still_waits().await);
        let change = StateChanged::new(state, Trigger::Retry, "again".to_owned()).unwrap();
        app.open_store().change_state(id, change).unwrap();
        app.scheduler.0.ended.send_replace(());
    };
    let (waited, ()) = tokio::join!(app.scheduler.wait(&app.project, id), another);
    assert_eq!(waited.unwrap().state, state);
}

#[tokio::test]
async fn why_nook_does_not_know_what_is_in_a_worktree_is_one_line() {
    let app = app("");
    let task = app.run("echo x > code").await;
    fs::write(app.scheduler.0.nook.projects_file(), "no = 'project\n").unwrap();

    let read = app.scheduler.look_at_worktree(&app.project, task.id);
    let not_known = read.await.unwrap().not_known.unwrap();
    assert!(not_known.contains("projects.toml"), "{not_known}");
    assert!(!not_known.contains('\n'), "{not_known}");
}
