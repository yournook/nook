//! Merging without a person. In all of these tests, GitHub is asked how often it got a merge, and
//! [`killed_while_merging`] does that for a daemon that is killed.
//!
//! [`killed_while_merging`]: super::killed_while_merging

use nook_protocol::event::{HoldBy, MergeHeld, Origin};
use nook_protocol::pull_request::{
    BaseChecks, ByNook, Held, MergeQueue, Never, NotPassed, Wait, WhyKind, numbers_of,
};
use nook_test_support::Suite;
use serde_json::json;

use super::*;

const MINE: &str = "echo mine > code";
/// What the agent leaves has a merge commit.
const MERGES: &str = "git checkout -q -b side && echo side > side && git add side && \
                      git commit -q -m side && git checkout -q - && echo mine > code && \
                      git commit -q -am mine && git merge -q --no-ff -m both side && \
                      git branch -q -D side";
/// For [`update_events`]: the two minutes are over.
const SECOND_IS_EARLIER: &str = "recorded_at = recorded_at - 180000 \
                                 WHERE task_id = 2 AND kind = 'pull_request_recorded'";
const BAD_GATEWAY: &str = "gh: Bad Gateway (HTTP 502)";
const ON: &str = "[pull_request]\nauto_merge = true\n";

impl Fixture {
    /// Nothing is missing but the next round.
    pub(super) async fn about_to_merge() -> Self {
        Self::about_to_merge_after(MINE).await
    }

    async fn about_to_merge_after(script: &'static str) -> Self {
        let begin = async move || {
            let fixture = Self::merging_by_itself();
            fixture.pass_and_push(script).await;
            fixture
        };
        Self::copied(&["about_to_merge", script], begin).await
    }

    pub(super) async fn pass_and_push(&self, script: &str) {
        let task = self.run(script).await;
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
        self.push(task.id).await;
        let number = task.id.get();
        self.github.set_checks(number, &[("test", Some("SUCCESS"))]);
        self.make_earlier(PUSHED, Duration::from_mins(3));
    }

    /// Only in the clone of the user.
    fn change_project(&self, change: impl FnOnce(&str) -> String) {
        let now = fs::read_to_string(self.repo.path().join("nook.toml")).unwrap();
        self.repo.write_nook_toml(&change(&now));
        self.repo.commit("change the settings");
    }

    fn write_home(&self, settings: &str) {
        fs::write(self.home.nook_dir().join("nook.toml"), settings).unwrap();
    }

    pub(super) fn count(&self, is_it: impl Fn(&Event) -> bool) -> usize {
        let events = self.store().events(id(1)).unwrap();
        events.iter().filter(|it| is_it(&it.event)).count()
    }

    pub(super) fn changed_holds(&self) -> Vec<MergeHeld> {
        let events = self.store().events(id(1)).unwrap().into_iter();
        let holds = events.filter_map(|recorded| match recorded.event {
            Event::MergeHeld(held) => Some(held),
            _ => None,
        });
        holds.collect()
    }

    /// Calls `change` once GitHub has given the answer `after` of a round, and before Nook has it.
    /// The first answer is about all pull requests, the second one about this one again, and the
    /// third one has the ways of merging.
    async fn round_with_change(&mut self, after: usize, change: impl AsyncFnOnce(&Self)) {
        const NAMES: [&str; 3] = ["first", "second", "third"];
        let scheduler = self.scheduler.clone();
        let mut memory = self.memory.take().unwrap();
        self.github.hold_next_answer(NAMES[0]);
        let round = spawn_blocking(move || {
            scheduler.ask_about_project(&project(), &mut memory);
            memory
        });
        for answer in 0..after {
            let held = self.github.held(NAMES[answer]);
            let waiting = spawn_blocking(move || {
                wait_until(LONG, || {
                    held.exists().then_some(()).ok_or("no answer waits")
                });
            });
            waiting.await.unwrap();
            if answer + 1 < after {
                self.github.hold_next_answer(NAMES[answer + 1]);
                self.github.hand_out(NAMES[answer]);
            }
        }
        change(self).await;
        self.github.hand_out(NAMES[after - 1]);
        self.memory = Some(round.await.unwrap());
    }

    /// Without the wait after the last one.
    async fn next_merge(&mut self) {
        self.scheduler.try_merge_soon(&project(), id(1));
        self.round().await;
    }

    /// Why each of the tasks is not merged yet, as those who follow the project hear it.
    fn reasons(&self) -> Vec<(u64, String)> {
        let told = self.scheduler.unmerged().borrow().of(&project());
        told.into_iter().map(|it| (it.task.get(), it.why)).collect()
    }

    #[track_caller]
    fn assert_not_merged(&self, why: &str) {
        assert_eq!(self.github.merge_tries(), 0, "{why}");
        assert!(!self.task().state.is_closed(), "{why}");
    }

    #[track_caller]
    fn assert_held(&self, by: Held<'_>, why: &str) {
        self.assert_held_back(by, false, why);
    }

    /// Nook has sent the merge before, and nobody knows what became of it.
    #[track_caller]
    fn assert_held_late(&self, by: Held<'_>, why: &str) {
        self.assert_held_back(by, true, why);
    }

    #[track_caller]
    fn assert_held_back(&self, by: Held<'_>, may_be_merged: bool, why: &str) {
        let by = vec![by];
        let held = ByNook::Held { by, may_be_merged };
        assert_eq!(self.task().merge_by_nook(false), held, "{why}");
    }

