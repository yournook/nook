//! Merging without a person. In all of these tests, GitHub is asked how often it got a merge, and
//! [`killed_while_merging`] does that for a daemon that is killed.
//!
//! [`killed_while_merging`]: super::killed_while_merging

use nook_protocol::event::{HoldBy, MergeHeld};
use nook_protocol::pull_request::{BaseChecks, ByNook, Held, Never, Wait};
use serde_json::json;

use super::*;

const MINE: &str = "echo mine > code";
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

    #[track_caller]
    fn assert_not_merged(&self, why: &str) {
        assert_eq!(self.github.merge_tries(), 0, "{why}");
        assert!(!self.task().state.is_closed(), "{why}");
    }

    #[track_caller]
    fn assert_held(&self, by: Held, why: &str) {
        let held = ByNook::Held(vec![by]);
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

/// Without both files, GitHub gets the questions that it always got, and nothing is recorded.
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
            [MergeHeld { held: true, by }],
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

#[tokio::test]
async fn a_person_can_hold_it_back_or_stop_the_project_until_it_begins() {
    let mut fixture = Fixture::about_to_merge().await;
    let hold = async |it: &Fixture, held| {
        let held = it.scheduler.hold_merge(project(), id(1), held);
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
    assert_eq!(fixture.readiness(), "✓ ready to merge");

    fixture.github.refuse_merges(None);
    let released = fixture.scheduler.hold_merge(project(), id(1), false);
    released.await.unwrap();
    fixture.round().await;
    fixture.assert_merged_once("a person allowed it");
}

/// Nobody knows then what GitHub did, so it is asked first.
#[tokio::test]
async fn a_merge_without_an_answer_is_not_taken_for_a_refused_one() {
    let mut fixture = Fixture::about_to_merge().await;
    for why in ["gh: Bad Gateway (HTTP 502)", "gh: connection reset by peer"] {
        fixture.github.lose_merges(Some(why));
        fixture.round().await;
        assert_eq!(fixture.count(is_failed), 0, "{why}");
    }
    assert_eq!(fixture.github.merge_tries(), 2);
    assert_eq!(fixture.count(is_started), 1);
    fixture.github.lose_merges(None);

    fixture.github.lose_answers(true);
    fixture.round().await;
    fixture.assert_merged_once("only the answer was lost");
    assert_eq!(fixture.github.merge_tries(), 3);
}

/// The second one is merged into another commit than the one that it was judged for.
#[tokio::test]
async fn the_next_one_waits_until_github_has_decided_about_the_new_base() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.pass_and_push("echo two > two").await;
    update_events(
        &fixture.database(),
        &format!("recorded_at = recorded_at - 180000 WHERE task_id = 2 AND kind = '{PUSHED}'"),
    );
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

/// Only then does GitHub start the workflows of the pull request.
#[tokio::test]
async fn the_checks_have_their_time_anew_once_a_conflict_is_gone() {
    let mut fixture = Fixture::about_to_merge().await;
    fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    fixture.round().await;
    fixture.assert_not_merged("a conflict");
    assert!(matches!(
        fixture.status().mergeability,
        Mergeability::Conflict(_)
    ));
    fixture.commit_on_github(|clone| {
        clone.write("code", "base\n");
    });
    for _ in 0..2 {
        fixture.round().await;
        let task = fixture.task();
        let waits = task.merge_by_nook(false);
        assert_eq!(waits, ByNook::NotYet(Wait::Checks));
        // A person does not wait for that.
        assert_eq!(fixture.readiness(), "✓ ready to merge");
    }

    fixture.make_earlier(NAMED, Duration::from_mins(2));
    fixture.round().await;
    fixture.assert_merged_once("the checks had their time");
}

/// A run that waits for another one of its group has no job, so no check shows it.
#[tokio::test]
async fn a_run_of_github_actions_without_a_job_keeps_it_from_the_merge() {
    let mut fixture = Fixture::about_to_merge().await;
    let suites = [("other", "QUEUED"), ("github-actions", "QUEUED")];
    fixture.github.set_suites(1, &suites);
    fixture.round().await;
    fixture.assert_not_merged("a run waits");
    let waits = ByNook::NotYet(Wait::Checks);
    assert_eq!(fixture.task().merge_by_nook(false), waits);
    assert_eq!(fixture.readiness(), "✓ ready to merge");

    // An app that never checks anything has one all the same.
    let suites = [("other", "QUEUED"), ("github-actions", "COMPLETED")];
    fixture.github.set_suites(1, &suites);
    fixture.round().await;
    fixture.assert_merged_once("the run has ended");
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
    const MERGES: &str = "git checkout -q -b side && echo side > side && git add side && \
                          git commit -q -m side && git checkout -q - && echo mine > code && \
                          git commit -q -am mine && git merge -q --no-ff -m both side && \
                          git branch -q -D side";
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
    let refused = fixture.scheduler.hold_merge(project(), id(1), true).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("is in the merge queue"), "{refused}");

    fixture.github.take_out(1, "manual");
    fixture.round().await;
    fixture.round().await;
    assert_eq!(fixture.github.queuings(), commits);
    let never = ByNook::Never(Never::TakenOutOfQueue);
    assert_eq!(fixture.task().merge_by_nook(false), never);
}

#[tokio::test]
async fn nothing_goes_into_a_queue_whose_message_would_keep_the_checks_from_running() {
    for (text, method, is_queued) in [
        ("Merge it", "\"SQUASH\"", true),
        ("Merge it\n\n[skip ci]", "\"SQUASH\"", false),
        ("Merge it", "null", true),
    ] {
        let mut fixture = Fixture::about_to_merge().await;
        fixture.github.have_merge_queue();
        fixture.github.write_for_the_queue(text, method);
        fixture.round().await;
        let why = format!("{text:?} {method}");
        assert_eq!(
            fixture.github.queuings().len(),
            usize::from(is_queued),
            "{why}"
        );
        assert_eq!(fixture.count(is_failed), usize::from(!is_queued), "{why}");
    }
}

pub(super) fn is_started(event: &Event) -> bool {
    matches!(event, Event::MergeStarted(_))
}

pub(super) fn is_failed(event: &Event) -> bool {
    matches!(event, Event::MergeFailed(_))
}
