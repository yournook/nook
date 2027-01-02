//! GitHub merges only what is up to date with the base branch. These tests protect
//! `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`. Which task is next is tested where
//! it is decided, in `nook-protocol`.

use nook_protocol::cause::CauseKind;
use nook_protocol::pull_request::{BaseRow, BaseTurn};

use super::*;
use crate::run::recovery::recover;

const MINE: &str = "echo mine > code";

impl Fixture {
    /// Task 1 passed and has a pull request that only a person merges.
    async fn to_merge_by_a_person(script: &str) -> Self {
        let fixture = Self::with_pull_request(script).await;
        fixture.pass_on_github(1);
        fixture.require_up_to_date();
        fixture
    }

    /// Nook brings it in then. Before, no task takes it in by itself.
    fn require_up_to_date(&self) {
        let path = self.home.nook_dir().join("nook.toml");
        let settings = fs::read_to_string(&path).unwrap();
        fs::write(path, settings.replace("take_in_base = false", "")).unwrap();
        self.github.require_up_to_date();
    }

    fn pass_on_github(&self, number: u64) {
        self.github.set_checks(number, &[("test", Some("SUCCESS"))]);
        let long_ago = "recorded_at = recorded_at - 180000 WHERE kind = 'pull_request_recorded'";
        update_events(&self.database(), long_ago);
    }

    fn others_merge(&self, file: &str) -> String {
        self.commit_on_github(|main| {
            main.write(file, "theirs\n");
        })
    }

    async fn over(&self, number: u64) -> Task {
        self.scheduler.wait(&project(), id(number)).await.unwrap()
    }

    /// As the daemon does by itself once a run has ended.
    async fn push_by_itself(&self, number: u64) {
        let to_push = self.scheduler.tasks_to_push_of(&project()).unwrap();
        assert_eq!(to_push, [id(number)]);
        let push = move |this: &Scheduler| this.push_unasked(&project(), id(number));
        self.scheduler.blocking(push).await;
        let task = self.store().task(id(number)).unwrap();
        assert_eq!(task.push_failed, None);
        assert_eq!(self.github.branch(&format!("nook/{number}")), task.commit);
    }

    fn of(&self, number: u64) -> Task {
        self.store().task(id(number)).unwrap()
    }

    fn times(&self, number: u64) -> u32 {
        let tasks = self.store().tasks().unwrap();
        let of_all = BaseRow {
            project_is_stopped: false,
            nook_brings_it_in: true,
            now: SystemTime::now(),
        };
        let said = self.of(number).up_to_date(&tasks, of_all);
        said.map_or(0, |it| it.times)
    }

    /// The next round does nothing either.
    #[track_caller]
    fn was_left_alone(&self, before: &Task) {
        let now = self.task();
        assert_eq!((now.runs, &now.commit), (before.runs, &before.commit));
        assert_eq!(now.state, TaskState::Passed);
    }
}

#[tokio::test]
async fn a_task_gets_from_ready_to_merged_without_a_visit_to_github() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.require_up_to_date();
    let own = fixture.task().commit.unwrap();
    let main = fixture.others_merge("new");

    fixture.round().await;
    let task = fixture.over(1).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let merged = task.commit.unwrap();
    assert_eq!(fixture.parents(&merged), format!("{own} {main}"));
    assert_eq!(fixture.github.branch("nook/1").unwrap(), own);
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.github.merge_tries(), 0);
    fixture.pass_on_github(1);
    fixture.round().await;
    fixture.assert_merged_once("it is up to date");
}

#[tokio::test]
async fn it_is_done_also_if_a_person_merges() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    let main = fixture.others_merge("new");

    fixture.round().await;
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.push_by_itself(1).await;
    fixture.pass_on_github(1);
    fixture.round().await;

    assert_eq!(fixture.readiness(), "✓ ready to merge");
    let merged = fixture.task().commit.unwrap();
    assert!(fixture.parents(&merged).ends_with(&main));
    let before = fixture.task();
    fixture.round().await;
    fixture.was_left_alone(&before);
}