    #[track_caller]
    pub(super) fn assert_merged_once(&self, why: &str) {
        let task = self.task();
        assert_eq!(task.state, TaskState::Merged, "{why}: {}", task.reason);
        assert!(task.was_merged_by_nook(), "{why}");
        assert_eq!(self.github.merges().len(), 1, "{why}");
    }
}

/// Not with a copy, see [`one_daemon`](super::one_daemon).
#[tokio::test]
async fn what_passed_is_merged_once_and_says_so() {
    let mut fixture = Fixture::merging_by_itself();
    fixture.pass_and_push(MINE).await;
    let commit = fixture.task().commit.unwrap();
    let title = fixture.task().pull_request.unwrap().title;
    fixture.round().await;

    fixture.assert_merged_once("the first round");
    let asked = json!({
        "sha": commit,
        "merge_method": "merge",
        "commit_title": "Merge pull request #1 from yournook/nook/1",
        "commit_message": format!("{title}\n\nNook-Task: 1"),
    });
    assert_eq!(fixture.github.merges(), [asked]);
    fixture.round().await;
    assert_eq!(fixture.github.merge_tries(), 1);
}

#[tokio::test]
async fn a_squash_has_a_message_that_nobody_else_can_write() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.allow_merges([false, true, true], "SQUASH");
    let task = fixture.task();
    fixture.round().await;
    fixture.assert_merged_once("a squash");
    let asked = json!({
        "sha": task.commit,
        "merge_method": "squash",
        "commit_title": format!("{} (#1)", task.pull_request.unwrap().title),
        "commit_message": "Nook-Task: 1",
    });
    assert_eq!(fixture.github.merges(), [asked]);
}

/// Without both files, GitHub gets the questions that it always got, and nothing is recorded about
/// what it says. That a lead holds a task back is recorded all the same, see `by_nook`.
#[tokio::test]
async fn without_both_files_nothing_is_asked_for_or_merged() {
    for (home, project_too) in [("", false), (ON, false), ("", true)] {
        let mut fixture = if project_too {
            Fixture::merging_by_itself()
        } else {
            Fixture::new()
        };
        fixture.write_home(home);
        fixture.pass_and_push(MINE).await;
        fixture.round().await;
        let (events, before) = (fixture.events(), fixture.github.requests().len());
        let others = fixture.commit_on_github(|clone| {
            clone.write("other", "theirs\n");
        });
        let fetched = |fixture: &Fixture| {
            let repo = fixture.repo.path();
            crate::repository::bases::has_commit(repo, &others).unwrap()
        };
        fixture.round().await;
        fixture.round().await;

        let why = format!("home {home:?}, project {project_too}");
        let asked = fixture.github.requests().split_off(before);
        assert_eq!(asked, vec![asked[0].clone(); 2], "{why}");
        assert!(asked[0].contains("graphql"), "{why}");
        assert_eq!(fixture.github.suites_asked(), Vec::<String>::new(), "{why}");
        assert!(fetched(&fixture), "the next task starts from it: {why}");
        assert_eq!(fixture.status().base_now, None, "{why}");
        assert_eq!(fixture.changed_holds(), [], "{why}");
        // That the base branch has moved.
        assert_eq!(fixture.events(), events + 1, "{why}");
        fixture.assert_not_merged(&why);
        assert_eq!(fixture.task().merge_by_nook(false), ByNook::Off, "{why}");
        assert_eq!(fixture.readiness(), "✓ ready to merge", "{why}");
    }
}

/// The last moment in which nothing is sent yet.
#[tokio::test]
async fn a_file_that_does_not_ask_for_it_anymore_or_cannot_be_read_keeps_nook_from_the_merge() {
    type Change = fn(&Fixture);
    let changes: [(&str, Change); 4] = [
        ("the home turns it off", |it| it.write_home("")),
        ("the home cannot be read", |it| {
            it.write_home("auto_merge =");
        }),
        ("the project cannot be read", |it| {
            it.change_project(|_| "auto_merge =".to_owned());
        }),
        ("the tasks go into another branch", |it| {
            it.repo.git(&["branch", "other"]);
            it.change_project(|now| format!("{now}[worktree]\nbase = \"other\"\n"));
        }),
    ];
    for (why, change) in changes {
        let mut fixture = Fixture::about_to_merge().await;
        fixture
            .round_with_change(3, async move |it| change(it))
            .await;
        fixture.assert_not_merged(why);
        fixture.assert_held(Held::TurnedOff, why);

        fixture.round().await;
        fixture.assert_not_merged(why);
        let by = HoldBy::Settings;
        assert_eq!(
            fixture.changed_holds(),
            [MergeHeld {
                held: true,
                by,
                what: None,
                ends: None,
            }],
            "{why}"
        );
    }
}

#[tokio::test]
async fn the_merge_goes_on_once_both_files_ask_for_it_again() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.write_home("");
    // GitHub need not answer for that.
    fixture.github.fail(Some("gh: connection reset by peer"));
    fixture.round().await;
    fixture.assert_held(Held::TurnedOff, "the home turned it off");

    fixture.github.fail(None);
    fixture.write_home(ON);
    fixture.round().await;
    fixture.assert_merged_once("both ask for it");
}

