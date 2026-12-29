//! Tests of what a person commits between two steps of Nook.

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::OFlags;

use super::super::Rounds;
use super::*;
use crate::by_hand::left;
use crate::event::RetryTakenOver;
use crate::lock::ProjectLock;
use crate::next_start::NextStart;
use crate::recovery::kept::StopOf;
use crate::scheduler::by_hand::{Noted, is_same_wait};

/// Nook retries a task once, whatever failed. Only one task runs at a time.
fn retrying(settings: &str) -> App {
    let app = app(&format!(
        "[retry]\nmax = 1\nwait = \"1h\"\non = [\"check\", \"agent\"]\n{settings}"
    ));
    let toml = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    let toml = format!("max_parallel = 1\n{toml}");
    app.repo.write_nook_toml(&toml).commit("one slot");
    app
}

impl App {
    fn lock(&self) -> ProjectLock {
        ProjectLock::acquire(&self.nook.project_lock(&self.project)).unwrap()
    }

    /// Waits until the last event of the task `id` is one that `is_so`.
    async fn until_last(&self, id: TaskId, what: &str, is_so: impl Fn(&Event) -> bool) {
        until(what, || self.events(id).last().is_some_and(&is_so)).await;
    }

    async fn until_state(&self, id: TaskId, state: TaskState) {
        let store = self.open_store();
        until("the state", || store.task(id).unwrap().state == state).await;
    }

    /// What the daemon does once the start `planned` is due.
    async fn start_planned_now(&self, id: TaskId, planned: NextStart) {
        let (scheduler, project) = (self.scheduler.clone(), self.project.clone());
        let starts = move || scheduler.start_planned(&project, id, planned, planned.at);
        spawn_blocking(starts).await.unwrap();
    }

    /// A task that takes the only slot until [`App::let_go`].
    async fn holds_the_slot(&self) -> TaskId {
        let id = request(self, "echo x > slow").await;
        self.until_gate_runs(id).await;
        id
    }

    /// The task `id` is where its first run left it, whose only agent has run, and the commit of
    /// the person is on its card. The retry comes as if nothing had been, once that is undone.
    async fn has_given_its_place_back(&self, id: TaskId, state: TaskState, undo: &str) {
        let task = self.open_store().task(id).unwrap();
        assert_eq!(task.state, state, "{}", task.reason);
        assert_eq!(task.by_hand.as_ref().unwrap().count, 1);
        assert_eq!(task.planned_start(), None);
        assert_eq!(agents_that_ran(self, id), 1);
        git(&task.worktree, &["reset", "--quiet", "--hard", undo]);
        let task = self.look(id).await;
        assert!(task.planned_start().is_some(), "{task:?}");
        assert_eq!(task.retries.report().unwrap().describe(), "0 of 1");
    }
}

fn agents_that_ran(app: &App, id: TaskId) -> usize {
    let events = app.events(id).into_iter();
    events
        .filter(|event| matches!(event, Event::AgentStarted(_)))
        .count()
}

/// The task is shown as stopped, but its run still waits for the lock of the project to compare the
/// refs.
#[tokio::test]
async fn a_commit_right_after_the_task_was_stopped_is_by_the_person() {
    let app = app("");
    let own = format!("git commit -q --allow-empty -m own; {HOLD}");
    let id = request(&app, &own).await;
    app.until_last(id, "the agent runs", |last| {
        matches!(last, Event::AgentStarted(_))
    })
    .await;
    let task = app.open_store().task(id).unwrap();
    until("the agent has committed", || {
        git(&task.worktree, &["log", "-1", "--format=%s"]) == "own"
    })
    .await;
    let lock = app.lock();
    app.scheduler
        .interrupt_active(app.project.clone(), id)
        .unwrap();
    app.until_state(id, TaskState::Error).await;
    commit(&task, "added");
    assert!(!app.scheduler.is_over(&app.project, id).unwrap());
    // Whoever looks already sees it.
    let by = |found: ByHand| found.commits.iter().map(|it| it.by).collect::<Vec<_>>();
    let expected = [CommitBy::Agent, CommitBy::Person];
    assert_eq!(by(app.found(id).await), expected);
    drop(lock);
    app.until_over(id).await;
    let found = app.found(id).await;
    assert!(found.after_run);
    assert_eq!(by(found), expected);
}