/// Otherwise GitHub would run the checks of all of them for each merge.
#[tokio::test]
async fn only_the_next_one_gets_the_base_branch() {
    let mut fixture = Fixture::with_two().await;
    for number in [1, 2] {
        fixture.push(id(number)).await;
        fixture.pass_on_github(number);
    }
    fixture.require_up_to_date();
    fixture.others_merge("new");

    fixture.round().await;
    assert_eq!(fixture.over(1).await.state, TaskState::Passed);
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!((fixture.times(1), fixture.times(2)), (1, 0));
    }
    let turn = fixture.details_of(2).await.up_to_date.unwrap().turn;
    assert!(matches!(
        turn,
        Some(BaseTurn::After { task, since: Some(_) }) if task == id(1)
    ));
    fixture.push_by_itself(1).await;
    fixture.pass_on_github(1);
    fixture.round().await;
    assert_eq!(fixture.times(2), 0);

    fixture.github.merge(1, Merge::Squash);
    fixture.round().await;
    fixture.over(2).await;
    assert_eq!(fixture.times(2), 1);
}

#[tokio::test]
async fn a_base_branch_that_moves_again_is_brought_in_again_and_counted() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    for (times, file) in [(1, "one"), (2, "two"), (3, "three")] {
        let main = fixture.others_merge(file);
        fixture.round().await;
        let task = fixture.over(1).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert!(fixture.parents(&task.commit.unwrap()).ends_with(&main));
        assert_eq!(fixture.times(1), times);
        fixture.push_by_itself(1).await;
        fixture.pass_on_github(1);
    }
    let said = fixture
        .details()
        .await
        .up_to_date
        .unwrap()
        .describe(SystemTime::now());
    assert!(said.starts_with("nook brought main in 3 times"), "{said}");
}

/// GitHub would run the checks for a commit that it cannot merge.
#[tokio::test]
async fn a_base_branch_that_moves_while_the_gates_run_is_brought_in_before_the_push() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    let own = fixture.task().commit;
    let push = |this: &Scheduler| this.push_unasked(&project(), id(1));
    fixture.others_merge("one");
    fixture.round().await;
    let newest = fixture.others_merge("two");
    let first = fixture.over(1).await.commit.unwrap();
    fixture.scheduler.blocking(push).await;
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let second = task.commit.unwrap();
    assert_eq!(fixture.parents(&second), format!("{first} {newest}"));
    assert_eq!(
        fixture.github.branch("nook/1"),
        own,
        "nothing is pushed yet"
    );
    assert_eq!(fixture.times(1), 2);
    fixture.push_by_itself(1).await;
}

/// The next round finds out what is wrong, and the person hears it from there.
#[tokio::test]
async fn what_passed_is_pushed_if_the_newest_base_branch_cannot_be_brought_in() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    fixture.round().await;
    fixture.others_merge("code");
    fixture.over(1).await;
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.times(1), 1);
}

/// The queue brings the pull request up to date.
#[tokio::test]
async fn a_merge_queue_that_is_new_ends_it_before_the_push() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("one");
    fixture.round().await;
    fixture.over(1).await;
    fixture.github.have_merge_queue();
    fixture.round().await;
    fixture.others_merge("two");
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.times(1), 1);
}

/// GitHub has not seen the conflict when it says that the pull request is behind.
#[tokio::test]
async fn a_conflict_needs_the_person_and_is_not_tried_again() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let before = fixture.task();
    fixture
        .round_with_change(1, async |it| {
            it.others_merge("code");
        })
        .await;

    fixture.was_left_alone(&before);
    let failed = fixture.task().push_failed.unwrap();
    assert_eq!(failed.detail, "it conflicts in code");
    let kinds = |task: &Task| -> Vec<_> { task.causes().iter().map(|it| it.kind).collect() };
    assert_eq!(kinds(&fixture.task()), [CauseKind::BaseFailed]);

    for _ in 0..2 {
        let asked = fixture.github.rule_questions();
        fixture.round().await;
        assert_eq!(fixture.github.rule_questions(), asked);
        fixture.was_left_alone(&before);
        // Now GitHub says it too, and one cause is enough for the person.
        assert_eq!(kinds(&fixture.task()), [CauseKind::PullRequestConflict]);
    }
}