/// Somebody else turned it off, and this clone does not have that yet.
#[tokio::test]
async fn what_the_project_says_on_github_counts_too() {
    let mut fixture = Fixture::about_to_merge().await;
    let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
    fixture.commit_on_github(|clone| {
        clone.write_nook_toml(&settings.replace(ON, ""));
    });
    fixture.round().await;
    fixture.assert_not_merged("it is off on GitHub");
    fixture.assert_held(Held::TurnedOff, "it is off on GitHub");

    let (events, before) = (fixture.events(), fixture.task());
    fixture.round().await;
    assert_eq!((fixture.events(), fixture.task()), (events, before));
}

/// The tasks go into another branch than the one that has the settings.
#[tokio::test]
async fn the_default_branch_on_github_says_it_also_if_it_is_not_the_base() {
    for is_off in [false, true] {
        let mut fixture = Fixture::merging_by_itself();
        fixture.repo.git(&["branch", "develop"]);
        fixture.change_project(|now| format!("{now}[worktree]\nbase = \"develop\"\n"));
        let remote = fixture.github.repository();
        let push = ["push", "-q", remote.to_str().unwrap(), "main", "develop"];
        fixture.repo.git(&push);
        fixture.pass_and_push(MINE).await;
        fixture.github.set_base(1, "develop");
        if is_off {
            let settings = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
            fixture.commit_on_github(|clone| {
                clone.write_nook_toml(&settings.replace("auto_merge = true", ""));
            });
        }
        fixture.round().await;
        if is_off {
            fixture.assert_not_merged("it is off on GitHub");
            fixture.assert_held(Held::TurnedOff, "it is off on GitHub");
        } else {
            fixture.assert_merged_once("it is on on GitHub");
        }
    }
}

/// Such as a gate that always passes, which an agent or a lead committed to the branch here.
#[tokio::test]
async fn settings_that_only_this_clone_has_leave_the_merge_to_a_person() {
    let mut fixture = Fixture::merging_by_itself();
    fixture.change_project(|now| format!("{now}# Only here\n"));
    fixture.pass_and_push(MINE).await;
    for _ in 0..2 {
        fixture.round().await;
        fixture.assert_not_merged("the settings are only here");
        let never = ByNook::Never(Never::SettingsNotThere);
        assert_eq!(fixture.task().merge_by_nook(false), never);
    }

    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    fixture.round().await;
    fixture.assert_merged_once("they are on GitHub");
}

#[tokio::test]
async fn a_person_can_hold_it_back_or_stop_the_project_until_it_begins() {
    let mut fixture = Fixture::about_to_merge().await;
    let hold = async |it: &Fixture, held| {
        let shown = numbers_of(&it.task().merge_holds());
        let held = it.scheduler.hold_merge(project(), id(1), held, shown);
        held.await.unwrap()
    };
    fixture
        .round_with_change(3, async |it| {
            hold(it, true).await;
        })
        .await;
    fixture.assert_not_merged("held by a person");
    fixture.assert_held(Held::ByPerson, "held by a person");
    hold(&fixture, false).await;

    let stop = async |it: &Fixture| {
        let stopped = it.scheduler.stop_project(project(), None, false);
        stopped.await.unwrap();
    };
    fixture.round_with_change(3, stop).await;
    fixture.assert_not_merged("the project is stopped");
    fixture.round().await;
    fixture.assert_not_merged("the project is stopped");

    fixture.scheduler.start_project(project()).await.unwrap();
    fixture.round().await;
    fixture.assert_merged_once("nothing keeps it");
}

/// The answer about all pull requests is a moment old by then.
#[tokio::test]
async fn github_is_asked_again_right_before_the_merge() {
    type Change = fn(&Fixture);
    let changes: [(&str, Change); 4] = [
        ("a person requests changes", |it| {
            let review = [("R1", "mika", "CHANGES_REQUESTED")];
            it.github.set_reviews(1, &review);
        }),
        ("a check fails", |it| {
            it.github.set_checks(1, &[("test", Some("FAILURE"))]);
        }),
        ("a person pushes", |it| {
            it.commit_to_the_pull_request();
        }),
        // What it said before is good enough for a person, who decides.
        ("GitHub decides anew whether there is a conflict", |it| {
            it.github.leave_conflicts_undecided(true);
        }),
    ];
    for (why, change) in changes {
        let mut fixture = Fixture::about_to_merge().await;
        fixture
            .round_with_change(1, async move |it| change(it))
            .await;
        fixture.assert_not_merged(why);
        assert_eq!(fixture.count(is_started), 0, "{why}");
    }
}

/// The answer about the ways of merging was for the branch without a queue.
#[tokio::test]
async fn a_pull_request_that_changed_since_it_was_judged_waits_for_the_next_round() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture
        .round_with_change(3, async |it| {
            let status = PullRequestStatus {
                merge_queue: MergeQueue::NotQueued,
                ..it.status()
            };
            let (task, mut store) = (it.task(), it.store());
            let recorded = store.record_pull_request_status(&task, status, || true);
            assert!(recorded.unwrap());
        })
        .await;
    fixture.assert_not_merged("it goes into a queue now");
    assert_eq!(fixture.count(is_started), 0);
}