#[tokio::test]
async fn a_commit_during_a_setup_that_fails_is_on_the_card_and_not_by_the_agent() {
    let app = app(&format!("[worktree]\nsetup = \"{HOLD}; exit 1\"\n"));
    let id = request(&app, "echo x > code").await;
    app.until_last(id, "the setup runs", |last| {
        matches!(last, Event::ProcessGroupStarted(_))
    })
    .await;
    commit(&app.open_store().task(id).unwrap(), "added");
    app.let_go();
    let ended = app.end(id).await;
    assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
    let found = app.found(id).await;
    assert_eq!(found.describe(), "1 newer commit");
    assert_eq!(found.commits[0].by, CommitBy::Unknown);
    assert_eq!(found.note().as_deref(), Some("1 newer commit"));
}

/// A retry that waits for its slot, or for its project to be started, gives its place back in the
/// next round.
#[tokio::test]
async fn a_retry_of_nook_that_waits_gives_its_place_back_once_a_person_commits() {
    for is_project_stopped in [false, true] {
        let app = retrying("");
        let task = app.run("echo x > broken").await;
        let id = task.id;
        let holds = app.holds_the_slot().await;
        app.start_planned_now(id, task.planned_start().unwrap())
            .await;
        if is_project_stopped {
            let stopped = app
                .scheduler
                .stop_project(app.project.clone(), None, false)
                .await;
            stopped.unwrap();
        }
        let waits = app.look(id).await;
        assert!(waits.state.is_pending(), "{waits:?}");
        commit(&task, "added");
        app.round().await;
        app.has_given_its_place_back(id, TaskState::Failed, "HEAD~1")
            .await;
        // Its next gate waits for the project.
        let started = app.scheduler.start_project(app.project.clone());
        started.await.unwrap();
        app.let_go();
        app.end(holds).await;
    }
}

/// No round comes before the slot is free.
#[tokio::test]
async fn a_retry_of_nook_that_gets_its_slot_looks_at_the_branch_before_anything_else() {
    let app = retrying("");
    let task = app.run("echo x > broken").await;
    let id = task.id;
    let holds = app.holds_the_slot().await;
    app.start_planned_now(id, task.planned_start().unwrap())
        .await;
    commit(&task, "added");
    app.let_go();
    app.end(holds).await;
    app.until_state(id, TaskState::Failed).await;
    app.until_over(id).await;
    app.round().await;
    app.has_given_its_place_back(id, TaskState::Failed, "HEAD~1")
        .await;
}

#[tokio::test]
async fn only_the_same_run_that_still_waits_gives_its_place_back() {
    let app = retrying("");
    let task = app.run("echo x > broken").await;
    let holds = app.holds_the_slot().await;
    app.start_planned_now(task.id, task.planned_start().unwrap())
        .await;
    let waits = app.open_store().task(task.id).unwrap();
    let begins = Task {
        state: TaskState::Preparing,
        ..waits.clone()
    };
    let another = Task {
        run_event: waits.run_event + 1,
        ..waits.clone()
    };
    assert!(is_same_wait(&waits, &waits));
    assert!(!is_same_wait(&begins, &waits), "its agent can start");
    assert!(!is_same_wait(&another, &waits), "somebody began it again");
    app.let_go();
    app.end(holds).await;
}

/// The setup runs again, and that can take long.
#[tokio::test]
async fn a_retry_of_nook_looks_at_the_branch_again_right_before_its_agent_starts() {
    let setup = format!("[worktree]\nsetup = \"test ! -e ignored || {HOLD}\"\n");
    let app = retrying(&setup);
    let task = app.run("echo x > broken").await;
    let id = task.id;
    fs::write(task.worktree.join("ignored"), "").unwrap();
    fs::write(app.nook.setup_again(&app.project, id), "").unwrap();
    app.start_planned_now(id, task.planned_start().unwrap())
        .await;
    app.until_last(id, "the setup runs", |last| {
        matches!(last, Event::ProcessGroupStarted(_))
    })
    .await;
    commit(&task, "added");
    app.let_go();
    app.until_state(id, TaskState::Failed).await;
    app.until_over(id).await;
    app.round().await;
    app.has_given_its_place_back(id, TaskState::Failed, "HEAD~1")
        .await;
}

