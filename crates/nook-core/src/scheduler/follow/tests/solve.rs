//! Tests of a run whose agent solves a conflict with the base branch before the gates. The agent is
//! a script that prints its conversation as Codex does, so it can go on in it. They protect
//! `docs/task-model.md#the-base-branch-before-the-gates`.
//!
//! No hook of Nook runs here, so each task ends with a signal about that.

use tokio::time::{resume, timeout};

use super::start::{changed, start};
use super::*;
use crate::by_hand::start::ensure_may_start;
use crate::earlier::event::UpdateConflict;
use crate::event::Unused;
use crate::fix::Fault;
use crate::recovery::recover;
use crate::task::StoppedBy;

const MINE: &str = "echo mine > code";

/// Like [`AGENT`], and with a conversation. If it goes on in that, it writes what it was told to the
/// file `asked-<number of the task>`, and runs the script `solves` with that command in `$merge`.
const CODEX: &str = r#"
for prompt; do :; done
goes_on=
for arg; do
    if [ "$arg" = -- ]; then break; fi
    if [ "$arg" = resume ]; then goes_on=1; fi
done
number=$(git symbolic-ref --short HEAD)
number=${number#nook/}
session="0a218508-f669-482b-ad25-ea58910aeb7$number"
records="$home/.codex/sessions/2026/12/29"
mkdir -p "$records"
printf '{"type":"session_meta","id":"%s"}\n' "$session" >> "$records/rollout-1-$session.jsonl"
printf '{"type":"thread.started","thread_id":"%s"}\n' "$session"
if [ -n "$goes_on" ]; then
    printf '%s' "$prompt" >> "$home/asked-$number"
    merge=$(printf '%s\n' "$prompt" | sed -n 's/.*`\(git merge [0-9a-f]*\)`.*/\1/p')
    . "$home/solves"
    exit
fi
now="${prompt##*What the user asks for now}"
eval "${now%Nook, which started you*}"
"#;

/// How an agent solves it. What Git prints must not come before the conversation.
const SOLVES: &str = "$merge >&2 || true; echo \"both $number\" > code; git commit -qam Merge";

impl Fixture {
    /// Takes the base branch in, with `gate` as in [`Fixture::with_gate`] and `settings` before the
    /// first agent. Its agent runs the script `solves` if it is asked to solve a conflict.
    fn solving(solves: &str, gate: &str, settings: &str) -> Self {
        let fixture = Self::with_gate(gate);
        fs::remove_file(fixture.home.nook_dir().join("nook.toml")).unwrap();
        let home = fixture.home.path();
        let script = format!("#!/bin/sh\nset -eu\nhome='{}'\n{CODEX}", home.display());
        write_executable(&agent(&fixture.home), &script);
        fixture.solves(solves);
        let toml = fixture.repo.git(&["show", "main:nook.toml"]);
        let toml = toml.replace(
            "args = [\"work\", ",
            "kind = \"codex\"\nargs = [\"exec\", \"--json\", \"--sandbox\", \"workspace-write\", \
             \"--\", ",
        );
        let toml = toml.replace("[[agent]]\n", &format!("{settings}[[agent]]\n"));
        fixture.repo.write_nook_toml(&toml).commit("with Codex");
        let remote = fixture.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "main"];
        fixture.repo.git(&push);
        fixture
    }

    fn solves(&self, script: &str) {
        fs::write(self.at("solves"), script).unwrap();
    }

    fn at(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    /// Changes `code` on GitHub. Returns the commit.
    fn conflicts(&self) -> String {
        self.commit_on_github(|main| {
            main.write("code", "theirs\n");
        })
    }

    /// A script that says that it runs with the file `name`, waits for the file `go-<name>`, and then
    /// runs `script`.
    fn holds(&self, name: &str, script: &str) -> String {
        let go = format!("'{}'", self.at(&format!("go-{name}")).display());
        let wait = wait_until_exists(&go);
        format!("echo > '{}'; {wait}; {script}", self.at(name).display())
    }

    /// Waits until the script `name` of [`Self::holds`] runs.
    async fn until_held(&self, name: &str) {
        let file = self.at(name);
        let is_there = move || file.exists().then_some(()).ok_or("it does not run");
        let waited = spawn_blocking(move || wait_until(LONG, is_there));
        waited.await.unwrap();
    }

    fn go(&self, name: &str) {
        fs::write(self.at(&format!("go-{name}")), "").unwrap();
    }

    /// The task once it has stopped.
    async fn end(&self, number: u64) -> Task {
        let project = project();
        let ended = self.scheduler.wait(&project, id(number));
        timeout(LONG, ended).await.expect("it ends").unwrap()
    }

    /// Every change of the state of the task since its agent began, one after the other.
    fn changes(&self, number: u64) -> Vec<StateChanged> {
        let events = self.store().events(id(number)).unwrap().into_iter();
        let changes = events.filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
        let before = |change: &StateChanged| change.to != TaskState::Running;
        changes.skip_while(before).collect()
    }

    /// How often the agent of the task was asked.
    fn times_asked(&self, number: u64) -> usize {
        let changes = self.changes(number).into_iter();
        changes.filter(StateChanged::asks_to_solve).count()
    }

    /// How the agent of task 1 ended that was asked, if the gates ran after it.
    fn ended(&self) -> StateChanged {
        let mut changes = self.changes(1).into_iter();
        changes.find(StateChanged::asks_to_solve).unwrap();
        let ended = changes.next().unwrap();
        assert_eq!(ended.to, TaskState::Verifying, "{}", ended.reason);
        ended
    }

    /// Rejects task 1, so that it can be retried.
    async fn reject(&self) {
        let verdict = Verdict::Rejected {
            reason: "it is not solved".to_owned(),
        };
        let decided = self.scheduler.decide(project(), id(1), None, verdict);
        decided.await.unwrap();
    }

    /// What the signal about the base branch says.
    async fn said_about_base(&self, number: u64) -> Option<String> {
        let mut signals = self.details_of(number).await.signals.into_iter();
        let signal = signals.find(|signal| signal.kind == SignalKind::BaseConflict);
        signal.map(|signal| signal.detail)
    }

    /// Checks that the gates of the task ran on a commit that solves the conflict with `main`.
    #[track_caller]
    fn is_solved(&self, task: &Task, main: &str) {
        let passed = [TaskState::Passed, TaskState::NeedsReview];
        assert!(passed.contains(&task.state), "{}", task.reason);
        assert_eq!(task.update_conflict, None);
        let commit = task.commit.as_ref().unwrap();
        self.repo
            .git(&["merge-base", "--is-ancestor", main, commit]);
        let status = nook_test_support::git(&task.worktree, &["status", "--porcelain"]);
        assert_eq!(status, "");
    }

    /// Kills the daemon, and starts another one.
    async fn killed(&mut self) {
        self.scheduler.close().shutdown().await;
        self.scheduler.supervisor().shutdown().await.unwrap();
        let nook = NookDir::new(self.home.nook_dir());
        let environment = self.scheduler.0.environment.clone();
        self.scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
        let left = recover(&nook).await.unwrap();
        self.scheduler.check_again(left).await;
    }
}

/// Task 1, whose change conflicts with a commit on GitHub, and whose agent does this if it is asked
/// to solve that. Returns that commit too.
async fn asked(solves: &str) -> (Fixture, Task, String) {
    let fixture = Fixture::solving(solves, "true", "");
    let main = fixture.conflicts();
    let task = fixture.run(MINE).await;
    assert_eq!(fixture.times_asked(1), 1, "{}", task.reason);
    (fixture, task, main)
}

const CONFLICTS: &str = "the last changes of main conflict in code";
const IN_VAIN: &str = "; Nook asked its agent once, and that did not solve it";
/// How the reason ends if the gates run although the agent failed.
const NOTHING_LEFT: &str = ", and left nothing that is not committed";

#[tokio::test]
async fn the_agent_solves_it_in_its_conversation_and_the_gates_check_that_once() {
    use TaskState::{NeedsReview, Running, Verifying};
    let fixture = Fixture::solving(SOLVES, "grep -q both code && echo x >> \"$HOME/ran\"", "");
    let started = fixture.repo.head();
    let main = fixture.conflicts();

    let task = fixture.run(MINE).await;

    fixture.is_solved(&task, &main);
    let commit = task.commit.unwrap();
    let parents = fixture.parents(&commit);
    let (own, merged) = parents.split_once(' ').unwrap();
    assert_eq!((merged, &*fixture.parents(own)), (&*main, &*started));
    assert_eq!(fixture.file_at(own, "code"), "mine");
    let ran = fs::read_to_string(fixture.at("ran")).unwrap();
    assert_eq!(ran, "x\n", "the gates ran once");
    let asked = fs::read_to_string(fixture.at("asked-1")).unwrap();
    for part in [&*format!("`git merge {main}`"), "\n- code\n", "nook/1"] {
        assert!(asked.contains(part), "{part:?} is missing in {asked}");
    }

    let states: Vec<_> = fixture.changes(1).iter().map(|it| it.to).collect();
    assert_eq!(
        states,
        [Running, Verifying, Running, Verifying, NeedsReview]
    );
    let events = fixture.store().events(id(1)).unwrap();
    let is_question =
        |event: &Event| matches!(event, Event::StateChanged(it) if it.asks_to_solve());
    let at = events.iter().position(|it| is_question(&it.event)).unwrap();
    let before = &events[at - 1].event;
    assert!(matches!(before, Event::UpdateConflicted(_)), "{before:?}");

    let details = fixture.details().await;
    // Only that no hook ran in both runs. The changes are those of the task, and so is what counts as
    // its start.
    let kinds: Vec<_> = details.signals.iter().map(|it| it.kind).collect();
    assert_eq!(kinds, [SignalKind::AgentUnheard; 2]);
    assert_eq!(changed(&details), ["code"]);
    assert_eq!(start(&details), (&*main, vec![]));
    assert_eq!(details.runs, 2);
}

/// Nook commits what the agent leaves, as after a fix.
#[tokio::test]
async fn a_merge_that_the_agent_did_not_commit_is_committed_with_a_title_that_says_why() {
    let (fixture, task, main) = asked("$merge >&2 || true; echo both > code").await;

    fixture.is_solved(&task, &main);
    let commit = task.commit.unwrap();
    assert!(fixture.parents(&commit).ends_with(&format!(" {main}")));
    let subject = fixture.repo.git(&["log", "-1", "--format=%s", &commit]);
    assert!(subject.ends_with(" (conflict with main)"), "{subject}");
}

/// The commits say that it is solved. Whether that is what somebody wants, the gates and a person say.
#[tokio::test]
async fn whoever_throws_one_side_away_has_solved_it() {
    let one_side = "$merge >&2 || true; git checkout -q --ours code";
    // Without a commit, Git still has the file as unmerged. Nook commits it.
    for solves in [&*format!("{one_side}; git commit -qam Merge"), one_side] {
        let (fixture, task, main) = asked(solves).await;

        fixture.is_solved(&task, &main);
        assert_eq!(fixture.file_at("nook/1", "code"), "mine", "{solves}");
    }
}

#[tokio::test]
async fn markers_that_the_agent_leaves_need_a_person_and_a_fix_solves_them_there() {
    let (fixture, task, main) = asked("$merge >&2 || true").await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let commit = task.commit.clone().unwrap();
    assert!(fixture.parents(&commit).ends_with(&format!(" {main}")));
    let code = fixture.file_at(&commit, "code");
    assert!(code.contains("<<<<<<< ") && code.contains("mine"), "{code}");
    let conflict = task.base_conflict().unwrap();
    assert!(conflict.is_merged);
    assert_eq!(conflict.files, ["code"]);
    let says = "the last changes of main are merged, but not solved in code";
    let expected = Some(format!("{says}{IN_VAIN}"));
    assert_eq!(fixture.said_about_base(1).await, expected);

    let plan = fixture.scheduler.plan_fix(project(), id(1), 0);
    let plan = plan.await.unwrap();
    let fault = Fault::BaseConflict {
        base: "main".to_owned(),
    };
    assert_eq!(plan.faults(), [fault]);
    assert!(plan.prompt.contains("do not merge again"));
    assert!(!plan.prompt.contains("`git merge"), "{}", plan.prompt);
    let (faults, script) = (plan.faults(), "echo both > code".to_owned());
    let fix = { &fixture.scheduler }.fix(project(), id(1), faults, script, 0, None);
    fix.await.unwrap();
    let task = fixture.end(1).await;

    fixture.is_solved(&task, &main);
    assert_eq!(fixture.said_about_base(1).await, None);
    assert_eq!(fixture.times_asked(1), 1);
}

/// Its files are those of the last commit then. Without a commit, `main` would count as taken in
/// although the branch does not have it, and the next commit would bring it in without a word.
#[tokio::test]
async fn a_merge_that_changes_no_file_is_committed_too() {
    let solves = "$merge >&2 || true; git checkout -q --ours code; git add code";
    let (fixture, task, main) = asked(solves).await;

    fixture.is_solved(&task, &main);
    let commit = task.commit.unwrap();
    let parents = fixture.parents(&commit);
    let (own, merged) = parents.split_once(' ').expect("it is a merge");
    assert_eq!(merged, main);
    let changed = ["diff", "--name-only", own, &commit];
    assert_eq!(fixture.repo.git(&changed), "");
}

/// Git writes no markers then, and leaves the file as the task had it.
#[tokio::test]
async fn a_deleted_file_that_nobody_decided_about_needs_a_person_also_after_the_next_run() {
    let fixture = Fixture::solving("$merge >&2 || true", "true", "");
    let main = fixture.commit_on_github(|main| {
        main.delete("code");
    });
    let task = fixture.run(MINE).await;
    let says = "the last changes of main are merged, but not solved in code";
    let expected = Some(format!("{says}{IN_VAIN}"));
    assert_eq!(fixture.said_about_base(1).await, expected);
    let parents = fixture.parents(&task.commit.unwrap());
    assert!(parents.ends_with(&format!(" {main}")), "{parents}");

    let retry = async |script: &str| {
        let script = Some(script.to_owned());
        let retried = fixture.scheduler.retry(project(), id(1), script, None);
        retried.await.unwrap();
        fixture.end(1).await
    };
    let newer = fixture.commit_on_github(|main| {
        main.write("newer", "x\n");
    });
    fixture.reject().await;
    let task = retry("echo x > other").await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(fixture.said_about_base(1).await.as_deref(), Some(says));
    let parents = fixture.parents(&task.commit.unwrap());
    assert!(
        !parents.contains(' '),
        "nothing is merged on top: {parents}"
    );

    fixture.reject().await;
    let task = retry("git rm -q code").await;
    fixture.is_solved(&task, &main);
    let parents = fixture.parents(&task.commit.unwrap());
    assert!(parents.ends_with(&format!(" {newer}")), "{parents}");
}

#[tokio::test]
async fn the_gates_run_if_the_agent_does_not_know_its_conversation_anymore() {
    let solves = "echo \"no rollout found for thread id $session\" >&2; exit 1";
    let (fixture, task, _) = asked(solves).await;

    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let expected = Some(format!("{CONFLICTS}{IN_VAIN}"));
    assert_eq!(fixture.said_about_base(1).await, expected);
    // Nobody is asked whether to begin anew, and what the user wrote is for the next agent.
    let ended = fixture.ended();
    let says = "Codex does not know its last conversation anymore";
    assert_eq!(
        (&*ended.reason, ended.unused),
        (says, Some(Unused::NotStarted))
    );
}

/// The gates run on what is there, and nobody asks a second time.
#[tokio::test]
async fn what_does_not_have_the_merge_needs_a_person_and_the_reason_says_that_the_agent_was_asked()
{
    let commits = "echo x > other; git add other; git commit -qm other";
    let aborts = "$merge >&2 || true; git merge --abort";
    for (solves, has_commit, has_failed) in [
        ("true", false, false),
        (aborts, false, false),
        (commits, true, false),
        ("exit 1", false, true),
        // Nook commits that, and it is no merge.
        ("echo x > other", false, false),
    ] {
        let (fixture, task, _) = asked(solves).await;

        assert_eq!(
            task.state,
            TaskState::NeedsReview,
            "{solves}: {}",
            task.reason
        );
        let own = task.commit.clone().unwrap();
        assert_eq!(fixture.head_of(1), own, "{solves}");
        let subject = fixture.repo.git(&["log", "-1", "--format=%s", &own]);
        assert_eq!(subject == "other", has_commit, "{solves}: {subject}");
        assert!(!subject.contains("conflict with"), "{solves}: {subject}");
        assert_eq!(fixture.file_at(&own, "code"), "mine", "{solves}");
        assert!(!task.base_conflict().unwrap().is_merged, "{solves}");
        let expected = Some(format!("{CONFLICTS}{IN_VAIN}"));
        assert_eq!(fixture.said_about_base(1).await, expected, "{solves}");
        let ended = fixture.ended().reason;
        assert_eq!(ended.ends_with(NOTHING_LEFT), has_failed, "{ended}");
    }
}

#[tokio::test]
async fn an_agent_that_fails_after_its_commit_has_solved_it() {
    let (fixture, task, main) = asked(&format!("{SOLVES}; exit 1")).await;

    fixture.is_solved(&task, &main);
    let ended = fixture.ended().reason;
    assert!(ended.ends_with(NOTHING_LEFT), "{ended}");
}

/// The end that was kept first says that the task is over. If the store fails for a moment during the
/// gates, nothing would run them anymore, and a stop would count as a failure of the project.
#[tokio::test]
async fn once_the_gates_run_nothing_says_anymore_that_the_agent_failed() {
    let fixture = Fixture::solving(&format!("{SOLVES}; exit 1"), "sh \"$HOME/gate.sh\"", "");
    let gate = fixture.holds("gate", "true");
    fs::write(fixture.at("gate.sh"), gate).unwrap();
    fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("gate").await;

    let kept = fixture.store().kept(id(1)).unwrap().ended;
    assert_eq!(kept.map(|ended| ended.to), Some(TaskState::Verifying));
    fixture.scheduler.stop(&project(), id(1)).await.unwrap();

    let task = fixture.end(1).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!(fixture.changes(1).last().unwrap().run_end, None);
}

/// It began to make its commits anew, so only a part of what was there is on the branch.
#[tokio::test]
async fn an_agent_that_fails_after_it_took_its_commits_away_leaves_that_to_a_person() {
    let anew = "git reset -q --hard \"${merge#git merge }\"; echo x > part; git add part; \
                git commit -qm part; exit 1";
    let (fixture, task, _) = asked(anew).await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    // What it had made is still recorded, so a person can get it back.
    assert_eq!(fixture.file_at(&task.commit.unwrap(), "code"), "mine");
}

/// Otherwise the gates would run what a process of the first agent, or somebody else, has set there.
#[tokio::test]
async fn a_setting_that_changes_before_the_agent_is_asked_ends_the_task() {
    let fixture = Fixture::solving(SOLVES, "true", "");
    fixture.conflicts();

    let task = fixture
        .run_while("git config core.hooksPath elsewhere")
        .await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("core.hookspath"), "{}", task.reason);
    // It is the end that a changed setting has in every run, and not one of the agent.
    let last = fixture.changes(1).pop().unwrap();
    let settings = Some(StoppedBy::GitSettings);
    assert_eq!(
        (last.from, last.stopped_by),
        (TaskState::Verifying, settings)
    );
    assert!(!fixture.at("asked-1").exists(), "no agent started");
}

