//! What ends it, puts it off, or leaves it to a person.

use nook_protocol::cause::ActionKind;
use nook_test_support::wait_until_exists;

use super::*;
use crate::Error;

/// It fails with what others merge as `broken`.
const GATE: &str = "test ! -e broken";

impl Fixture {
    /// Both wait only for the base branch. Nothing but `GATE` fails them.
    async fn with_two_behind() -> Self {
        let fixture = Self::with_gate(GATE);
        for (number, script) in [(1, MINE), (2, "echo two > two")] {
            let task = fixture.run(script).await;
            assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
            fixture.push(id(number)).await;
            fixture.pass_on_github(number);
        }
        fixture.require_up_to_date();
        fixture
    }

    fn change_settings(&self, change: impl FnOnce(String) -> String) {
        let now = fs::read_to_string(self.repo.path().join("nook.toml")).unwrap();
        self.repo.write_nook_toml(&change(now));
        self.repo.commit("change the settings");
        let remote = self.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "main"];
        self.repo.git(&push);
    }

    async fn turn_of(&self, number: u64) -> Option<BaseTurn> {
        self.details_of(number).await.up_to_date?.turn
    }

    /// Nothing was asked, made, or recorded.
    #[track_caller]
    fn nobody_was_asked(&self, before: &Task) {
        self.was_left_alone(before);
        assert_eq!(self.task().push_failed, None);
        assert_eq!(self.github.rule_questions(), Vec::<String>::new());
        assert_eq!(self.github.tip_questions(), Vec::<String>::new());
    }

    async fn push_what_passed(&self, number: u64) {
        let push = move |this: &Scheduler| this.push_unasked(&project(), id(number));
        self.scheduler.blocking(push).await;
    }
}

/// An agent can write where `origin` of the clone goes.
#[tokio::test]
async fn only_the_commit_that_github_names_is_merged() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    let before = fixture.task();
    fixture.others_merge("new");
    let other = fixture.home.path().join("other.git");
    let from = fixture.github.repository();
    let (from, to) = (from.to_str().unwrap(), other.to_str().unwrap());
    fixture.repo.git(&["clone", "-q", "--bare", from, to]);
    let clone = TestRepo::init(fixture.home.path().join("of-the-agent"));
    clone.git(&["pull", "-q", to, "main"]);
    let bad = clone.write("bad", "x\n").commit("nobody has seen this");
    clone.git(&["push", "-q", to, "HEAD:main"]);
    let github = fixture.repo.git(&["remote", "get-url", "origin"]);
    fixture.repo.git(&["remote", "set-url", "origin", to]);

    fixture.round().await;
    fixture.was_left_alone(&before);
    let failed = fixture.task().push_failed.unwrap().detail;
    let named = fixture.github.branch("main").unwrap();
    let says = format!(
        "main is at {} on GitHub and at {} in \"origin\", so nook merges neither",
        &named[..12],
        &bad[..12]
    );
    assert_eq!(failed, says);
    let refused = fixture.scheduler.update(project(), id(1)).await;
    assert_eq!(refused.unwrap_err().to_string(), says);

    fixture.repo.git(&["remote", "set-url", "origin", &github]);
    fixture.scheduler.update(project(), id(1)).await.unwrap();
    let merged = fixture.over(1).await.commit.unwrap();
    assert!(fixture.parents(&merged).ends_with(&named));
}

#[tokio::test]
async fn nobody_is_asked_after_an_agent_changed_whom_git_asks() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let before = fixture.task();
    let [changed, go] = ["changed", "go"].map(|name| fixture.home.path().join(name));
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let script = format!(
        "git config core.sshCommand false; touch '{}'; {wait}",
        changed.display()
    );
    let new = NewTask::new(project(), Work::Prompt(script));
    fixture.scheduler.request(new).await.unwrap();
    let is_there = move || changed.exists().then_some(()).ok_or("not changed");
    let waited = spawn_blocking(move || wait_until(LONG, is_there));
    waited.await.unwrap();

    fixture.round().await;
    fixture.was_left_alone(&before);
    let says = "a Git setting that says where \"origin\" is changed while an agent or a lead \
                worked, so nook asks nobody";
    assert_eq!(fixture.task().push_failed.unwrap().detail, says);
    assert_eq!(fixture.github.tip_questions(), Vec::<String>::new());
    fs::write(go, "").unwrap();
}

