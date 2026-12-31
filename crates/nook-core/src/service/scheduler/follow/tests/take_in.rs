//! Tests of a run that takes the base branch in before its gates. Those that are cut off while the
//! branch moves are in `service/scheduler/take_in_tests.rs`. They protect
//! `docs/task-model.md#the-base-branch-before-the-gates`.

use rustix::process::{Pid, test_kill_process};
use tokio::time::{advance, pause, resume, timeout};

use super::start::{changed, start};
use super::*;
use crate::run::earlier::event::UpdateConflict;
use crate::run::fix::Fault;
use crate::run::task_run::take_in::LIMIT;

const MINE: &str = "echo mine > code";

impl Fixture {
    /// Takes the base branch in, with `gate` as in [`Fixture::with_gate`].
    fn taking_in(gate: &str) -> Self {
        let fixture = Self::with_gate(gate);
        fixture.take_in();
        fixture
    }

    /// Without settings, because it is on then.
    fn take_in(&self) {
        fs::remove_file(self.home.nook_dir().join("nook.toml")).unwrap();
    }

    /// Commits a new `file` to `main` on GitHub. Returns the commit.
    fn new_on_github(&self, file: &str) -> String {
        self.commit_on_github(|main| {
            main.write(file, "theirs\n");
        })
    }

    /// Gets `main` of GitHub, but no branch here has it.
    fn fetch(&self) {
        let remote = self.github.repository();
        let fetch = ["fetch", "-q", remote.to_str().unwrap(), "main"];
        self.repo.git(&fetch);
    }

    /// Lets Git do this each time that it asks GitHub, before it gets an answer.
    fn when_asked(&self, script: &str) {
        let answer = format!(
            "exec \"${{2%% *}}\" '{}'",
            self.github.repository().display()
        );
        let ssh = self.home.path().join("github/bin/ssh");
        write_executable(&ssh, &format!("#!/bin/sh\n{script}\n{answer}\n"));
    }

    /// Starts task 1 and waits until it asks GitHub, which does not answer before the file `go` is
    /// in the home. Returns the process that waits for that.
    async fn wait_when_asked(&self) -> Pid {
        let [part, asked, go] = ["part", "asked", "go"].map(|name| self.in_home_file(name));
        let wait = wait_until_exists(&format!("'{}'", go.display()));
        let (part, asked) = (part.display(), asked.display());
        self.when_asked(&format!(
            "echo $$ > '{part}'; mv '{part}' '{asked}'; {wait}"
        ));
        self.request_after(&[], MINE).await;
        let pid = self.until_there("asked").await.trim().parse().unwrap();
        Pid::from_raw(pid).unwrap()
    }

    /// Task 1, in whose worktree a person `does` something while Nook asks GitHub.
    pub(super) async fn run_while(&self, does: &str) -> Task {
        let [place, first] = ["place", "first"].map(|name| self.in_home_file(name));
        let (place, first) = (place.display(), first.display());
        self.when_asked(&format!(
            "if mkdir '{first}' 2>&-; then (cd \"$(cat '{place}')\" && {does}) >&2; fi"
        ));
        self.run(&format!("{MINE}; pwd > '{place}'")).await
    }

    /// Lets GitHub answer nobody.
    fn cut_github_off(&self) {
        self.when_asked("echo 'no route to host' >&2; exit 255");
    }