#[tokio::test]
async fn a_gate_that_fails_on_the_merge_needs_the_person_and_nothing_is_pushed() {
    let mut fixture = Fixture::with_gate("test ! -e new");
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    let own = fixture.task().commit;
    fixture.others_merge("new");

    fixture.round().await;
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    assert_eq!(fixture.scheduler.tasks_to_push_of(&project()).unwrap(), []);

    fixture.others_merge("more");
    fixture.round().await;
    let now = fixture.task();
    assert_eq!((now.state, now.runs), (task.state, task.runs));
    assert_eq!(fixture.github.branch("nook/1"), own);
}

#[tokio::test]
async fn nothing_is_brought_in_with_a_merge_queue_or_without_the_rule() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let before = fixture.task();
    fixture.github.say_of_the_rule(Some(false));
    fixture.round().await;
    assert_eq!(fixture.github.rule_questions(), ["main"]);
    fixture.was_left_alone(&before);
    assert_eq!(fixture.task().push_failed, None);

    fixture.github.say_of_the_rule(Some(true));
    fixture.github.have_merge_queue();
    fixture.round().await;
    assert_eq!(fixture.github.rule_questions(), ["main"]);
    fixture.was_left_alone(&before);
}

#[tokio::test]
async fn a_rule_that_nobody_may_read_is_not_a_missing_one() {
    for refused in [None, Some("gh: Resource not accessible by integration")] {
        let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
        fixture.github.say_of_the_rule(None);
        fixture.github.fail_rule_questions(refused);
        fixture.others_merge("new");
        fixture.round().await;
        fixture.over(1).await;
        assert_eq!(fixture.times(1), 1, "{refused:?}");
    }
}

#[tokio::test]
async fn without_a_connection_it_is_tried_again_and_nobody_is_told() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let before = fixture.task();
    let offline = "echo 'ssh: connect to host github.com port 22: Connection refused' >&2; \
                   exit 255";
    for cut_off in ["the question", "the branch", "the limit"] {
        match cut_off {
            "the question" => {
                let why = "error connecting to api.github.com";
                fixture.github.fail_rule_questions(Some(why));
            }
            "the branch" => fixture.connect_with(offline),
            _ => {
                let why = "gh: API rate limit exceeded for user ID 1.";
                fixture.github.fail_rule_questions(Some(why));
            }
        }
        fixture.round().await;
        fixture.was_left_alone(&before);
        assert_eq!(fixture.task().push_failed, None, "{cut_off}");
        fixture.github = FakeGitHub::at(fixture.home.path());
        fixture.github.fail_rule_questions(None);
    }
    // The first one is the pause after the limit.
    fixture.round().await;
    fixture.was_left_alone(&before);
    fixture.round().await;
    fixture.over(1).await;
    assert_eq!(fixture.times(1), 1);
}

/// What came in from the base branch is not new work of the agent.
#[tokio::test]
async fn an_approval_stays_for_what_the_person_saw() {
    let mut fixture = Fixture::with_gate("true");
    let task = fixture.run("echo mine > code; echo mine > guarded").await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    fixture.approve(1).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    for (times, file) in [(1, "one"), (2, "two")] {
        fixture.others_merge(file);
        fixture.round().await;
        let task = fixture.over(1).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        assert_eq!(fixture.times(1), times);
        let says = "every check passed, and a person approved the same changes before";
        assert_eq!(task.reason, says);
        // They are still there for who looks.
        let signals = fixture.details().await.signals.into_iter();
        let kinds: Vec<_> = signals.map(|signal| signal.kind).collect();
        assert_eq!(kinds, [SignalKind::ProtectedFileChanged]);
        fixture.push_by_itself(1).await;
        fixture.pass_on_github(1);
    }

    fixture
        .change_the_first_to_review("echo more > guarded")
        .await;
}