#[tokio::test]
async fn a_base_branch_that_moves_between_the_two_questions_is_asked_for_again() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    let before = fixture.github.branch("main").unwrap();
    fixture.others_merge("new");
    fixture.github.name_tip(&before, true);
    fixture.round().await;
    fixture.over(1).await;
    assert_eq!(fixture.times(1), 1);
    assert_eq!(fixture.github.tip_questions(), ["main", "main"]);
}

#[tokio::test]
async fn a_broken_base_branch_fails_one_task_and_an_update_repairs_it() {
    let mut fixture = Fixture::with_two_behind().await;
    fixture.others_merge("broken");
    fixture.round().await;
    let failed = fixture.over(1).await;
    assert_eq!(failed.state, TaskState::Failed, "{}", failed.reason);
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.times(2), 0);
    }
    let broken = Some(BaseTurn::Broken { task: id(1) });
    assert_eq!(fixture.turn_of(2).await, broken);
    let refused = fixture.scheduler.update(project(), id(1)).await;
    let says = "the pull request of task 1 has the last changes of its base branch";
    assert_eq!(refused.unwrap_err().to_string(), says);

    fixture.commit_on_github(|main| {
        fs::remove_file(main.path().join("broken")).unwrap();
    });
    fixture.round().await;
    let second = fixture.over(2).await;
    assert_eq!(second.state, TaskState::Passed, "{}", second.reason);
    fixture.scheduler.update(project(), id(1)).await.unwrap();
    let first = fixture.over(1).await;
    assert_eq!(first.state, TaskState::Passed, "{}", first.reason);
    fixture.push_by_itself_of(&[1, 2]).await;
}

impl Fixture {
    async fn push_by_itself_of(&self, numbers: &[u64]) {
        let ids: Vec<_> = numbers.iter().map(|&number| id(number)).collect();
        let to_push = self.scheduler.tasks_to_push_of(&project()).unwrap();
        assert_eq!(to_push, ids);
        for &number in numbers {
            self.push_what_passed(number).await;
            let task = self.of(number);
            assert_eq!(self.github.branch(&format!("nook/{number}")), task.commit);
        }
    }
}

#[tokio::test]
async fn a_person_can_update_what_needs_review_after_the_base_branch_came_in() {
    let mut fixture = Fixture::with_gate("true");
    fixture.change_settings(|it| {
        it.replace("&& true", "&& test ! -e broken")
            .replace("'''\n[[protect", "'''\non_fail = \"review\"\n[[protect")
    });
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    fixture.others_merge("broken");
    fixture.round().await;
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    fixture.commit_on_github(|main| {
        fs::remove_file(main.path().join("broken")).unwrap();
    });
    fixture.scheduler.update(project(), id(1)).await.unwrap();
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
}

#[tokio::test]
async fn a_gate_that_fails_then_starts_no_agent() {
    let mut fixture = Fixture::with_gate(GATE);
    fixture
        .change_settings(|it| format!("{it}[retry]\nmax = 1\nwait = \"1h\"\non = [\"check\"]\n"));
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    fixture.others_merge("broken");
    fixture.round().await;
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    assert_eq!(task.planned_start(), None);
    let needs = fixture.details().await.task.needs_you.unwrap();
    let kinds: Vec<_> = needs.actions.iter().map(|it| it.kind).collect();
    for kind in [
        ActionKind::Fix,
        ActionKind::Recheck,
        ActionKind::Retry,
        ActionKind::Update,
    ] {
        assert!(kinds.contains(&kind), "{kinds:?}");
    }
}

/// Otherwise nothing is ever pushed if the base branch moves during each run of the gates.
#[tokio::test]
async fn nook_begins_again_only_once_before_a_push() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("one");
    fixture.round().await;
    fixture.others_merge("two");
    fixture.over(1).await;
    fixture.push_what_passed(1).await;
    fixture.over(1).await;
    assert_eq!(fixture.times(1), 2);
    fixture.others_merge("three");
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.times(1), 2);
}