    fn in_home_file(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    /// Waits until the file `name` is in the home, and returns what is in it.
    async fn until_there(&self, name: &str) -> String {
        let file = self.in_home_file(name);
        let read = move || wait_until(LONG, || fs::read_to_string(&file));
        spawn_blocking(read).await.unwrap()
    }

    /// The task after a recheck by a person who has seen what its branch has.
    async fn rechecked(&self, number: u64) -> Task {
        let (scheduler, id) = (&self.scheduler, id(number));
        let seen = self.details_of(number).await.task.by_hand;
        let seen = seen.map(|it| it.commit);
        let rechecked = scheduler.recheck_seen(project(), id, Vec::new(), seen);
        rechecked.await.unwrap();
        scheduler.wait(&project(), id).await.unwrap()
    }

    /// The kind and the text of each signal of task 1.
    async fn signals(&self) -> Vec<(SignalKind, String)> {
        let signals = self.details().await.signals.into_iter();
        signals.map(|it| (it.kind, it.detail)).collect()
    }

    /// What `git status` says in the worktree of task 1.
    fn uncommitted(&self) -> String {
        nook_test_support::git(&self.task().worktree, &["status", "--porcelain"])
    }

    /// Lets Git hang when it is about to write `file`. It says its process in the file `writes` of
    /// the home then.
    fn hangs_at(&self, file: &str) {
        let [slow, part, writes] = ["slow", "part", "writes"].map(|name| self.in_home_file(name));
        let (from, to) = (part.display(), writes.display());
        // A test that fails ends it, because the home is gone then.
        let wait = nook_test_support::wait_while_exists(&format!("'{to}'"));
        // Only once, because the file is written again later.
        let once = format!("echo $$ > '{from}'; mv '{from}' '{to}'; {wait}");
        fs::write(&slow, format!("test -e '{to}' || {{ {once}; }}; cat")).unwrap();
        let filter = format!("/bin/sh '{}'", slow.display());
        self.repo.git(&["config", "filter.slow.smudge", &filter]);
        let attributes = format!("{file} filter=slow\n");
        self.repo.write(".git/info/attributes", &attributes);
    }

    /// Checks that task 1 ended with a commit of its own on top of `start`, which has nothing
    /// of the base branch.
    #[track_caller]
    fn has_own_commit_on(&self, start: &str) {
        let task = self.task();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        let commit = task.commit.unwrap();
        assert_eq!(self.parents(&commit), start);
        assert_eq!(self.head_of(1), commit);
        assert_eq!(self.uncommitted(), "");
    }
}

#[tokio::test]
async fn the_gates_check_what_will_be_merged() {
    let fixture = Fixture::taking_in("grep -q theirs new && grep -q mine code");
    let started = fixture.repo.head();
    let main = fixture.commit_on_github(|main| {
        main.write("new", "theirs\n");
        // It would be a signal if the task had changed it.
        main.write("guarded", "theirs\n");
    });

    let task = fixture.run(MINE).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let details = fixture.details().await;
    let commit = task.commit.unwrap();
    let parents = fixture.parents(&commit);
    let (own, merged) = parents.split_once(' ').unwrap();
    assert_eq!((merged, &*fixture.parents(own)), (&*main, &*started));
    assert_eq!(fixture.head_of(1), commit);
    assert_eq!(fixture.uncommitted(), "");
    let new = fs::read_to_string(task.worktree.join("new")).unwrap();
    assert_eq!(new, "theirs\n");
    // The changes are those of the task alone.
    assert_eq!(details.signals, []);
    assert_eq!(details.diff.as_ref().unwrap().base_commit, main);
    assert_eq!(changed(&details), ["code"]);
    assert!(!fixture.diff().contains("theirs"), "{}", fixture.diff());
    assert_eq!(start(&details), (&*main, vec![]));
    let message = ["log", "-1", "--format=%s", &commit];
    assert_eq!(fixture.repo.git(&message), "Merge main for task 1");
    assert_eq!(details.runs, 1);
    // Only the branch of the task moved.
    assert_eq!(fixture.repo.head(), started);

    let plan = fixture.scheduler.plan_pull_request(project(), id(1)).await;
    assert_eq!(plan.unwrap().from_base, 0);
    fixture.push(id(1)).await;
    let shown = ["diff", "--name-only", "main...nook/1"];
    let shown = nook_test_support::git(&fixture.github.repository(), &shown);
    assert_eq!(shown, "code");
}

#[tokio::test]
async fn each_run_with_an_agent_takes_in_what_is_new_and_a_recheck_does_not() {
    let fixture = Fixture::taking_in("test -e two");
    fixture.new_on_github("one");
    let task = fixture.run(MINE).await;
    assert_eq!(task.state, TaskState::Failed);
    let first = task.commit.unwrap();
    assert_eq!(fixture.file_at(&first, "one"), "theirs");
    let two = fixture.new_on_github("two");

    let task = fixture.rechecked(1).await;
    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.commit.as_ref(), Some(&first));