/// Nobody knows whether it is done, so nothing commits it and nothing removes it.
#[tokio::test]
async fn what_an_agent_that_fails_leaves_without_a_commit_stays_for_a_person() {
    let unknown = "echo half > code; echo \"no rollout found for thread id $session\" >&2; exit 1";
    for (solves, status) in [
        ("echo half > code; exit 1", "M code"),
        // It says that it does not know its conversation, and has done something all the same.
        (unknown, "M code"),
        ("$merge >&2 || true; exit 1", "AA code"),
        // The files are those of the last commit, but the merge is still open.
        (
            "$merge >&2 || true; git checkout -q --ours code; git add code; exit 1",
            "",
        ),
    ] {
        let (fixture, task, _) = asked(solves).await;

        assert_eq!(task.state, TaskState::Error, "{solves}: {}", task.reason);
        let why = if solves == unknown {
            "does not know its last conversation"
        } else {
            "exited with code 1"
        };
        assert!(task.reason.contains(why), "{}", task.reason);
        let git = |args: &[&str]| nook_test_support::git(&task.worktree, args);
        let left = git(&["status", "--porcelain"]);
        assert_eq!(left.replace('U', "A").trim(), status, "{solves}");
        // What it made before is still its commit.
        assert_eq!(task.commit, Some(fixture.head_of(1)), "{solves}");
        assert_eq!(fixture.file_at("nook/1", "code"), "mine", "{solves}");
        assert!(task.base_conflict().is_some());
    }
}