#[tokio::test]
async fn what_a_person_approved_is_pushed_although_the_base_branch_moved() {
    let mut fixture = Fixture::with_gate("true");
    fixture.change_settings(|it| {
        it.replace("&& true", "&& test ! -e broken")
            .replace("'''\n[[protect", "'''\non_fail = \"review\"\n[[protect")
    });
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    fixture.others_merge("broken");
    fixture.round().await;
    fixture.over(1).await;
    fixture.approve(1).await;
    fixture.others_merge("more");
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.times(1), 1);
}

#[tokio::test]
async fn after_three_rounds_the_person_decides() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    for file in ["one", "two", "three"] {
        fixture.others_merge(file);
        fixture.round().await;
        fixture.over(1).await;
        fixture.push_by_itself(1).await;
        fixture.pass_on_github(1);
    }
    fixture.others_merge("four");
    let before = fixture.task();
    fixture.round().await;
    fixture.was_left_alone(&before);
    let causes = fixture.task().causes();
    let kinds: Vec<_> = causes.iter().map(|it| it.kind).collect();
    assert_eq!(kinds, [CauseKind::BaseMoves]);

    fixture.scheduler.update(project(), id(1)).await.unwrap();
    fixture.over(1).await;
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.task().causes(), []);
}

#[tokio::test]
async fn a_daemon_that_stops_is_no_failure() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let before = fixture.task();
    fixture
        .round_with_change(1, async |it| {
            it.scheduler.close().shutdown().await;
        })
        .await;
    fixture.was_left_alone(&before);
    assert_eq!(fixture.task().push_failed, None);
}

#[tokio::test]
async fn work_in_the_worktree_puts_it_off_and_stays_as_it_is() {
    let mut fixture = Fixture::with_two_behind().await;
    let before = fixture.task();
    let work = before.worktree.join("code");
    fs::write(&work, "of a person\n").unwrap();
    fixture.others_merge("new");
    fixture.round().await;
    fixture.was_left_alone(&before);
    assert_eq!(fixture.task().push_failed, None);
    assert_eq!(fs::read_to_string(&work).unwrap(), "of a person\n");
    assert_eq!(
        fixture.over(2).await.state,
        TaskState::Passed,
        "the next one goes on"
    );
    assert_eq!((fixture.times(1), fixture.times(2)), (0, 1));
    assert_eq!(fixture.github.rule_questions().len(), 1);

    fixture.push_by_itself(2).await;
    fixture.github.merge(2, Merge::Squash);
    fixture.round().await;
    fixture.was_left_alone(&before);
    fs::write(&work, "mine\n").unwrap();
    fixture.round().await;
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(fixture.times(1), 1);
}

#[tokio::test]
async fn a_commit_of_a_person_is_noted_and_nothing_is_brought_in() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    fixture.others_merge("new");
    let before = fixture.task();
    let worktree = TestRepo::at(before.worktree.clone());
    worktree.write("code", "of a person\n").commit("by hand");
    fixture.round().await;
    fixture.was_left_alone(&before);
    assert_eq!(fixture.task().push_failed, None);
    assert!(fixture.task().by_hand.is_some());
}

#[tokio::test]
async fn a_pull_request_that_is_not_merged_within_an_hour_gives_up_its_turn() {
    let mut fixture = Fixture::with_two_behind().await;
    fixture.others_merge("new");
    fixture.round().await;
    fixture.over(1).await;
    fixture.push_by_itself(1).await;
    fixture.github.set_checks(1, &[("test", None)]);
    fixture.round().await;
    let after = fixture.turn_of(2).await;
    assert!(matches!(
        after,
        Some(BaseTurn::After { since: Some(_), .. })
    ));
    let now = fixture.turn_of(1).await;
    assert!(matches!(now, Some(BaseTurn::Now { .. })), "{now:?}");

    fixture.make_earlier(PUSHED, Duration::from_hours(1));
    fixture.scheduler = Scheduler::new(
        NookDir::new(fixture.home.nook_dir()),
        Arc::new(Supervisor::new()),
        environment(fixture.home.path()),
    );
    assert_eq!(fixture.turn_of(1).await, None);
    fixture.round().await;
    fixture.over(2).await;
    assert_eq!(fixture.times(2), 1);
}