/// The person stops the task after they have committed, and right before Nook looks at the branch.
#[tokio::test]
async fn a_retry_of_nook_that_the_user_stopped_is_not_planned_again() {
    let setup = format!("[worktree]\nsetup = \"test ! -e ignored || {HOLD}\"\n");
    let app = retrying(&setup);
    let task = app.run("echo x > broken").await;
    let id = task.id;
    fs::write(task.worktree.join("ignored"), "").unwrap();
    fs::write(app.nook.setup_again(&app.project, id), "").unwrap();
    app.start_planned_now(id, task.planned_start().unwrap())
        .await;
    app.until_last(id, "the setup runs", |last| {
        matches!(last, Event::ProcessGroupStarted(_))
    })
    .await;
    commit(&task, "added");
    // The run does not hear of the stop before it has looked.
    let mut store = app.scheduler.open_store(&app.project).unwrap();
    assert!(store.keep_stop(StopOf::User, |of| of == id));
    app.let_go();
    app.until_over(id).await;
    let task = app.open_store().task(id).unwrap();
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!(agents_that_ran(&app, id), 1);
    git(&task.worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    assert_eq!(app.look(id).await.planned_start(), None);
}

#[tokio::test]
async fn who_waits_for_a_retry_of_nook_hears_that_it_gave_its_place_back() {
    let app = retrying("");
    let task = app.run("echo x > broken").await;
    let id = task.id;
    let holds = app.holds_the_slot().await;
    app.start_planned_now(id, task.planned_start().unwrap())
        .await;
    let gives_way = async {
        tokio::time::pause();
        let waits = timeout(DEADLINE, app.scheduler.wait(&app.project, id)).await;
        tokio::time::resume();
        assert!(waits.is_err());
        commit(&task, "added");
        app.round().await;
    };
    // The clock goes on by one of the two while it is paused.
    let waited = timeout(DEADLINE * 2, app.scheduler.wait(&app.project, id));
    let (waited, ()) = tokio::join!(waited, gives_way);
    let waited = waited.expect("it hears of that").unwrap();
    assert_eq!(waited.state, TaskState::Failed);
    app.let_go();
    app.end(holds).await;
}

/// If Git cannot tell right before the agent starts, it does not start either.
#[tokio::test]
async fn a_retry_of_nook_gives_its_place_back_if_the_branch_cannot_be_read() {
    let app = retrying("");
    let task = app.run("echo x > broken").await;
    let id = task.id;
    let holds = app.holds_the_slot().await;
    app.start_planned_now(id, task.planned_start().unwrap())
        .await;
    // Git cannot say what is between the branch and a commit that is not there anymore.
    let other = commit(&task, "added");
    git(&task.worktree, &["reset", "--quiet", "--hard", "HEAD~2"]);
    let recorded = task.commit.clone().unwrap();
    let (dir, file) = recorded.split_at(2);
    let object = app.repo.path().join(".git/objects").join(dir).join(file);
    let aside = app.home.path().join("object");
    fs::rename(&object, &aside).unwrap();
    // A round leaves it as it is, and the start looks again.
    assert!(app.look(id).await.state.is_pending());
    app.let_go();
    app.end(holds).await;
    app.until_state(id, TaskState::Failed).await;
    app.until_over(id).await;
    assert_eq!(agents_that_ran(&app, id), 1);
    fs::rename(&aside, &object).unwrap();
    git(&task.worktree, &["reset", "--quiet", "--hard", &other]);
    app.round().await;
    app.has_given_its_place_back(id, TaskState::Failed, "HEAD~1")
        .await;
}

#[tokio::test]
async fn a_retry_that_a_person_has_taken_over_goes_on_with_their_commits() {
    let app = retrying("");
    let task = app.run("echo x > broken").await;
    let id = task.id;
    let holds = app.holds_the_slot().await;
    app.start_planned_now(id, task.planned_start().unwrap())
        .await;
    // As a person does while the automatic retries of the project are stopped.
    let taken = Event::RetryTakenOver(RetryTakenOver::default());
    app.open_store().record(id, taken).unwrap();
    let new = commit(&task, "added");
    app.round().await;
    app.let_go();
    app.end(holds).await;
    // What Nook tells the agent of a retry is no command, so that fails.
    assert_eq!(app.end(id).await.runs, 2);
    assert_eq!(agents_that_ran(&app, id), 2);
    let by_hand = app.shown(id).await.commits_by_hand;
    assert_eq!(by_hand.len(), 1);
    assert_eq!(by_hand[0].line.hash, new);
}

/// A branch on a disk that does not answer: whoever reads it waits until somebody writes into it.
struct Hangs {
    place: PathBuf,
    good: PathBuf,
    aside: PathBuf,
    /// Open since somebody reads the branch.
    waits: RefCell<Option<File>>,
}

impl Hangs {
    fn new(app: &App, task: &Task) -> Self {
        let place = app.repo.path().join(".git/refs/heads").join(&task.branch);
        let good = app.home.path().join("good");
        fs::rename(&place, &good).unwrap();
        let made = spawn::output(Command::new("mkfifo").arg(&place)).unwrap();
        assert!(made.status.success());
        Self {
            place,
            good,
            aside: app.home.path().join("pipe"),
            waits: RefCell::new(None),
        }
    }

    async fn until_read(&self) {
        until("Git reads the branch", || {
            *self.waits.borrow_mut() = Self::reader(&self.place);
            self.waits.borrow().is_some()
        })
        .await;
    }

    /// Whoever reads from `pipe`, or `None` as long as nobody does.
    fn reader(pipe: &Path) -> Option<File> {
        let no_wait = OFlags::NONBLOCK.bits().cast_signed();
        let mut options = OpenOptions::new();
        let options = options.write(true).custom_flags(no_wait);
        options.open(pipe).ok()
    }

    /// The disk answers again, also whoever reads.
    fn answers(self) {
        assert!(self.waits.borrow().is_some(), "somebody reads");
    }
}

/// Also if the test fails: it would never end while Git still reads.
impl Drop for Hangs {
    fn drop(&mut self) {
        let good = fs::read(&self.good).unwrap_or_default();
        let _ = fs::rename(&self.place, &self.aside);
        let _ = fs::write(&self.place, &good);
        let reader = self.waits.take().or_else(|| Self::reader(&self.aside));
        if let Some(mut reader) = reader {
            let _ = reader.write_all(&good);
        }
    }
}

#[tokio::test]
async fn a_round_in_a_repository_that_hangs_holds_up_no_other_project() {
    let app = app("");
    let task = app.run("echo x > code").await;
    // Only then does a round read more than the refs.
    commit(&task, "added");
    app.home.register_project("other", app.repo.path());
    let registry = Registry::load(&app.nook).unwrap();
    let projects = || registry.projects().collect::<Vec<_>>();
    let (one, other) = (&app.project, "other".parse().unwrap());

    let hangs = Hangs::new(&app, &task);
    let look = async |before| {
        let begun = app.scheduler.look_in_each(projects(), before);
        let begun = timeout(DEADLINE, begun).await;
        begun.expect("it does not wait for a round")
    };
    let rounds = look(Rounds::new()).await;
    hangs.until_read().await;
    until("the other round is over", || rounds[&other].is_finished()).await;
    let [first, first_of_other] = [one, &other].map(|name| rounds[name].id());
    let rounds = look(rounds).await;
    assert_eq!(rounds[one].id(), first, "it still looks");
    assert_ne!(rounds[&other].id(), first_of_other);

    hangs.answers();
    until("the round is over", || rounds[one].is_finished()).await;
    let mut rounds = look(rounds).await;
    assert_ne!(rounds[one].id(), first);
    let last = rounds.remove(one).unwrap().await.unwrap();
    assert!(last.seen.contains_key(&task.id));
}

/// The daemon can be killed while it waits for the disk, and the next one has to know the end.
#[tokio::test]
async fn how_a_step_ended_is_kept_before_nook_waits_for_the_branch() {
    for is_gate in [false, true] {
        let app = app("");
        let id = if is_gate {
            let id = request(&app, "echo x > slow").await;
            app.until_gate_runs(id).await;
            id
        } else {
            let id = request(&app, &format!("{HOLD}; exit 7")).await;
            app.until_last(id, "the agent runs", |last| {
                matches!(last, Event::AgentStarted(_))
            })
            .await;
            id
        };
        let store = app.open_store();
        let task = store.task(id).unwrap();
        let hangs = Hangs::new(&app, &task);
        if is_gate {
            app.scheduler
                .interrupt_active(app.project.clone(), id)
                .unwrap();
        } else {
            app.let_go();
        }
        hangs.until_read().await;
        until("the end is kept", || {
            store.kept(id).unwrap().ended.is_some()
        })
        .await;
        let ended = store.kept(id).unwrap().ended.unwrap();
        assert_eq!(ended.interrupted, is_gate);
        assert_eq!(ended.failure.is_some(), !is_gate, "{ended:?}");
        // Nobody sees the end yet.
        assert_eq!(store.task(id).unwrap().state, task.state);
        hangs.answers();
        assert_eq!(app.end(id).await.reason, ended.reason);
        assert!(store.history(id).unwrap().left.is_some());
    }
}

/// A step has ended, and the disk of its repository is away.
#[tokio::test]
async fn the_end_of_a_run_does_not_wait_for_a_repository_that_hangs() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let mut store = app.open_store();
    let begins = StateChanged::new(task.state, Trigger::Talk, "again".to_owned());
    store.change_state(task.id, begins.unwrap()).unwrap();
    let started = ProcessGroupStarted {
        pgid: 1,
        boot_id: "another boot".to_owned(),
        beside: None,
        leader_started: None,
        beside_started: None,
        mark: None,
        beside_mark: None,
    };
    store.record_process_group(task.id, started).unwrap();
    let repo = app.repo.path().join(".git");
    let hangs = Hangs::new(&app, &task);
    let limit = Duration::from_millis(100);
    let noted = left::look_within(limit, &store, &repo, task.id).record(&mut store);
    timeout(DEADLINE, noted).await.expect("it gives up");
    assert!(store.history(task.id).unwrap().left.is_none());
    hangs.until_read().await;
    hangs.answers();
}