impl Fixture {
    async fn change_the_first_to_review(&self, line: &str) {
        self.talk().await;
        let task = self.say(line).await;
        assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
        assert!(!task.has_base_as_commit());
        assert_eq!(self.times(1), 0);
    }
}

/// The place of a signal is another one then, and it says the same.
#[tokio::test]
async fn an_approval_stays_if_others_add_lines_above_it() {
    const OTHERS: &str = "pub fn two() -> u8 {\n    2\n}\n\n";
    const TEST: &str = "pub fn one() -> u8 {\n    1\n}\n\n#[test]\nfn is_one() {\n    \
                        assert_eq!(one(), 1);\n}\n";
    let mut fixture = Fixture::with_gate("true");
    fixture.repo.write("src/one.rs", TEST).commit("a test");
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    let task = fixture.run("sed -i.old 's/#.test./&#[ignore]/' src/one.rs; rm src/one.rs.old");
    let task = task.await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let lines = async |it: &Fixture| -> Vec<_> {
        let signals = it.details().await.signals.into_iter();
        signals.map(|it| it.subject.unwrap().to_string()).collect()
    };
    let before = lines(&fixture).await;
    fixture.approve(1).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    fixture.commit_on_github(|main| {
        main.write("src/one.rs", format!("{OTHERS}{TEST}"));
    });

    fixture.round().await;
    let task = fixture.over(1).await;
    assert_eq!(fixture.times(1), 1);
    assert_ne!(lines(&fixture).await, before);
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

/// What was approved can be wrong with the changes of another task. Protects
/// `docs/task-model.md#when-an-earlier-task-changes`.
#[tokio::test]
async fn an_approval_is_asked_for_again_if_an_earlier_task_changed() {
    let fixture = Fixture::with_first().await;
    let second = fixture.request_after(&[1], "echo mine > guarded").await;
    let task = fixture.over(second.get()).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let before = fixture.details_of(2).await.signals;
    fixture.approve(2).await;
    fixture.change_the_first("echo more > more").await;

    fixture.scheduler.update(project(), second).await.unwrap();
    let task = fixture.over(2).await;
    assert!(!task.has_base_as_commit());
    assert_eq!(fixture.details_of(2).await.signals, before);
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
}

#[tokio::test]
async fn it_is_pushed_although_the_first_push_was_left_to_the_person() {
    let mut fixture = Fixture::new();
    let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    let settings = format!("{settings}[pull_request]\nauto = false\n");
    fixture.repo.write_nook_toml(&settings);
    fixture.repo.commit("push nothing");
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    fixture.run(MINE).await;
    assert_eq!(fixture.scheduler.tasks_to_push_of(&project()).unwrap(), []);
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    fixture.others_merge("new");

    fixture.round().await;
    fixture.over(1).await;
    fixture.push_by_itself(1).await;
}

#[tokio::test]
async fn a_person_can_have_it_done_before_it_is_the_turn_of_the_task() {
    let mut fixture = Fixture::with_two().await;
    for number in [1, 2] {
        fixture.push(id(number)).await;
        fixture.pass_on_github(number);
    }
    let refused = fixture.scheduler.update(project(), id(1)).await;
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("no pull request that only lacks"),
        "{refused}"
    );

    fixture.require_up_to_date();
    fixture.others_merge("new");
    fixture.round().await;
    fixture.over(1).await;
    assert_eq!((fixture.times(1), fixture.times(2)), (1, 0));
    fixture.scheduler.update(project(), id(2)).await.unwrap();
    let task = fixture.over(2).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.times(2), 1);
}