const LIMIT: &str = "gh: API rate limit exceeded for user ID 1.";

const NOT_ASKED: &str =
    "GitHub was not asked: it refused to answer a moment ago; try again in a few minutes";

#[tokio::test]
async fn after_a_refusal_of_github_nothing_is_asked_during_a_pause() {
    for of_the_rule in [true, false] {
        let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
        fixture.others_merge("new");
        if of_the_rule {
            fixture.github.fail_rule_questions(Some(LIMIT));
        } else {
            fixture.github.fail_tip_questions(Some(LIMIT));
        }
        let mut asked = Vec::new();
        for _ in 0..6 {
            fixture.round().await;
            asked.push(fixture.github.rule_questions().len());
        }
        assert_eq!(asked, [1, 1, 2, 2, 2, 2]);
        let tips = fixture.github.tip_questions();
        let refused = fixture.scheduler.update(project(), id(1)).await;
        assert_eq!(refused.unwrap_err().to_string(), NOT_ASKED);
        assert_eq!(fixture.github.tip_questions(), tips);

        // The pause is over by then, and the limit too.
        fixture.github.fail_rule_questions(None);
        fixture.github.fail_tip_questions(None);
        fixture.round().await;
        fixture.over(1).await;
        assert_eq!(fixture.times(1), 1);
    }
}

/// What a lost connection keeps from nook can be there again at once.
#[tokio::test]
async fn a_refusal_of_the_first_question_of_a_round_counts_too() {
    let silent = "error connecting to api.github.com";
    for (why, rounds, times) in [(LIMIT, 1, 1), (LIMIT, 2, 1), (silent, 1, 2)] {
        let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
        fixture.others_merge("one");
        fixture.round().await;
        fixture.over(1).await;
        fixture.others_merge("two");
        fixture.github.fail(Some(why));
        for _ in 0..rounds {
            fixture.round().await;
            fixture.github.fail(None);
        }
        fixture.push_what_passed(1).await;
        fixture.over(1).await;
        assert_eq!(fixture.times(1), times, "{why}, {rounds}");
    }
}

#[tokio::test]
async fn without_a_free_slot_nothing_is_asked_or_made() {
    let mut fixture = Fixture::with_gate("true");
    fixture.change_settings(|it| it.replace("max_parallel = 10", "max_parallel = 1"));
    fixture.run(MINE).await;
    fixture.push(id(1)).await;
    fixture.pass_on_github(1);
    fixture.require_up_to_date();
    let go = fixture.home.path().join("go");
    let wait = wait_until_exists(&format!("'{}'", go.display()));
    let new = NewTask::new(project(), Work::Prompt(wait));
    fixture.scheduler.request(new).await.unwrap();
    fixture.others_merge("new");
    let before = fixture.task();
    for _ in 0..2 {
        fixture.round().await;
        fixture.nobody_was_asked(&before);
    }
    let refused = fixture.scheduler.update(project(), id(1)).await;
    let refused = refused.unwrap_err();
    assert!(matches!(refused, Error::HeldBack { .. }), "{refused}");
    fixture.nobody_was_asked(&before);

    fs::write(go, "").unwrap();
    fixture.over(2).await;
    fixture.round().await;
    fixture.over(1).await;
    assert_eq!(fixture.times(1), 1);
}

#[tokio::test]
async fn the_setting_leaves_it_to_the_person() {
    let mut fixture = Fixture::to_merge_by_a_person(MINE).await;
    let off = "[worktree]\ntake_in_base = false\n";
    fs::write(fixture.home.nook_dir().join("nook.toml"), off).unwrap();
    fixture.others_merge("new");
    let before = fixture.task();
    fixture.round().await;
    fixture.nobody_was_asked(&before);
    assert_eq!(fixture.turn_of(1).await, Some(BaseTurn::ByPerson));

    fixture.scheduler.update(project(), id(1)).await.unwrap();
    let task = fixture.over(1).await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.others_merge("more");
    fixture.push_by_itself(1).await;
    assert_eq!(fixture.times(1), 1);
}