#[tokio::test]
async fn a_commit_that_nobody_knew_when_the_merge_began_is_not_merged() {
    let mut fixture = Fixture::about_to_merge().await;
    let _ = fixture.github.push_before_merge("nook/1");
    fixture.round().await;
    assert_eq!(fixture.github.merge_tries(), 1);
    assert_eq!(fixture.count(is_failed), 1);
    for _ in 0..2 {
        fixture.round().await;
    }
    assert_eq!(fixture.github.merge_tries(), 1);
    assert_eq!(fixture.github.merges().len(), 0);
}

#[tokio::test]
async fn a_person_or_a_push_of_nook_keeps_the_merge_for_later() {
    let mut fixture = Fixture::about_to_merge().await;
    let scheduler = fixture.scheduler.clone();
    let pushing = Pushing::new(&scheduler, &project(), id(1)).unwrap();
    fixture.round().await;
    fixture.assert_not_merged("a person merges it");
    drop(pushing);
    fixture.round().await;
    fixture.assert_merged_once("nobody else does anything with it");
}

/// An update of nook waits until nothing is active.
#[tokio::test]
async fn nook_does_not_restart_in_the_middle_of_a_merge() {
    let mut fixture = Fixture::about_to_merge().await;
    let restart = async |it: &Fixture| {
        it.scheduler.plan_restart().await;
        let closed = it.scheduler.closed_to_restart();
        let waited = tokio::time::timeout(Duration::from_millis(500), closed).await;
        assert!(waited.is_err(), "the daemon ended while it merged");
    };
    fixture.round_with_change(3, restart).await;
    fixture.assert_merged_once("before the restart");
}

#[tokio::test]
async fn what_github_refuses_is_not_tried_again_until_a_person_allows_it() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.refuse_merges(Some("Not\u{7} allowed"));
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.github.merge_tries(), 1);
    let task = fixture.task();
    let ByNook::Never(Never::Refused(why)) = task.merge_by_nook(false) else {
        panic!("{:?}", task.merge_by_nook(false));
    };
    let is_plain = !why.contains(char::is_control);
    assert!(why.contains("allowed (HTTP 405)") && is_plain, "{why:?}");
    let says = "✓ ready: nook could not merge it, so you merge it";
    assert_eq!(fixture.readiness(), says);

    fixture.github.refuse_merges(None);
    fixture.hold_back(false).await;
    fixture.round().await;
    fixture.assert_merged_once("a person allowed it");
}

/// Nobody knows then what GitHub did, so it is asked first.
#[tokio::test]
async fn a_merge_without_an_answer_is_not_taken_for_a_refused_one() {
    let mut fixture = Fixture::about_to_merge().await;
    for why in ["gh: Bad Gateway (HTTP 502)", "gh: connection reset by peer"] {
        fixture.github.lose_merges(Some(why));
        fixture.next_merge().await;
        assert_eq!(fixture.count(is_failed), 0, "{why}");
        assert_eq!(fixture.reasons(), [(1, why["gh: ".len()..].to_owned())]);
    }
    assert_eq!(fixture.github.merge_tries(), 2);
    assert_eq!(fixture.count(is_started), 1);
    fixture.github.lose_merges(None);

    fixture.github.lose_answers(true);
    fixture.next_merge().await;
    assert!(!fixture.task().state.is_closed());
    fixture.round().await;
    fixture.assert_merged_once("only the answer was lost");
    assert_eq!(fixture.github.merge_tries(), 3);
    fixture.round().await;
    assert_eq!(fixture.reasons(), []);
}

/// It is there, as far as Nook knows, and a person merges it.
#[tokio::test]
async fn a_merge_that_a_person_takes_over_is_theirs() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture
        .github
        .lose_merges(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.round().await;
    assert!(fixture.task().has_begun_to_merge());
    fixture.github.lose_merges(None);

    let plan = fixture
        .scheduler
        .plan_merge(project(), id(1))
        .await
        .unwrap();
    let method = Some(plan.methods[0]);
    let merged = { &fixture.scheduler }.merge_pull_request(project(), id(1), plan.target, method);
    assert_eq!(merged.await.unwrap().state, TaskState::Merged);
    assert!(!fixture.task().was_merged_by_nook());
}

/// Otherwise GitHub would get the same request again right after each such moment.
#[tokio::test]
async fn the_wait_goes_on_if_something_else_keeps_nook_from_the_merge_for_a_moment() {
    let mut fixture = Fixture::about_to_merge().await;
    let why = "Bad Gateway (HTTP 502)";
    fixture.github.lose_merges(Some(&format!("gh: {why}")));
    fixture.round().await;
    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    fixture.round().await;
    let waits = fixture.task();
    assert!(waits.pull_request_unreachable.is_some());
    assert_eq!(fixture.reasons(), [], "something else is in the way");
    fixture.github.fail(None);
    // The first one asks GitHub nothing.
    for _ in 0..3 {
        fixture.round().await;
        assert_eq!(fixture.github.merge_tries(), 1);
    }
    assert_eq!(fixture.reasons(), [(1, why.to_owned())]);
}

impl Fixture {
    async fn ask(&self) {
        let scheduler = self.scheduler.clone();
        let ask = move || scheduler.ask_about(&project(), id(1));
        spawn_blocking(ask).await.unwrap().unwrap();
    }

    async fn hold_back(&self, held: bool) -> Task {
        let shown = numbers_of(&self.task().merge_holds());
        let held = self.scheduler.hold_merge(project(), id(1), held, shown);
        held.await.unwrap()
    }
}