#[tokio::test]
async fn a_person_can_reject_a_task_whose_repository_hangs() {
    let app = app("");
    let task = app.run("echo x > doubtful").await;
    let hangs = Hangs::new(&app, &task);
    let reject = Verdict::Rejected {
        reason: "wrong".to_owned(),
    };
    let decided = timeout(DEADLINE, app.decide(task.id, reject)).await;
    let decided = decided.expect("it gives up the look").unwrap();
    assert_eq!(decided.state, TaskState::Failed);
    let last = app.events(task.id).pop();
    assert!(matches!(last, Some(Event::StateChanged(change)) if change.branch_unread));
    hangs.until_read().await;
    hangs.answers();
}

#[test]
fn a_run_that_is_not_over_says_nothing_about_the_branch() {
    for (noted, tells) in [
        (Noted::Yes, true),
        (Noted::WithoutBase, true),
        (Noted::NotOver, false),
    ] {
        assert_eq!(noted.tells(), tells, "{noted:?}");
    }
}

/// Each project needs `running`, so a disk that does not answer would stop all of them.
#[tokio::test]
async fn a_repository_that_hangs_holds_up_no_other_project() {
    let app = app("");
    let task = app.run("echo x > code").await;
    let new = commit(&task, "added");
    app.look(task.id).await;
    let hangs = Hangs::new(&app, &task);
    let asked = tokio::spawn({
        let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
        async move {
            let seen = Some(new);
            let asked = scheduler.recheck_seen(project, task.id, Vec::new(), seen);
            asked.await
        }
    });
    hangs.until_read().await;
    until("other projects go on", || {
        app.scheduler.0.running.try_lock().is_ok()
    })
    .await;

    hangs.answers();
    asked.await.unwrap().unwrap();
    assert_eq!(app.end(task.id).await.state, TaskState::Passed);
}