#[tokio::test]
async fn an_agent_that_switches_the_branch_is_an_error_as_in_every_run() {
    let (fixture, task, _) = asked("git checkout -q -b other").await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert_eq!(fixture.file_at("nook/1", "code"), "mine");
}

/// The gates can run, because nothing of it is half done.
#[tokio::test]
async fn an_agent_that_does_not_end_is_stopped_at_its_limit() {
    let fixture = Fixture::solving("", "true", "");
    fixture.solves(&fixture.holds("solving", ":"));
    fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;

    pause();
    // No agent may work longer than this if the settings say nothing.
    advance(Duration::from_hours(24)).await;
    resume();

    let task = fixture.end(1).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let ended = fixture.ended().reason;
    assert!(ended.ends_with(NOTHING_LEFT), "{ended}");
    let expected = Some(format!("{CONFLICTS}{IN_VAIN}"));
    assert_eq!(fixture.said_about_base(1).await, expected);
}

/// A run that a person begins can ask again, and one of Nook cannot.
#[tokio::test]
async fn a_stop_ends_the_agent_and_a_retry_by_a_person_asks_again() {
    let fixture = Fixture::solving("", "true", "");
    fixture.solves(&fixture.holds("solving", ":"));
    let main = fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;

    fixture.scheduler.stop(&project(), id(1)).await.unwrap();

    let task = fixture.end(1).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    assert!(task.reason.contains("by the user"), "{}", task.reason);
    assert_eq!(fixture.file_at("nook/1", "code"), "mine");

    fixture.solves(SOLVES);
    let task = fixture.retried(1).await;
    fixture.is_solved(&task, &main);
    assert_eq!(fixture.times_asked(1), 2);
}