/// It counts for everything that Nook would still send. That the merge may be under way already is
/// said until GitHub says that the pull request is open.
#[tokio::test]
async fn a_hold_after_a_merge_without_an_answer_keeps_nook_from_sending_it_again() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.lose_merges(Some(BAD_GATEWAY));
    fixture.round().await;
    fixture.github.fail(Some(BAD_GATEWAY));
    fixture.hold_back(true).await;
    fixture.assert_held_late(Held::ByPerson, "GitHub does not answer");
    fixture.round().await;
    fixture.assert_held_late(Held::ByPerson, "it still does not");

    fixture.github.fail(None);
    fixture.github.lose_merges(None);
    fixture.round().await;
    fixture.assert_held(Held::ByPerson, "it is open");
    assert!(!fixture.task().has_begun_to_merge());
    let (events, questions) = (fixture.events(), fixture.github.requests().len());
    fixture.round().await;
    assert_eq!(fixture.events(), events);
    assert_eq!(fixture.github.requests().len(), questions + 1);
    assert_eq!(fixture.github.merges().len(), 0);

    fixture.hold_back(false).await;
    fixture.round().await;
    fixture.assert_merged_once("the person released it");
}

/// Whatever holds it back, and GitHub has refused nothing.
#[tokio::test]
async fn every_other_hold_after_a_merge_without_an_answer_says_the_same() {
    for is_stopped in [true, false] {
        let mut fixture = Fixture::about_to_merge().await;
        fixture.github.lose_merges(Some(BAD_GATEWAY));
        fixture.round().await;
        fixture.github.fail(Some(BAD_GATEWAY));
        let held = if is_stopped {
            let stopped = fixture.scheduler.stop_project(project(), None, false);
            stopped.await.unwrap();
            Held::ProjectStopped
        } else {
            let held = Event::MergeHeld(MergeHeld::because(Origin::Lead));
            fixture.store().record(id(1), held).unwrap();
            Held::By(&Origin::Lead)
        };
        let is_held = |fixture: &Fixture, may_be_merged| {
            let task = fixture.task();
            let by = vec![held];
            assert_eq!(
                task.merge_by_nook(is_stopped),
                ByNook::Held { by, may_be_merged }
            );
        };
        is_held(&fixture, true);
        fixture.github.fail(None);
        fixture.round().await;
        is_held(&fixture, false);
        assert_eq!(fixture.github.merges().len(), 0);
    }
}

#[tokio::test]
async fn a_merge_that_came_before_the_hold_is_still_one_by_nook() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.lose_answers(true);
    fixture.round().await;
    fixture.github.lose_answers(false);
    fixture.hold_back(true).await;
    fixture.assert_held_late(Held::ByPerson, "only the answer was lost");
    fixture.round().await;
    fixture.assert_merged_once("it was merged before the hold");
    assert!(
        !fixture.task().is_held_too_late(false),
        "there is no more to find out"
    );
}

/// Nook has asked about all pull requests by then, and not yet about this one again.
#[tokio::test]
async fn a_merge_and_a_release_that_come_in_the_middle_of_a_round_count() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.lose_merges(Some(BAD_GATEWAY));
    fixture.round().await;
    fixture.hold_back(true).await;
    let merge = async |it: &Fixture| it.github.merge(1, Merge::Squash);
    fixture.round_with_change(1, merge).await;
    fixture.round().await;
    let task = fixture.task();
    assert_eq!(task.state, TaskState::Merged, "{}", task.reason);
    assert!(
        task.was_merged_by_nook(),
        "it can be the one without an answer"
    );

    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.lose_merges(Some(BAD_GATEWAY));
    fixture.round().await;
    fixture.github.lose_merges(None);
    fixture.hold_back(true).await;
    let release = async |it: &Fixture| drop(it.hold_back(false).await);
    fixture.round_with_change(2, release).await;
    fixture.round().await;
    fixture.assert_merged_once("the person released it");
}

/// GitHub has the merge then, and only the queue says what becomes of it.
#[tokio::test]
async fn a_hold_while_it_waits_in_the_merge_queue_counts_once_it_is_out_again() {
    for is_merged in [true, false] {
        let mut fixture = Fixture::about_to_merge().await;
        fixture.github.have_merge_queue();
        fixture.github.lose_answers(true);
        fixture.round().await;
        fixture.github.lose_answers(false);
        fixture.hold_back(true).await;
        for _ in 0..2 {
            fixture.round().await;
            fixture.assert_held_late(Held::ByPerson, "it is in the queue");
            let says =
                "▸ in the merge queue, you hold it back, but the merge queue may still merge it";
            assert_eq!(fixture.readiness(), says);
        }
        let commits = [fixture.task().commit.unwrap()];
        assert_eq!(fixture.github.queuings(), commits);

        if is_merged {
            fixture.github.merge_queued(1);
            fixture.round().await;
            assert!(fixture.task().was_merged_by_nook());
        } else {
            fixture.github.take_out(1, "manual");
            fixture.round().await;
            assert!(!fixture.task().has_begun_to_merge());
            fixture.round().await;
            assert_eq!(fixture.github.queuings(), commits);
        }
    }
}

/// Whoever lets Nook merge it again does not want to wait until the next try was to be.
#[tokio::test]
async fn after_a_release_nook_tries_at_once() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.lose_merges(Some(BAD_GATEWAY));
    for _ in 0..2 {
        fixture.round().await;
        assert_eq!(fixture.github.merge_tries(), 1, "it waits a minute");
    }
    fixture.github.lose_merges(None);
    fixture.hold_back(true).await;
    fixture.hold_back(false).await;
    fixture.round().await;
    fixture.assert_merged_once("the person released it");
}