    let task = fixture.retried(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = task.commit.unwrap();
    assert_eq!(fixture.parents(&second), format!("{first} {two}"));
    assert_eq!(changed(&fixture.details().await), ["code"]);

    // Nothing is new after that, and nothing says that something was taken in.
    let taken = || {
        let events = fixture.store().events(id(1)).unwrap().into_iter();
        let taken = events.filter(|it| matches!(it.event, Event::ChangesTaken(_)));
        taken.count()
    };
    let before = taken();
    fixture.change_the_first("echo ours > code").await;
    fixture.has_own_commit_on(&second);
    assert_eq!(taken(), before);
    let three = fixture.new_on_github("three");
    let (_, last) = fixture.change_the_first("echo last > code").await;
    let parents = fixture.parents(&last);
    assert!(parents.ends_with(&format!(" {three}")), "{parents}");
}

#[tokio::test]
async fn a_run_that_changed_nothing_stays_where_it_was() {
    let fixture = Fixture::taking_in("true");
    let started = fixture.repo.head();
    fixture.new_on_github("new");

    let task = fixture.run("true").await;

    assert!(task.reason.contains("nothing"), "{}", task.reason);
    assert_eq!(fixture.head_of(1), started);
}

#[tokio::test]
async fn the_settings_of_the_run_can_turn_it_off_also_for_a_retry() {
    let fixture = Fixture::taking_in("test -e two");
    fixture.new_on_github("one");
    let first = fixture.run(MINE).await.commit;
    fixture.new_on_github("two");
    // The worktree was prepared while it was on.
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(settings, "[worktree]\ntake_in_base = false\n").unwrap();

    let task = fixture.retried(1).await;

    assert_eq!(task.state, TaskState::Failed);
    assert_eq!(task.commit, first);
}

const CONFLICT: &str = "the last changes of main conflict in code";
/// The agent here has no conversation that Nook knows. In `solve.rs` it has one, and is asked.
const NOT_ASKED: &str = "; its agent could not be asked to solve that: the agent fake has no \
                         `kind`, so nook does not know how to resume it";

/// Task 1, whose change conflicts with a commit on GitHub. Returns that too.
async fn in_conflict() -> (Fixture, String) {
    let fixture = Fixture::taking_in("true");
    let started = fixture.repo.head();
    let main = fixture.new_on_github("code");
    let task = fixture.run(MINE).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    // The gates ran on the commit of the task.
    assert_eq!(fixture.parents(&task.commit.unwrap()), started);
    assert!(fixture.diff().contains("+mine"), "{}", fixture.diff());
    (fixture, main)
}

#[tokio::test]
async fn a_conflict_needs_a_person_also_after_a_recheck_until_they_approve() {
    let (fixture, _) = in_conflict().await;
    let expected = [(SignalKind::BaseConflict, format!("{CONFLICT}{NOT_ASKED}"))];
    assert_eq!(fixture.signals().await, expected);
    let task = fixture.task();
    assert!(task.reason.contains(CONFLICT), "{}", task.reason);
    // The reason has it already.
    assert_eq!(task.about_earlier(), None);
    assert_eq!(fixture.uncommitted(), "");
    // An update would bring nothing in, because the task needs no other one.
    assert!(!task.is_behind() && !task.may_need_update());

    let task = fixture.rechecked(1).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(fixture.signals().await, expected);

    fixture.approve(1).await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Passed);
    assert_eq!((task.base_conflict(), task.about_earlier()), (None, None));
}

/// Somebody takes the commit back with a force push, and can push another one instead.
#[tokio::test]
async fn a_conflict_ends_once_github_says_that_the_base_branch_does_not_have_it() {
    for has_another in [false, true] {
        let (fixture, main) = in_conflict().await;
        let started = fixture.repo.head();
        let remote = fixture.github.repository();
        let back = ["update-ref", "refs/heads/main", &started, &main];
        nook_test_support::git(&remote, &back);
        let clone = fixture.in_home_file("clone");
        nook_test_support::git(&clone, &["reset", "-q", "--hard", &started]);
        let another = has_another.then(|| fixture.new_on_github("new"));

        // Without an answer, the commit in conflict is still the last one that is known.
        fixture.cut_github_off();
        fixture.talk().await;
        let task = fixture.say("echo more > added").await;
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        let conflict = task.base_conflict().unwrap();
        let own = fixture.head_of(1);
        assert_eq!((&conflict.commit, &conflict.built_on.start), (&own, &main));
        let why = conflict.not_asked.as_deref();
        assert_eq!(why, Some("its run was a conversation with a person"));

        fixture.when_asked(":");
        fixture.talk().await;
        let task = fixture.say("echo last > added").await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(task.update_conflict, None);
        let details = fixture.details().await;
        assert_eq!(changed(&details), ["added", "code"]);
        assert_eq!(start(&details).0, another.unwrap_or(started));
    }
}

#[tokio::test]
async fn commits_of_a_person_end_a_conflict_only_if_they_solve_it() {
    let (fixture, main) = in_conflict().await;
    let worktree = fixture.task().worktree;
    let git = |args: &[&str]| nook_test_support::git(&worktree, args);
    let commit = ["commit", "-q", "--all", "-m", "by a person"];

    fs::write(worktree.join("other"), "x\n").unwrap();
    git(&["add", "other"]);
    git(&commit);
    let task = fixture.rechecked(1).await;
    assert_eq!(task.commit, Some(fixture.head_of(1)));
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let expected = (SignalKind::BaseConflict, format!("{CONFLICT}{NOT_ASKED}"));
    assert!(fixture.signals().await.contains(&expected));

    let merge = [
        "merge",
        "-q",
        "--no-commit",
        "--strategy-option=ours",
        &main,
    ];
    git(&merge);
    git(&commit);
    let task = fixture.rechecked(1).await;
    assert_eq!(task.commit, Some(fixture.head_of(1)));
    assert_eq!(task.update_conflict, None);
    assert!(!fixture.signals().await.contains(&expected));
}