/// Otherwise a base branch that moves all the time would keep the task from its gates.
#[tokio::test]
async fn the_base_branch_is_not_taken_in_again_if_it_moves_while_the_agent_solves() {
    let fixture = Fixture::solving("", "test ! -e later", "");
    fixture.solves(&fixture.holds("solving", SOLVES));
    let main = fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;
    let later = fixture.commit_on_github(|main| {
        main.write("later", "theirs\n").write("code", "again\n");
    });
    fixture.go("solving");

    let task = fixture.end(1).await;

    fixture.is_solved(&task, &main);
    let parents = fixture.parents(&task.commit.unwrap());
    assert!(!parents.contains(&later), "{parents}");
    assert_eq!(fixture.times_asked(1), 1);
}

#[tokio::test]
async fn a_person_can_solve_it_while_the_agent_works() {
    let fixture = Fixture::solving("", "true", "");
    fixture.solves(&fixture.holds("solving", ":"));
    let main = fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;
    let worktree = fixture.task().worktree;
    let git = |args: &[&str]| nook_test_support::git(&worktree, args);
    git(&["merge", "-q", "--strategy-option=ours", "-m", "mine", &main]);
    let theirs = git(&["rev-parse", "HEAD"]);
    fixture.go("solving");

    let task = fixture.end(1).await;

    fixture.is_solved(&task, &main);
    assert_eq!(task.commit, Some(theirs));
}