#[tokio::test]
async fn a_person_can_have_it_tried_again_after_a_failure() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let conflict = async |it: &Fixture| {
        it.others_merge("code");
    };
    fixture.round_with_change(1, conflict).await;
    assert!(fixture.task().push_failed.is_some());
    fixture.commit_on_github(|main| {
        main.write("code", "base\n");
    });
    let before = fixture.task();
    fixture.round().await;
    fixture.was_left_alone(&before);
    assert!(fixture.task().push_failed.is_some());

    fixture.scheduler.update(project(), id(1)).await.unwrap();
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(task.causes(), []);
    fixture.push_by_itself(1).await;
}

/// Otherwise the merge would take them away.
#[tokio::test]
async fn commits_that_only_this_clone_has_leave_it_to_the_person() {
    let mut fixture = Fixture::new();
    fixture.repo.write("local", "x\n").commit("only here");
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    fixture.others_merge("new");
    let before = fixture.task();

    fixture.round().await;
    fixture.was_left_alone(&before);
    let failed = fixture.task().push_failed.unwrap();
    let says = "main on GitHub lacks commits that the task started from";
    assert_eq!(failed.detail, says);
}

/// The rule is about the branch that the pull request goes into, whatever `main` has.
#[tokio::test]
async fn the_base_branch_need_not_be_main() {
    let mut fixture = Fixture::new();
    fixture.repo.git(&["branch", "develop"]);
    let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    let settings = format!("{settings}[worktree]\nbase = \"develop\"\n");
    fixture.repo.write_nook_toml(&settings);
    fixture.repo.commit("work for develop");
    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    fixture.repo.git(&["push", "-q", remote, "main", "develop"]);
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.github.set_base(1, "develop");
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    let before = fixture.task();
    fixture.others_merge("only-in-main");
    fixture.round().await;
    fixture.was_left_alone(&before);
    assert_eq!(fixture.readiness(), "✓ ready to merge");

    let clone = TestRepo::init(fixture.home.path().join("for-develop"));
    clone.git(&["pull", "-q", remote, "develop"]);
    let develop = clone.write("new", "theirs\n").commit("what others did");
    clone.git(&["push", "-q", remote, "HEAD:develop"]);
    fixture.round().await;
    let task = fixture.over(1).await;

    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let own = before.commit.unwrap();
    let merged = task.commit.unwrap();
    assert_eq!(fixture.parents(&merged), format!("{own} {develop}"));
    assert_eq!(task.reason, "every check passed");
    assert_eq!(fixture.github.rule_questions(), ["develop"]);
    let said = fixture
        .details()
        .await
        .up_to_date
        .unwrap()
        .describe(SystemTime::now());
    assert!(said.starts_with("nook brought develop in 1 time"), "{said}");
    fixture.push_by_itself(1).await;
}

/// Nobody would do it again otherwise, because the gates would run on the commit without the merge.
#[tokio::test]
async fn a_daemon_that_is_killed_before_the_branch_moves_does_it_when_it_is_back() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    let own = fixture.task().commit.unwrap();
    let main = fixture.others_merge("new");
    fixture.hangs_at("new");
    fixture.round().await;
    fixture.until_there("writes").await;

    fixture.scheduler.close().shutdown().await;
    fixture.scheduler.supervisor().shutdown().await.unwrap();
    assert_eq!(fixture.task().state, TaskState::Verifying);
    assert_eq!(fixture.head_of(1), own);
    let nook = NookDir::new(fixture.home.nook_dir());
    let environment = environment(fixture.home.path());
    fixture.scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
    let left = recover(&nook).await.unwrap();
    fixture.scheduler.check_again(left).await;

    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    let merged = task.commit.unwrap();
    assert_eq!(fixture.parents(&merged), format!("{own} {main}"));
    assert_eq!(fixture.times(1), 1);
    fixture.push_by_itself(1).await;
}

mod corrected;