#[tokio::test]
async fn the_agent_can_solve_a_conflict_in_a_fix() {
    let (fixture, main) = in_conflict().await;

    let plan = fixture.scheduler.plan_fix(project(), id(1), 0);
    let plan = plan.await.unwrap();
    let fault = Fault::BaseConflict {
        base: "main".to_owned(),
    };
    assert_eq!(plan.faults(), [fault]);
    assert_eq!(plan.faults[0].details, ["code"]);
    let merge = format!("run `git merge {main}`");
    assert!(plan.prompt.contains(&merge), "{}", plan.prompt);

    let script = format!("git merge -q {main} || true; echo both > code; git commit -qam Merge");
    let faults = plan.faults();
    let fix = { &fixture.scheduler }.fix(project(), id(1), faults, script, 0, None);
    fix.await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(task.update_conflict, None);
    let details = fixture.details().await;
    assert_eq!(details.signals, []);
    assert_eq!(changed(&details), ["code"]);
    assert_eq!(details.diff.unwrap().base_commit, main);
    assert!(fixture.diff().contains("-theirs\n+both"));
}

/// A gate says what is wrong with the commit, and the conflict is not in that.
#[tokio::test]
async fn a_failed_task_says_that_the_base_branch_conflicts() {
    let fixture = Fixture::taking_in("false");
    fixture.new_on_github("code");

    let task = fixture.run(MINE).await;

    assert_eq!(task.state, TaskState::Failed);
    let details = fixture.details().await;
    assert_eq!(details.task.about_earlier.as_deref(), Some(CONFLICT));
}

#[tokio::test]
async fn a_task_passes_although_github_does_not_answer() {
    let fixture = Fixture::taking_in("true");
    let started = fixture.repo.head();
    fixture.new_on_github("new");
    fixture.cut_github_off();
    fixture.run(MINE).await;
    fixture.has_own_commit_on(&started);

    // Nook does not take the branch here for the one on GitHub.
    fixture.repo.write("local", "x\n").commit("only here");
    let (first, _) = fixture.change_the_first("echo ours > code").await;
    fixture.has_own_commit_on(&first);
}

/// What GitHub said about the pull request of any task of the project, if that goes into the same
/// branch, and before that about the one of this task.
#[tokio::test]
async fn what_github_named_before_counts_if_it_does_not_answer() {
    for (about, base, last, is_taken) in [
        (2, "main", None, true),
        (2, "release", None, false),
        (1, "main", Some("c0de"), true),
    ] {
        let mut fixture = Fixture::with_two().await;
        fixture.push(id(1)).await;
        fixture.round().await;
        fixture.take_in();
        let main = fixture.new_on_github("new");
        fixture.fetch();
        fixture.cut_github_off();
        let named = |commit: &str| {
            let status = PullRequestStatus {
                base: base.into(),
                base_commit: Some(commit.to_owned()),
                ..fixture.status()
            };
            let observed = Event::PullRequestObserved(Box::new(status));
            fixture.store().record(id(about), observed).unwrap();
        };
        named(&main);
        // The repository does not have this one.
        if let Some(commit) = last {
            named(&commit.repeat(10));
        }

        let (first, now) = fixture.change_the_first("echo ours > code").await;

        if is_taken {
            let parents = fixture.parents(&now);
            let (own, merged) = parents.split_once(' ').unwrap();
            let expected = (&*main, &*first);
            assert_eq!((merged, &*fixture.parents(own)), expected, "{about}");
            assert_eq!(changed(&fixture.details().await), ["code"], "{about}");
        } else {
            fixture.has_own_commit_on(&first);
        }
    }
}

/// It would show everything that is new on the default branch. Until GitHub has said where the pull
/// request goes, it can be one of those.
#[tokio::test]
async fn a_task_whose_pull_request_may_go_into_another_branch_stays_as_it_is() {
    for base in [Some("main"), Some("release"), None] {
        let mut fixture = Fixture::with_pull_request(MINE).await;
        fixture.take_in();
        let main = fixture.new_on_github("new");
        if let Some(base) = base {
            fixture.round().await;
            let status = PullRequestStatus {
                base: base.into(),
                ..fixture.status()
            };
            let observed = Event::PullRequestObserved(Box::new(status));
            fixture.store().record(id(1), observed).unwrap();
        } else {
            assert_eq!(fixture.task().pull_request_status, None);
        }

        let (first, now) = fixture.change_the_first("echo ours > code").await;

        if base == Some("main") {
            let parents = fixture.parents(&now);
            assert!(parents.ends_with(&format!(" {main}")), "{parents}");
        } else {
            fixture.has_own_commit_on(&first);
        }
    }
}