/// No lock of the project and no turn of the gate is held meanwhile, or the second one would wait.
#[tokio::test]
async fn another_task_gets_through_its_exclusive_gate_while_the_agent_solves() {
    let fixture = Fixture::solving("", "true", "");
    exclusive(&fixture, 10);
    fixture.solves(&fixture.holds("solving", SOLVES));
    let main = fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;

    fixture.request_after(&[], "echo two > two").await;
    let second = fixture.end(2).await;

    assert_eq!(fixture.task().state, TaskState::Running);
    fixture.is_solved(&second, &main);
    fixture.go("solving");
    fixture.is_solved(&fixture.end(1).await, &main);
}

/// Lets only one gate run at a time, and this many tasks.
fn exclusive(fixture: &Fixture, slots: usize) {
    let toml = fixture.repo.git(&["show", "main:nook.toml"]);
    let toml = toml.replace("max_parallel = 10", &format!("max_parallel = {slots}"));
    let toml = toml.replace("[[gate]]\n", "[[gate]]\nexclusive = true\n");
    fixture.repo.write_nook_toml(&toml).commit("one at a time");
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
}

/// The agent keeps the slot, so the next task only begins once the first one has ended.
#[tokio::test]
async fn three_tasks_that_all_conflict_end_one_after_the_other_in_one_slot() {
    let fixture = Fixture::solving("", "true", "");
    exclusive(&fixture, 1);
    fixture.solves(&fixture.holds("solving", SOLVES));
    let main = fixture.conflicts();
    for script in ["echo 1 > code", "echo 2 > code", "echo 3 > code"] {
        fixture.request_after(&[], script).await;
    }
    fixture.until_held("solving").await;
    let states = || [2, 3].map(|number| fixture.store().task(id(number)).unwrap().state);
    assert_eq!(states(), [TaskState::Queued; 2]);
    fixture.go("solving");

    for number in [1, 2, 3] {
        fixture.is_solved(&fixture.end(number).await, &main);
        assert_eq!(fixture.times_asked(number), 1, "{number}");
        let code = fixture.file_at(&format!("nook/{number}"), "code");
        assert_eq!(code, format!("both {number}"));
        // It never went back to the queue.
        let changes = fixture.changes(number);
        assert!(changes.iter().all(|it| it.to != TaskState::Queued));
    }
}