/// Without a connection, each try takes its time. The base branch is fetched for the tasks that start
/// next, and then for each one that could be merged.
#[tokio::test]
async fn without_a_connection_a_round_looks_at_the_base_branch_for_one_task_only() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.pass_and_push("echo two > two").await;
    fixture.commit_on_github(|main| {
        main.write("other", "theirs\n");
    });
    let asked = fixture.home.path().join("fetches");
    for (said, expected) in [
        (
            "ssh: connect to host github.com port 22: Connection refused",
            1,
        ),
        ("git@github.com: Permission denied (publickey).", 3),
    ] {
        fs::write(&asked, "").unwrap();
        fixture.connect_with(&format!(
            "echo one >> {asked:?}\necho '{said}' >&2\nexit 255"
        ));
        fixture.round().await;
        let fetches = fs::read_to_string(&asked).unwrap();
        assert_eq!(fetches.lines().count(), expected, "{said}");
        fixture.assert_not_merged(said);
    }
}

/// There is nothing to ask for, and nothing to see.
#[tokio::test]
async fn github_is_not_asked_about_a_task_that_is_closed_or_merged() {
    let fixture = Fixture::with_pull_request(MINE).await;
    let asked = || fixture.github.requests().len();
    let before = asked();
    fixture.ask().await;
    assert!(asked() > before);
    // The conversation goes on, so the task stays open.
    fixture.talk().await;
    fixture.github.merge(1, Merge::Commit);
    fixture.ask().await;
    let task = fixture.task();
    assert_eq!(fixture.status().state, PullRequestState::Merged);
    assert!(!task.state.is_closed(), "{}", task.reason);
    let before = asked();
    fixture.ask().await;
    assert_eq!(asked(), before, "merged");

    let fixture = Fixture::with_pull_request(MINE).await;
    let dropped = fixture.scheduler.drop_task(project(), id(1), None);
    dropped.await.unwrap();
    let before = fixture.github.requests().len();
    fixture.ask().await;
    assert_eq!(fixture.github.requests().len(), before, "dropped");
}

/// The clock stands still while GitHub is asked, and moves on when nothing else is left to do.
#[tokio::test]
async fn one_that_github_cannot_merge_is_tried_ever_less_often_and_keeps_no_other_one() {
    let fixture = Fixture::about_to_merge().await;
    fixture.pass_and_push("echo two > two").await;
    update_events(&fixture.database(), SECOND_IS_EARLIER);
    fixture
        .github
        .lose_merges_of(1, "gh: Bad Gateway (HTTP 502)");
    pause();
    let mut following = JoinSet::new();
    following.spawn(fixture.scheduler.clone().follow_pull_requests(INTERVAL));

    // The first one after 0, 1, 3, 7, 15, 31, 63, and 123 minutes.
    let (mut tries, mut before) = (Vec::new(), fixture.github.requests().len());
    for minutes in [2, 24, 34, 60, 60] {
        sleep(Duration::from_mins(minutes)).await;
        tries.push(fixture.github.merge_tries());
        let asked = fixture.github.requests().len();
        // One question a minute, and for each try another one, the ways of merging, and the merge.
        let most = usize::try_from(minutes).unwrap() + 3 * 5 + 4;
        assert!(asked - before <= most, "{} in {minutes}", asked - before);
        before = asked;
    }
    // One of them is the second pull request.
    assert_eq!(tries, [3, 6, 7, 8, 9]);
    let second = fixture.store().task(id(2)).unwrap();
    assert_eq!(second.state, TaskState::Merged);
    let why = "Bad Gateway (HTTP 502)".to_owned();
    assert_eq!(fixture.reasons(), [(1, why)]);
}

/// Whoever goes on asking is kept out for longer.
#[tokio::test]
async fn a_rate_limit_ends_the_round_for_every_task() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.pass_and_push("echo two > two").await;
    update_events(&fixture.database(), SECOND_IS_EARLIER);
    let why = "You have exceeded a secondary rate limit (HTTP 403)";
    fixture.github.lose_merges(Some(&format!("gh: {why}")));
    for _ in 0..3 {
        fixture.round().await;
        assert_eq!(fixture.github.merge_tries(), 1);
        let told = [(1, why.to_owned()), (2, why.to_owned())];
        assert_eq!(fixture.reasons(), told);
        assert_eq!(fixture.count(is_failed), 0);
    }
}

/// It happens where several tasks merge, and says nothing against this one.
#[tokio::test]
async fn a_base_branch_that_moved_at_that_moment_is_no_refusal_and_no_reason_to_wait() {
    let mut fixture = Fixture::about_to_merge().await;
    let why = "Base branch was modified. Review and try the merge again. (HTTP 405)";
    fixture.github.lose_merges(Some(&format!("gh: {why}")));
    for tries in 1..=3 {
        fixture.round().await;
        assert_eq!(fixture.github.merge_tries(), tries);
        assert_eq!(fixture.reasons(), [(1, why.to_owned())]);
    }
    assert_eq!(fixture.count(is_failed), 0);
    fixture.github.lose_merges(None);
    fixture.round().await;
    fixture.assert_merged_once("GitHub knows the new base");
}