/// The base branch does not have the changes of the first task yet, so a merge would take them away.
#[tokio::test]
async fn a_later_task_takes_the_base_branch_in_once_the_earlier_one_is_merged() {
    for how in [Merge::Commit, Merge::Squash] {
        // Only the second task has `added`.
        let mut fixture = Fixture::taking_in("{ test ! -e added || test -e new; }");
        fixture.pass_after(&[], MINE).await;
        fixture.push(id(1)).await;
        fixture.new_on_github("new");
        fixture.request_after(&[1], "echo more > added").await;
        let ended = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(ended.state, TaskState::Failed, "{how:?}");
        let second = fixture.details_of(2).await;
        let first = fixture.task().commit.unwrap();
        let own = second.commit.clone().unwrap();
        assert_eq!(start(&second), (&*first, vec![1]), "{how:?}");
        assert_eq!(fixture.parents(&own), first, "{how:?}");
        let main = fixture.merge_and_ask(1, how).await;

        let task = fixture.retried(2).await;

        assert_eq!(task.state, TaskState::Passed, "{how:?}: {}", task.reason);
        let second = fixture.details_of(2).await;
        assert_eq!(changed(&second), ["added"], "{how:?}");
        assert_eq!(second.signals, [], "{how:?}");
        let commit = second.commit.clone().unwrap();
        for (file, text) in [("code", "mine"), ("new", "theirs"), ("added", "more")] {
            assert_eq!(fixture.file_at(&commit, file), text, "{how:?}");
        }
        let (now, of) = start(&second);
        assert_eq!(of, [1], "{how:?}");
        let has_main = ["merge-base", "--is-ancestor", &main, now];
        fixture.repo.git(&has_main);
        assert_eq!(task.about_earlier(), None, "{how:?}");
        assert!(!task.is_behind(), "{how:?}");
    }
}

/// Where the changes of the first task were merged, and whether Nook knows it.
#[derive(Debug, Clone, Copy)]
enum Merged {
    Seen(Merge),
    Unseen(Merge),
}

/// Only a merge that Nook saw says which commit of the base branch has the first task, and that is
/// an older one. A start there would take back what others merged since.
#[tokio::test]
async fn an_update_keeps_what_was_taken_in_of_the_base_branch() {
    for merged in [
        Merged::Seen(Merge::Commit),
        Merged::Seen(Merge::Squash),
        Merged::Unseen(Merge::Commit),
        Merged::Unseen(Merge::Squash),
    ] {
        let mut fixture = Fixture::taking_in("{ test ! -e added || test -e new; }");
        fixture.pass_after(&[], MINE).await;
        fixture.push(id(1)).await;
        fixture.request_after(&[1], "echo more > added").await;
        let ended = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(ended.state, TaskState::Failed, "{merged:?}");
        match merged {
            Merged::Seen(how) => drop(fixture.merge_and_ask(1, how).await),
            Merged::Unseen(how) => fixture.github.merge(1, how),
        }
        fixture.new_on_github("new");
        let task = fixture.retried(2).await;
        assert_eq!(task.state, TaskState::Passed, "{merged:?}: {}", task.reason);

        let updated = fixture.scheduler.update(project(), id(2)).await;

        if let Err(error) = updated {
            let says = "already has the last changes";
            assert!(error.to_string().contains(says), "{merged:?}: {error}");
        }
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{merged:?}: {}", task.reason);
        for (file, text) in [("code", "mine"), ("new", "theirs"), ("added", "more")] {
            assert_eq!(fixture.file_at("nook/2", file), text, "{merged:?}");
        }
        let details = fixture.details_of(2).await;
        assert_eq!(changed(&details), ["added"], "{merged:?}");
    }
}

/// Somebody asked for the update, so it has no limit of its own. Nobody can tell the files that Git
/// has written from those that a person changes after that, so they stay until one decides.
#[tokio::test]
async fn a_stop_cuts_an_update_off_while_the_branch_moves() {
    update_cut_off(true).await;
}

#[tokio::test]
async fn the_end_of_the_daemon_cuts_an_update_off_while_the_branch_moves() {
    update_cut_off(false).await;
}

/// Nothing is in the way then, so the task says only that somebody stopped it.
#[tokio::test]
async fn a_stop_before_git_writes_a_file_of_the_update_leaves_nothing() {
    let fixture = Fixture::with_one_on_another().await;
    fixture.change_the_first("echo first > new").await;
    let before = fixture.store().task(id(2)).unwrap();
    fixture.hangs_at("new");
    fixture.scheduler.update(project(), id(2)).await.unwrap();
    fixture.until_there("writes").await;
    assert!(!before.worktree.join("new").exists());

    fixture.scheduler.stop(&project(), id(2)).await.unwrap();

    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert_eq!(task.reason, "the update was interrupted by the user");
    assert_eq!(task.commit, before.commit);
    let status = ["status", "--porcelain"];
    assert_eq!(nook_test_support::git(&task.worktree, &status), "");
}