/// Lets as many tasks as there are in `order` change the same file at once, and their agents end in
/// this order. Each one is merged before the next one ends, which conflicts with it then.
async fn merged_in(order: &[u64]) {
    let mut fixture = Fixture::solving(SOLVES, "true", "");
    exclusive(&fixture, 10);
    for number in 1..=order.len() {
        let name = format!("works-{number}");
        let script = fixture.holds(&name, &format!("echo {number} > code"));
        fixture.request_after(&[], &script).await;
        fixture.until_held(&name).await;
    }
    for (at, &number) in order.iter().enumerate() {
        fixture.go(&format!("works-{number}"));
        let task = fixture.end(number).await;
        let main = fixture.github.branch("main").unwrap();
        fixture.is_solved(&task, &main);
        assert_eq!(fixture.times_asked(number), at.min(1), "{order:?} {number}");
        fixture.approve(number).await;
        fixture.push(id(number)).await;
        let pull_request = fixture.store().task(id(number)).unwrap().pull_request;
        let pull_request = pull_request.unwrap().number;
        fixture.github.merge(pull_request, Merge::Commit);
        fixture.round().await;
    }
    let last = order.last().unwrap();
    let main = fixture.github.branch("main").unwrap();
    let code = ["show", &format!("{main}:code")];
    let code = nook_test_support::git(&fixture.github.repository(), &code);
    assert_eq!(code, format!("both {last}"), "{order:?}");
}