/// Not only the log says so.
#[tokio::test]
async fn whatever_keeps_nook_from_trying_is_said_to_those_who_follow_the_project() {
    type Change = fn(&Fixture);
    let cases: [(&str, Change); 2] = [
        ("it names no way to merge", |it| {
            it.github.allow_merges([false; 3], "MERGE");
        }),
        ("has not decided yet", |it| {
            it.github.leave_conflicts_undecided(true);
        }),
    ];
    for (expected, change) in cases {
        let mut fixture = Fixture::about_to_merge().await;
        fixture
            .round_with_change(1, async |it| {
                change(it);
            })
            .await;
        fixture.assert_not_merged(expected);
        let reasons = fixture.reasons();
        assert!(
            matches!(&reasons[..], [(1, why)] if why.contains(expected)),
            "{reasons:?}"
        );
        let (scheduler, name) = (&fixture.scheduler, project());
        let details = scheduler.task_details(&name, id(1)).await.unwrap();
        let listed = scheduler.tasks(&name).await.unwrap();
        for report in [&details.task, &listed[0]] {
            let merger = report.merge.merger.as_ref().unwrap();
            let why: Vec<_> = merger.why.iter().map(|it| (it.kind, &it.detail)).collect();
            let tries_again = (WhyKind::TriesAgain, &Some(reasons[0].1.clone()));
            assert_eq!(why, [tries_again]);
        }
    }
}

#[tokio::test]
async fn those_who_follow_the_project_are_woken_only_for_another_reason() {
    let fixture = Fixture::with_pull_request(MINE).await;
    let (scheduler, task) = (&fixture.scheduler, fixture.task());
    let mut told = scheduler.unmerged();
    for (why, is_news) in [("a fault", true), ("a fault", false), ("a limit", true)] {
        scheduler.note_not_merged_yet(&project(), &task, &crate::Error::other(why));
        assert_eq!(told.has_changed().unwrap(), is_news, "{why}");
        told.mark_unchanged();
    }
}

#[tokio::test]
async fn a_commit_of_github_that_git_cannot_fetch_is_a_reason_too() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.commit_on_github(|clone| {
        clone.write("other", "theirs\n");
    });
    let ssh = fixture.home.path().join("github/bin/ssh");
    write_executable(&ssh, "#!/bin/sh\necho 'ERROR: no login' >&2\nexit 1\n");
    for _ in 0..2 {
        fixture.round().await;
        fixture.assert_not_merged("nobody knows the base");
        let reasons = fixture.reasons();
        let is_said = matches!(&reasons[..], [(1, why)] if why.contains("no login"));
        assert!(is_said, "{reasons:?}");
    }

    // It writes the programs anew.
    fixture.github = FakeGitHub::at(fixture.home.path());
    fixture.round().await;
    fixture.assert_merged_once("Git can fetch it");
}

/// The second one is merged into another commit than the one that it was judged for.
#[tokio::test]
async fn the_next_one_waits_until_github_has_decided_about_the_new_base() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.pass_and_push("echo two > two").await;
    update_events(&fixture.database(), SECOND_IS_EARLIER);
    let is_merged = |fixture: &Fixture, of: u64| {
        let task = fixture.store().task(id(of)).unwrap();
        task.state == TaskState::Merged
    };
    fixture.round().await;
    assert!(is_merged(&fixture, 1) && !is_merged(&fixture, 2));
    assert_eq!(fixture.github.merge_tries(), 1);

    fixture.github.leave_conflicts_undecided(true);
    fixture.round().await;
    assert!(!is_merged(&fixture, 2));
    fixture.github.leave_conflicts_undecided(false);
    fixture.round().await;
    assert!(is_merged(&fixture, 2));
    assert_eq!(fixture.github.merges().len(), 2);
}

/// GitHub starts no workflow for the pull request while there is one, and none afterwards.
#[tokio::test]
async fn a_commit_that_had_a_conflict_is_left_to_a_person() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    fixture.round().await;
    fixture.assert_not_merged("a conflict");
    fixture.commit_on_github(|clone| {
        clone.write("code", "base\n");
    });
    for _ in 0..2 {
        fixture.round().await;
        fixture.assert_not_merged("it had a conflict");
        let never = ByNook::Never(Never::HadConflict);
        assert_eq!(fixture.task().merge_by_nook(false), never);
        let says = "✓ ready: it had a conflict, so you merge it";
        assert_eq!(fixture.readiness(), says);
    }
}