async fn update_cut_off(by_user: bool) {
    let fixture = Fixture::with_one_on_another().await;
    fixture
        .change_the_first("echo better > code; echo first > a")
        .await;
    let before = fixture.store().task(id(2)).unwrap();
    let own = before.commit.clone().unwrap();
    fixture.hangs_at("code");

    fixture.scheduler.update(project(), id(2)).await.unwrap();
    let pid = fixture.until_there("writes").await.trim().parse().unwrap();
    let new = before.worktree.join("a");
    assert!(new.exists(), "Git writes this one first");
    if !by_user {
        // Nothing of this daemon looks at the files then, beside the next one.
        fixture.scheduler.supervisor().shutdown().await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
        assert!(test_kill_process(Pid::from_raw(pid).unwrap()).is_err());
        assert_eq!(task.state, TaskState::Error, "{}", task.reason);
        assert!(task.reason.contains("the daemon"), "{}", task.reason);
        assert!(new.exists());
        return;
    }
    fixture.scheduler.stop(&project(), id(2)).await.unwrap();

    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert!(test_kill_process(Pid::from_raw(pid).unwrap()).is_err());
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let says = "was interrupted while Git wrote its files";
    assert!(task.reason.contains(says), "{}", task.reason);
    assert!(task.reason.contains("\n?? a\n"), "{}", task.reason);
    assert_eq!(task.commit.as_ref(), Some(&own));
    let git = |args: &[&str]| nook_test_support::git(&before.worktree, args);
    let status = ["status", "--porcelain"];
    let left = git(&status);

    // No run and no update works beside them.
    let retried = fixture.scheduler.retry(project(), id(2), None, None).await;
    let refused = retried.unwrap_err().to_string();
    assert!(refused.contains(says), "{refused}");
    fixture
        .scheduler
        .update(project(), id(2))
        .await
        .unwrap_err();
    assert_eq!(git(&status), left);
    assert_eq!(fixture.repo.git(&["rev-parse", "nook/2"]), own);

    git(&["reset", "-q", "--hard"]);
    fs::remove_file(&new).unwrap();
    let task = fixture.retried(2).await;
    let says = "task 1 has commit";
    assert!(task.reason.contains(says), "{}", task.reason);
    fixture.scheduler.update(project(), id(2)).await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert!(new.exists());
}