#[tokio::test]
async fn two_tasks_that_conflict_with_each_other_end_in_each_order() {
    for order in [[1, 2], [2, 1]] {
        merged_in(&order).await;
    }
}

#[tokio::test]
async fn three_tasks_that_conflict_with_each_other_end_from_the_first_to_the_last() {
    merged_in(&[1, 2, 3]).await;
}

#[tokio::test]
async fn three_tasks_that_conflict_with_each_other_end_from_the_last_to_the_first() {
    merged_in(&[3, 2, 1]).await;
}

#[tokio::test]
async fn three_tasks_that_conflict_with_each_other_end_with_the_first_in_the_middle() {
    merged_in(&[2, 1, 3]).await;
}

/// As in a fix: the task is an Error, what the agent left stays, and a person says how it goes on.
#[tokio::test]
async fn a_daemon_that_is_killed_while_the_agent_works_leaves_everything_to_a_person() {
    let mut fixture = Fixture::solving("", "true", "");
    let merges = "$merge >&2 || true; echo half > code; ";
    fixture.solves(&(merges.to_owned() + &fixture.holds("solving", ":")));
    let main = fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("solving").await;

    fixture.killed().await;

    let task = fixture.end(1).await;
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let code = fs::read_to_string(task.worktree.join("code")).unwrap();
    assert_eq!(code, "half\n");
    assert_eq!(fixture.file_at("nook/1", "code"), "mine");
    assert_eq!(task.commit, Some(fixture.head_of(1)));
    assert_eq!(fixture.times_asked(1), 1);

    // Its agent finishes the merge that is there, and what it makes counts.
    let retried =
        { &fixture.scheduler }.retry(project(), id(1), Some("echo both > code".to_owned()), None);
    retried.await.unwrap();
    fixture.is_solved(&fixture.end(1).await, &main);
}