/// Such a run has no job, so no check shows it.
#[tokio::test]
async fn every_run_of_github_actions_has_to_end_well_also_without_a_job() {
    let mut fixture = Fixture::about_to_merge().await;
    let run = |ended| Suite {
        app: "github-actions",
        ended,
        workflow: Some("Tests"),
    };
    // It is there on every commit, queued for ever, and never has a check.
    let claude = Suite {
        app: "claude",
        ended: None,
        workflow: None,
    };
    fixture.github.set_suites(1, &[claude, run(None)]);
    fixture.round().await;
    fixture.assert_not_merged("a run waits");
    let waits = ByNook::NotYet(Wait::Checks);
    assert_eq!(fixture.task().merge_by_nook(false), waits);
    assert_eq!(fixture.readiness(), "✓ ready, nook merges it");

    // Another one of its group began, or it could not start.
    for (ended, said) in [
        ("CANCELLED", "cancelled"),
        ("STARTUP_FAILURE", "startup failure"),
    ] {
        fixture.github.set_suites(1, &[claude, run(Some(ended))]);
        fixture.round().await;
        fixture.assert_not_merged(ended);
        let not_passed = NotPassed {
            workflow: Some("Tests".to_owned()),
            ended: Some(said.to_owned()),
        };
        let never = ByNook::Never(Never::NotPassed(&not_passed));
        assert_eq!(fixture.task().merge_by_nook(false), never);
        assert_eq!(
            fixture.readiness(),
            "✓ ready: not all that GitHub ran ended well, so you merge it"
        );
    }

    // Such as one for a label, which skips the tests.
    let later = [claude, run(Some("CANCELLED")), run(Some("SKIPPED"))];
    fixture.github.set_suites(1, &later);
    fixture.round().await;
    fixture.assert_not_merged("the tests never ran");

    let again = [claude, run(Some("SUCCESS")), run(Some("SKIPPED"))];
    fixture.github.set_suites(1, &again);
    fixture.round().await;
    fixture.assert_merged_once("a person ran the same one again");
}

#[tokio::test]
async fn nothing_is_merged_if_the_workflows_of_the_base_branch_did_not_run() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.commit_on_github(|clone| {
        clone.write(".github/workflows/test.yaml", "on: push\n");
    });
    fixture
        .github
        .set_checks_of_jobs(1, &[(0, "other", Some("SUCCESS"))]);
    fixture.round().await;
    fixture.assert_not_merged("no job ran");
    let checks = fixture.status().base_now.map(|base| base.checks);
    assert_eq!(checks, Some(BaseChecks::Workflows));
    let never = ByNook::Never(Never::NothingRan);
    assert_eq!(fixture.task().merge_by_nook(false), never);
}

/// GitHub would leave them out, with what somebody decided in them.
#[tokio::test]
async fn a_rebase_of_merge_commits_is_left_to_a_person() {
    for (script, is_merged) in [(MERGES, false), (MINE, true)] {
        let mut fixture = Fixture::about_to_merge_after(script).await;
        fixture.github.allow_merges([false, false, true], "REBASE");
        fixture.round().await;
        if is_merged {
            fixture.assert_merged_once("no merge commits");
            let asked = json!({ "sha": fixture.task().commit, "merge_method": "rebase" });
            assert_eq!(fixture.github.merges(), [asked]);
        } else {
            fixture.assert_not_merged("merge commits");
            let task = fixture.task();
            let never = task.merge_by_nook(false);
            assert!(
                matches!(never, ByNook::Never(Never::Refused(why)) if why.contains("rebase")),
                "{never:?}"
            );
        }
    }
}

#[tokio::test]
async fn it_goes_into_the_merge_queue_once_and_never_again_after_a_person_took_it_out() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.have_merge_queue();
    fixture.round().await;
    let commits = [fixture.task().commit.unwrap()];
    assert_eq!(fixture.github.queuings(), commits);
    assert_eq!(fixture.readiness(), "▸ in the merge queue");
    fixture.github.take_out(1, "manual");
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.github.queuings(), commits);
    let never = ByNook::Never(Never::TakenOutOfQueue);
    assert_eq!(fixture.task().merge_by_nook(false), never);
}

#[tokio::test]
async fn nothing_goes_into_a_queue_that_would_keep_the_checks_from_running_or_leave_something_out()
{
    for (script, text, method, is_queued) in [
        (MINE, "Merge it", "\"SQUASH\"", true),
        (MINE, "Merge it\n\n[skip ci]", "\"SQUASH\"", false),
        (MINE, "Merge it", "\"REBASE\"", true),
        (MINE, "Merge it", "null", true),
        (MERGES, "Merge it", "\"SQUASH\"", true),
        (MERGES, "Merge it", "\"REBASE\"", false),
        // GitHub does not say how.
        (MERGES, "Merge it", "null", false),
    ] {
        let mut fixture = Fixture::about_to_merge_after(script).await;
        fixture.github.have_merge_queue();
        fixture.github.write_for_the_queue(text, method);
        fixture.round().await;
        let why = format!("{script} {text:?} {method}");
        assert_eq!(
            fixture.github.queuings().len(),
            usize::from(is_queued),
            "{why}"
        );
        assert_eq!(fixture.count(is_failed), usize::from(!is_queued), "{why}");
    }
}

/// GraphQL answers with errors also if something is wrong with GitHub itself.
#[tokio::test]
async fn a_merge_queue_that_refuses_it_is_told_from_one_that_does_not_answer() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.github.have_merge_queue();
    fixture
        .github
        .lose_merges(Some("gh: Something went wrong while executing your query"));
    fixture.round().await;
    assert_eq!(fixture.count(is_failed), 0);
    assert_eq!(fixture.reasons().len(), 1);

    fixture.github.lose_merges(None);
    fixture.github.refuse_merges(Some("Not allowed"));
    fixture.next_merge().await;
    assert_eq!(fixture.count(is_failed), 1);
    let task = fixture.task();
    let never = task.merge_by_nook(false);
    assert_eq!(never, ByNook::Never(Never::Refused("Not allowed")));
}

pub(super) fn is_started(event: &Event) -> bool {
    matches!(event, Event::MergeStarted(_))
}

pub(super) fn is_failed(event: &Event) -> bool {
    matches!(event, Event::MergeFailed(_))
}