/// Nobody has pushed what the branch here has besides, so that does not say which commit of the base
/// branch is the last one.
#[tokio::test]
async fn an_update_starts_from_github_also_if_the_branch_here_has_a_commit_of_its_own() {
    let mut fixture = Fixture::with_gate("true");
    fixture.pass_after(&[], MINE).await;
    fixture.pass_after(&[], "echo more > added").await;
    fixture.push(id(1)).await;
    fixture.push(id(2)).await;
    fixture.merge_and_ask(1, Merge::Commit).await;
    fixture.go_on_here();
    fixture.pass_after(&[1, 2], "echo last > last").await;
    let main = fixture.merge_and_ask(2, Merge::Squash).await;

    fixture.scheduler.update(project(), id(3)).await.unwrap();

    let task = fixture.scheduler.wait(&project(), id(3)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    for (file, text) in [("code", "mine"), ("added", "more"), ("last", "last")] {
        assert_eq!(fixture.file_at("nook/3", file), text);
    }
    fixture
        .repo
        .git(&["merge-base", "--is-ancestor", &main, "nook/3"]);
    assert_eq!(changed(&fixture.details_of(3).await), ["last"]);
}

/// Newer changes of the first task say nothing about the base branch.
#[tokio::test]
async fn a_conflict_with_the_base_branch_stays_if_only_an_earlier_task_is_merged() {
    let fixture = Fixture::taking_in("{ test ! -e added || test -e new; }");
    fixture.pass_after(&[], MINE).await;
    fixture.push(id(1)).await;
    fixture.request_after(&[1], "echo more > added").await;
    fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    // Nook does not know of the merge, so the first task goes on.
    fixture.github.merge(1, Merge::Commit);
    let main = fixture.new_on_github("added");
    let task = fixture.retried(2).await;
    let conflict = task.base_conflict().expect("both added the file").clone();
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(settings, "[worktree]\ntake_in_base = false\n").unwrap();
    let (_, newer) = fixture.change_the_first("echo extra > extra").await;

    let refused = fixture.scheduler.update(project(), id(2)).await;
    let refused = refused.unwrap_err().to_string();
    let says = "the last changes of main conflict in added, and that comes before an update";
    assert!(refused.starts_with(says), "{refused}");
    assert!(refused.contains("`nook task fix 2`"), "{refused}");
    let unchanged = fixture.store().task(id(2)).unwrap();
    assert_eq!(unchanged.base_conflict(), Some(&conflict));

    let git = |args: &[&str]| nook_test_support::git(&task.worktree, args);
    git(&["merge", "-q", "-m", "the first task", &newer]);
    let task = fixture.rechecked(2).await;
    let details = fixture.details_of(2).await;
    assert_eq!(start(&details), (&*newer, vec![1]));
    let expected = UpdateConflict {
        commit: fixture.head_of(2),
        ..conflict
    };
    assert_eq!(task.base_conflict(), Some(&expected));

    let merge = ["merge", "-q", "--strategy-option=ours", "-m", "main", &main];
    git(&merge);
    let task = fixture.rechecked(2).await;
    assert_eq!(task.update_conflict, None);
}

/// Nook merges a commit of its own then, which has both that of the base branch and that of the
/// first task. A person knows only the former.
#[tokio::test]
async fn a_person_can_solve_a_conflict_after_a_squash_with_a_merge_of_the_base_branch() {
    let mut fixture = Fixture::taking_in("{ test ! -e added || test -e new; }");
    fixture.pass_after(&[], MINE).await;
    fixture.push(id(1)).await;
    fixture.request_after(&[1], "echo more > added").await;
    fixture.scheduler.wait(&project(), id(2)).await.unwrap();
    fixture.merge_and_ask(1, Merge::Squash).await;
    let main = fixture.commit_on_github(|main| {
        main.write("new", "theirs\n").write("added", "theirs\n");
    });
    let task = fixture.retried(2).await;
    let conflict = task.base_conflict().expect("both added the file");
    assert_ne!(conflict.built_on.start, main);

    let git = |args: &[&str]| nook_test_support::git(&task.worktree, args);
    git(&["merge", "-q", "--strategy-option=ours", &main]);
    let task = fixture.rechecked(2).await;

    assert_eq!(task.update_conflict, None);
    let details = fixture.details_of(2).await;
    assert_eq!(start(&details), (&*main, vec![1]));
    assert_eq!(changed(&details), ["added"]);
    let is_signal = |kind| details.signals.iter().any(|it| it.kind == kind);
    assert!(!is_signal(SignalKind::BaseConflict));
}

#[tokio::test]
async fn a_stop_ends_the_wait_for_github() {
    for by_user in [true, false] {
        let fixture = Fixture::taking_in("true");
        let started = fixture.repo.head();
        fixture.new_on_github("new");
        let pid = fixture.wait_when_asked().await;
        let (scheduler, project) = (&fixture.scheduler, project());

        if by_user {
            let stop = scheduler.stop(&project, id(1));
            timeout(LONG, stop).await.expect("it stops").unwrap();
        } else {
            scheduler.supervisor().shutdown().await.unwrap();
            let end = scheduler.wait(&project, id(1));
            timeout(LONG, end).await.expect("it ends").unwrap();
        }

        // Nook would have stopped it, had it waited as long as it may.
        test_kill_process(pid).expect("Git still waits for GitHub");
        fs::write(fixture.in_home_file("go"), "").unwrap();
        let task = fixture.task();
        assert_eq!(task.state, TaskState::Error);
        let says = if by_user { "by the user" } else { "the daemon" };
        assert!(task.reason.contains(says), "{}", task.reason);
        assert_eq!(fixture.parents(&task.commit.unwrap()), started);
    }
}

#[tokio::test]
async fn the_gates_do_not_wait_longer_than_the_limit() {
    let fixture = Fixture::taking_in("true");
    let started = fixture.repo.head();
    fixture.new_on_github("new");
    let pid = fixture.wait_when_asked().await;

    pause();
    advance(LIMIT).await;
    resume();
    let project = project();
    let ended = fixture.scheduler.wait(&project, id(1));
    timeout(LONG, ended).await.expect("it ends").unwrap();

    test_kill_process(pid).expect("Git still waits for GitHub");
    fs::write(fixture.in_home_file("go"), "").unwrap();
    fixture.has_own_commit_on(&started);
}

/// One waits for GitHub, and the other one does all that it has to do meanwhile.
#[tokio::test]
async fn who_waits_for_github_holds_nobody_up() {
    let fixture = Fixture::taking_in("true");
    let toml = fixture.repo.git(&["show", "main:nook.toml"]);
    let toml = toml.replace("[[gate]]\n", "[[gate]]\nexclusive = true\n");
    fixture.repo.write_nook_toml(&toml).commit("one at a time");
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    let main = fixture.new_on_github("new");
    let [first, go] = ["first", "go"].map(|name| fixture.in_home_file(name));
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let first = first.display();
    fixture.when_asked(&format!("if mkdir '{first}' 2>&-; then {wait}; fi"));
    fixture.request_after(&[], MINE).await;
    let is_there = fixture.in_home_file("first");
    let is_there = move || is_there.exists().then_some(()).ok_or("nobody asks");
    let asks = spawn_blocking(move || wait_until(LONG, is_there));
    asks.await.unwrap();

    let second = fixture.pass_after(&[], "echo two > two").await;

    assert_eq!(fixture.task().state, TaskState::Verifying);
    assert_eq!(start(&second), (&*main, vec![]));
    fs::write(go, "").unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(start(&fixture.details().await), (&*main, vec![]));
}

#[tokio::test]
async fn two_tasks_take_it_in_one_after_the_other_in_one_slot() {
    let fixture = Fixture::taking_in("true");
    let toml = fixture.repo.git(&["show", "main:nook.toml"]);
    let toml = toml.replace("max_parallel = 10", "max_parallel = 1");
    let toml = toml.replace("[[gate]]\n", "[[gate]]\nexclusive = true\n");
    fixture.repo.write_nook_toml(&toml).commit("one slot");
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    let main = fixture.new_on_github("new");

    for script in [MINE, "echo two > two"] {
        fixture.request_after(&[], script).await;
    }

    for number in [1, 2] {
        let task = fixture.scheduler.wait(&project(), id(number)).await;
        let task = task.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{number}: {}", task.reason);
        let details = fixture.details_of(number).await;
        assert_eq!(start(&details), (&*main, vec![]), "{number}");
    }
}

/// Git overwrites such a file by default, and says nothing.
#[tokio::test]
async fn an_ignored_file_in_the_way_stays_as_it_is() {
    let fixture = Fixture::taking_in("true");
    let started = fixture.repo.head();
    fixture.repo.write(".git/info/exclude", "local\n");
    fixture.commit_on_github(|main| {
        main.write("local", "theirs\n").write("code2", "theirs\n");
        main.git(&["add", "--force", "local"]);
    });

    fixture.run("echo mine > code; echo secret > local").await;

    fixture.has_own_commit_on(&started);
    let worktree = fixture.task().worktree;
    let local = fs::read_to_string(worktree.join("local")).unwrap();
    assert_eq!(local, "secret\n");
    assert!(!worktree.join("code2").exists());
}

/// A person works in the worktree while Nook asks GitHub.
#[tokio::test]
async fn what_a_person_does_meanwhile_stays_as_it_is() {
    // What they do, whether that is a commit, and how the task ends with it, as it always did.
    for (does, moves, state) in [
        ("git checkout -q -b theirs", false, TaskState::NeedsReview),
        ("git commit -q --allow-empty -m x", true, TaskState::Error),
        ("echo theirs > code", false, TaskState::Error),
    ] {
        let fixture = Fixture::taking_in("true");
        fixture.new_on_github("new");

        let task = fixture.run_while(does).await;

        assert_eq!(task.state, state, "{does}: {}", task.reason);
        let own = task.commit.unwrap();
        let now = fixture.head_of(1);
        assert_eq!(now != own, moves, "{does}");
        if moves {
            assert_eq!(fixture.parents(&now), own);
        }
        let head = nook_test_support::git(&task.worktree, &["rev-parse", "HEAD"]);
        assert_eq!(head, now, "{does}: nothing else moved");
        assert!(!task.worktree.join("new").exists(), "{does}");
        let code = fs::read_to_string(task.worktree.join("code")).unwrap();
        let is_theirs = does.starts_with("echo");
        assert_eq!(code == "theirs\n", is_theirs, "{does}: {code}");
    }
}

/// The branch has the merge then, and its worktree cannot be used until the index does.
#[tokio::test]
async fn a_merge_that_only_the_index_lacks_ends_the_run_and_nobody_else_made_it() {
    let fixture = Fixture::taking_in("true");
    fixture.new_on_github("new");

    // Nook puts the new index here first.
    let in_the_way = "mkdir \"$(git rev-parse --git-dir)/nook-index\"";
    let task = fixture.run_while(in_the_way).await;

    assert_eq!(task.state, TaskState::Error);
    let says = "a commit in the worktree would take back what nook has merged into its branch";
    assert!(task.reason.contains(says), "{}", task.reason);
    let own = task.commit.unwrap();
    assert!(fixture.parents(&fixture.head_of(1)).starts_with(&own));
    let found = fixture.details().await.task.by_hand.unwrap();
    assert_eq!(found.describe(), "newer commits of the base branch");

    let person = ["commit", "-q", "--allow-empty", "-m", "by a person"];
    nook_test_support::git(&task.worktree, &person);
    let found = fixture.details().await.task.by_hand.unwrap();
    let subjects: Vec<_> = found.commits.iter().map(|it| &*it.line.subject).collect();
    assert_eq!(subjects, ["by a person"]);
}