#[tokio::test]
async fn a_daemon_that_is_killed_during_the_gates_after_the_agent_solved_it_lets_them_run_again() {
    let mut fixture = Fixture::solving(SOLVES, "sh \"$HOME/gate.sh\"", "");
    // The first time, it does not end.
    let gate = fixture.holds("gate", "true");
    fs::write(fixture.at("gate.sh"), gate).unwrap();
    let main = fixture.conflicts();
    fixture.request_after(&[], MINE).await;
    fixture.until_held("gate").await;
    let before = fixture.task();
    assert_eq!(before.state, TaskState::Verifying);
    fixture.go("gate");

    fixture.killed().await;

    let task = fixture.end(1).await;
    fixture.is_solved(&task, &main);
    assert_eq!(task.commit, before.commit);
    assert_eq!(fixture.times_asked(1), 1);
}

/// Otherwise the task would be where it was before that retry, and what the retry made would be hidden.
#[tokio::test]
async fn in_a_retry_of_nook_only_an_agent_that_is_not_to_solve_it_gives_way_to_a_person() {
    let retried = [
        (TaskState::Failed, Trigger::AutoRetry),
        (TaskState::Preparing, Trigger::PreparationSucceeded),
    ];
    let asked = [
        (TaskState::Running, Trigger::AgentSucceeded),
        (TaskState::Verifying, Trigger::ConflictToSolve),
    ];
    for (asked, state) in [
        (&asked[..0], TaskState::Failed),
        (&asked[..], TaskState::Running),
    ] {
        let fixture = Fixture::with_gate("false");
        let task = fixture.run(MINE).await;
        assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
        let mut store = fixture.store();
        for &(from, trigger) in retried.iter().chain(asked) {
            let change = StateChanged::new(from, trigger, "goes on".to_owned());
            store.change_state(id(1), change.unwrap()).unwrap();
        }
        fs::write(task.worktree.join("added"), "by hand\n").unwrap();
        let git = |args: &[&str]| nook_test_support::git(&task.worktree, args);
        git(&["add", "added"]);
        git(&["commit", "-qm", "by hand"]);

        let may = ensure_may_start(&mut store, fixture.repo.path(), "main", id(1)).await;

        assert_eq!(may.is_ok(), state == TaskState::Running, "{may:?}");
        assert_eq!(fixture.task().state, state);
    }
}

/// No agent starts in it, and the reason is there once a person starts the project again.
#[tokio::test]
async fn in_a_stopped_project_the_agent_is_not_asked_and_the_gates_wait() {
    let fixture = Fixture::solving(SOLVES, "true", "");
    fixture.conflicts();
    let work = fixture.holds("works", MINE);
    fixture.request_after(&[], &work).await;
    fixture.until_held("works").await;
    let scheduler = &fixture.scheduler;
    // The agents that run may go on.
    let stop = scheduler.stop_project(project(), None, false);
    stop.await.unwrap();
    fixture.go("works");
    let store = fixture.store();
    let recorded = move || {
        let task = store.task(id(1)).unwrap();
        task.base_conflict().cloned().ok_or(task.state)
    };
    let conflict: UpdateConflict = spawn_blocking(move || wait_until(LONG, recorded))
        .await
        .unwrap();
    assert_eq!(
        conflict.not_asked.as_deref(),
        Some("the project is stopped")
    );
    assert_eq!(fixture.task().state, TaskState::Verifying);

    scheduler.start_project(project()).await.unwrap();

    let task = fixture.end(1).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    assert_eq!(fixture.times_asked(1), 0);
    let says = "; its agent could not be asked to solve that: the project is stopped";
    let expected = Some(format!("{CONFLICTS}{says}"));
    assert_eq!(fixture.said_about_base(1).await, expected);
}
