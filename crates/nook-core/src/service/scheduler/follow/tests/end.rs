use nook_test_support::git;
use serde_json::json;
use strum::VariantArray as _;

use super::*;
use crate::Error;
use crate::records::pull_request::{MergeMethod, MergePlan, MergeTarget, reviews_said};
use crate::records::task::Seen;
use crate::service::scheduler::fixture::until;

impl Fixture {
    /// Nook has not heard yet that the pull request can be merged.
    async fn ready_to_merge() -> Self {
        let fixture = Self::with_pull_request("echo mine > code").await;
        fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
        fixture
    }

    async fn plan_merge(&self) -> Result<MergePlan, Error> {
        self.scheduler.plan_merge(project(), id(1)).await
    }

    async fn confirm(&self, target: MergeTarget, method: MergeMethod) -> Result<Task, Error> {
        let merged = self
            .scheduler
            .merge_pull_request(project(), id(1), target, Some(method));
        merged.await
    }

    async fn close(&self, number: u64) -> Result<Task, Error> {
        self.close_because(number, None).await
    }

    async fn close_because(&self, number: u64, reason: Option<&str>) -> Result<Task, Error> {
        let reason = reason.map(str::to_owned);
        let scheduler = &self.scheduler;
        let closed = scheduler.close_pull_request(project(), id(1), number, reason);
        closed.await
    }

    fn code_on_main(&self) -> String {
        let remote = self.github.repository();
        let remote = remote.to_str().unwrap();
        self.repo.git(&["--git-dir", remote, "show", "main:code"])
    }
}

async fn merges(method: MergeMethod, name: &str, parents: usize) {
    let fixture = Fixture::pushed_here("echo mine > code").await;
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    let worktree = fixture.details().await.worktree;
    let commit = fixture.github.branch("nook/1").unwrap();

    let plan = fixture.plan_merge().await.unwrap();
    let expected = MergeTarget {
        repository: "yournook/app".to_owned(),
        number: 1,
        base: "main".to_owned(),
        commit: commit.clone(),
        into_queue: false,
    };
    assert_eq!(plan.target, expected);
    assert_eq!(plan.title, fixture.task().pull_request.unwrap().title);
    assert_eq!(plan.methods, MergeMethod::VARIANTS);
    assert_eq!((plan.checks, plan.reviews.len()), (1, 0));
    assert_eq!(fixture.code_on_main(), "base");

    let task = fixture.confirm(plan.target.clone(), method).await.unwrap();

    assert_eq!((task.state, &*task.reason), (TaskState::Merged, "PR #1"));
    assert!(!worktree.exists());
    assert_eq!(fixture.code_on_main(), "mine");
    let remote = fixture.github.repository();
    let remote = remote.to_str().unwrap();
    let log = ["--git-dir", remote, "log", "-1", "--format=%P", "main"];
    assert_eq!(fixture.repo.git(&log).split(' ').count(), parents);
    let asked = json!({ "sha": commit, "merge_method": name });
    assert_eq!(fixture.github.merges(), [asked]);

    let again = fixture.confirm(plan.target, method).await.unwrap();
    assert_eq!(again.state, TaskState::Merged);
    assert_eq!(fixture.github.merges().len(), 1);
}

#[tokio::test]
async fn a_confirmed_merge_is_done_on_github_and_closes_the_task() {
    merges(MergeMethod::Merge, "merge", 2).await;
}

#[tokio::test]
async fn a_confirmed_squash_is_done_on_github_and_closes_the_task() {
    merges(MergeMethod::Squash, "squash", 1).await;
}

#[tokio::test]
async fn a_confirmed_rebase_is_done_on_github_and_closes_the_task() {
    merges(MergeMethod::Rebase, "rebase", 1).await;
}

#[tokio::test]
async fn the_plan_has_only_what_the_repository_allows() {
    let fixture = Fixture::ready_to_merge().await;
    fixture.github.allow_merges([true, true, false], "SQUASH");
    let plan = fixture.plan_merge().await.unwrap();
    assert_eq!(plan.methods, [MergeMethod::Squash, MergeMethod::Merge]);

    fixture.github.allow_merges([false; 3], "MERGE");
    let error = fixture.plan_merge().await.unwrap_err();
    assert!(matches!(error, Error::GitHub { .. }), "{error}");
}

#[tokio::test]
async fn nothing_is_merged_while_the_branch_has_a_commit_of_a_person_or_cannot_be_read() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    let method = MergeMethod::Merge;
    let worktree = fixture.details().await.worktree;
    fs::write(worktree.join("more"), "x").unwrap();
    let git = |args: &[&str]| git(&worktree, args);
    git(&["add", "more"]);
    git(&["commit", "--quiet", "-m", "Correct it"]);
    let lacks = "the branch has 1 commit by you that is not in pull request #1; let the gates run \
                 on it with c, or undo it";
    let error = fixture.confirm(target.clone(), method).await.unwrap_err();
    assert_eq!(error.to_string(), lacks);
    let error = fixture.plan_merge().await.unwrap_err();
    assert_eq!(error.to_string(), lacks);

    git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    fixture.plan_merge().await.unwrap();
    let place = fixture.repo.path().join(".git/refs/heads/nook/1");
    let good = fs::read_to_string(&place).unwrap();
    fs::write(&place, format!("{}\n", "1".repeat(40))).unwrap();
    let unknown = "pull request #1 is not merged, because nook cannot tell whether the branch has \
                   commits that are not in it";
    for refused in [
        fixture.plan_merge().await.unwrap_err(),
        fixture.confirm(target.clone(), method).await.unwrap_err(),
    ] {
        assert!(refused.to_string().starts_with(unknown), "{refused}");
    }
    assert_eq!(fixture.github.merges(), Vec::<serde_json::Value>::new());

    fs::write(&place, good).unwrap();
    let merged = fixture.confirm(target, method).await.unwrap();
    assert_eq!(merged.state, TaskState::Merged);
}

#[tokio::test]
async fn settings_that_are_not_valid_keep_only_a_branch_with_new_commits_from_being_merged() {
    let fixture = Fixture::ready_to_merge().await;
    fixture.repo.write_nook_toml("no = 'project\n");
    fixture.repo.commit("a typo");
    let target = fixture.plan_merge().await.unwrap().target;

    let worktree = fixture.details().await.worktree;
    git(
        &worktree,
        &["commit", "--quiet", "--allow-empty", "-m", "Correct it"],
    );
    let refused = fixture.plan_merge().await.unwrap_err();
    let says = "the branch has 1 newer commit that is not in pull request #1";
    assert!(refused.to_string().contains(says), "{refused}");

    git(&worktree, &["reset", "--quiet", "--hard", "HEAD~1"]);
    fixture.confirm(target, MergeMethod::Merge).await.unwrap();
    assert_eq!(fixture.github.merges().len(), 1);
}

#[tokio::test]
async fn only_what_the_user_confirmed_is_merged() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    let others = [
        MergeTarget {
            repository: "yournook/other".to_owned(),
            ..target.clone()
        },
        MergeTarget {
            number: 2,
            ..target.clone()
        },
        MergeTarget {
            base: "next".to_owned(),
            ..target.clone()
        },
        MergeTarget {
            commit: "c0ffee".to_owned(),
            ..target
        },
    ];
    for other in others {
        let error = fixture
            .confirm(other, MergeMethod::Merge)
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "the pull request of task 1 is not as you confirmed it, so nothing was merged; look \
             at it again"
        );
    }
    assert_eq!(fixture.code_on_main(), "base");
    assert_eq!(fixture.task().state, TaskState::Passed);
}

#[tokio::test]
async fn what_happened_on_github_since_the_plan_stops_the_merge() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);

    let refused = fixture.confirm(target, MergeMethod::Merge).await;
    let error = refused.unwrap_err();

    let expected = "pull request #1 cannot be merged now: CI failed: test";
    assert_eq!(error.to_string(), expected);
    assert_eq!(fixture.code_on_main(), "base");
}

#[tokio::test]
async fn a_pull_request_with_a_conflict_is_not_merged() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });

    let refused = fixture.confirm(target, MergeMethod::Merge).await;

    let expected = "pull request #1 cannot be merged now: conflicts with main";
    assert_eq!(refused.unwrap_err().to_string(), expected);
    let error = fixture.plan_merge().await.unwrap_err();
    assert_eq!(error.to_string(), expected);
    assert_eq!(fixture.code_on_main(), "theirs");
    assert_eq!(fixture.github.merges(), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn a_push_at_the_moment_of_the_merge_is_not_merged() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    let other = fixture.github.push_before_merge("nook/1");

    let refused = fixture.confirm(target, MergeMethod::Merge).await;

    let expected = "pull request #1 was not merged: \
                    Head branch was modified. Review and try the merge again. (HTTP 409)";
    assert_eq!(refused.unwrap_err().to_string(), expected);
    assert_eq!(fixture.github.branch("nook/1"), Some(other));
    assert_eq!(fixture.code_on_main(), "base");
    assert_eq!(fixture.github.merges(), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn a_commit_from_elsewhere_is_named_and_not_merged() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    let other = fixture.commit_to_the_pull_request();
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.github.set_reviews(1, &[("r1", "mika", "APPROVED")]);

    let refused = fixture.confirm(target.clone(), MergeMethod::Merge).await;

    let expected = "pull request #1 has commits that no gate checked, \
                    so merge it at https://github.com/yournook/app/pull/1";
    assert_eq!(refused.unwrap_err().to_string(), expected);
    let error = fixture.plan_merge().await.unwrap_err();
    assert_eq!(error.to_string(), expected);
    let said = "has other commits, ✓ checks passed";
    assert_eq!(fixture.readiness(), said);
    assert_eq!(fixture.problems(), Vec::<String>::new());
    let status = fixture.status();
    assert_eq!(status.commit, other);
    assert_eq!(reviews_said(&status.reviews), "approved by mika");
    assert_eq!(
        fixture.details().await.about_other_commits(),
        Some("no gate checked them, so merge it on GitHub")
    );

    fixture.github.set_checks(1, &[("test", Some("FAILURE"))]);
    let error = fixture.plan_merge().await.unwrap_err();
    let failed = "pull request #1 cannot be merged now: CI failed: test";
    assert_eq!(error.to_string(), failed);
    assert_eq!(fixture.problems(), ["CI failed: test"]);
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.commit_on_github(|clone| {
        clone.write("code", "theirs\n");
    });
    fixture.plan_merge().await.unwrap_err();
    assert_eq!(fixture.problems(), ["conflicts with main"]);

    assert_eq!(fixture.code_on_main(), "theirs");
    assert_eq!(fixture.github.merges(), Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn right_after_a_push_nook_waits_until_github_names_the_new_commit() {
    let mut fixture = Fixture::ready_to_merge().await;
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
    let pushed_before = fixture.github.branch("nook/1").unwrap();
    let tree = format!("{pushed_before}^{{tree}}");
    let author = ["-c", "user.name=Mika", "-c", "user.email=mika@example.com"];
    let commit = ["commit-tree", &tree, "-m", "Without a parent"];
    let remote = fixture.github.repository();
    let forced = nook_test_support::git(&remote, &[&author[..], &commit[..]].concat());
    fixture.github_names(&forced);
    fixture.round().await;
    assert_eq!(fixture.status().commit, forced);
    fixture.github_names(&pushed_before);

    fixture.talk().await;
    let task = fixture.say("echo ours > code").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    fixture.push(id(1)).await;
    let pushed = fixture.github.branch("nook/1").unwrap();
    assert_ne!(pushed, pushed_before);
    let target = MergeTarget {
        repository: "yournook/app".to_owned(),
        number: 1,
        base: "main".to_owned(),
        commit: pushed.clone(),
        into_queue: false,
    };
    let never_named = fixture.repo.head();

    for behind in [pushed_before, forced, never_named] {
        fixture.github_names(&behind);
        fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
        let refused = fixture.confirm(target.clone(), MergeMethod::Merge).await;

        let expected = "pull request #1 cannot be merged now: \
                        GitHub has not decided about its last commit yet";
        assert_eq!(refused.unwrap_err().to_string(), expected, "{behind}");
        assert_eq!(fixture.readiness(), "▸ waits for GitHub", "{behind}");
        assert_eq!(fixture.status().commit, pushed, "{behind}");
        assert_eq!(fixture.details().await.about_other_commits(), None);
    }
    assert_eq!(fixture.github.merges(), Vec::<serde_json::Value>::new());

    fixture.github_names(&pushed);
    fixture.github.set_checks(1, &[("test", Some("SUCCESS"))]);
    fixture.round().await;
    assert_eq!(fixture.readiness(), "✓ ready to merge");
}

#[tokio::test]
async fn the_plan_has_what_the_reviews_say() {
    let fixture = Fixture::ready_to_merge().await;
    fixture.github.set_reviews(1, &[("r1", "mika", "APPROVED")]);
    let plan = fixture.plan_merge().await.unwrap();
    assert_eq!(reviews_said(&plan.reviews), "approved by mika");
}

#[tokio::test]
async fn a_merge_that_github_refuses_says_why_and_changes_nothing() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    fixture
        .github
        .refuse_merges(Some("At least 1 approving review is required"));

    let refused = fixture.confirm(target.clone(), MergeMethod::Merge).await;

    let expected = "pull request #1 was not merged: \
                    At least 1 approving review is required (HTTP 405)";
    assert_eq!(refused.unwrap_err().to_string(), expected);
    assert_eq!(fixture.task().state, TaskState::Passed);

    fixture.github.refuse_merges(None);
    let merged = fixture.confirm(target, MergeMethod::Merge).await.unwrap();
    assert_eq!(merged.state, TaskState::Merged);
}

#[tokio::test]
async fn a_task_without_a_pull_request_has_nothing_to_merge_or_to_close() {
    let fixture = Fixture::with_first().await;
    let expected = "task 1 has no open pull request";
    let error = fixture.plan_merge().await.unwrap_err();
    assert_eq!(error.to_string(), expected);
    let error = fixture.close(1).await.unwrap_err();
    assert_eq!(error.to_string(), expected);
}

#[tokio::test]
async fn a_closed_pull_request_leaves_the_task_and_its_branches() {
    let fixture = Fixture::pushed_here("echo mine > code").await;
    let commit = fixture.github.branch("nook/1");

    let error = fixture.close(2).await.unwrap_err();
    assert_eq!(error.to_string(), "task 1 has no open pull request");
    fixture.github.refuse_closes(Some("Must have write access"));
    let error = fixture.close(1).await.unwrap_err();
    let expected = "pull request #1 was not closed: Must have write access (HTTP 403)";
    assert_eq!(error.to_string(), expected);
    assert_eq!(fixture.status().state, PullRequestState::Open);
    fixture.github.refuse_closes(None);

    let task = fixture.close(1).await.unwrap();

    assert_eq!(fixture.github.comments(1), Vec::<String>::new());
    assert_eq!(task.state, TaskState::Passed);
    assert!(task.worktree.exists());
    assert_eq!(fixture.problems(), ["was closed without a merge"]);
    assert_eq!(fixture.github.branch("nook/1"), commit);
    assert_eq!(fixture.code_on_main(), "base");

    let events = fixture.events();
    fixture.close(1).await.unwrap();
    assert_eq!(fixture.events(), events);
    let error = fixture.plan_merge().await.unwrap_err();
    let expected = "pull request #1 cannot be merged now: was closed without a merge";
    assert_eq!(error.to_string(), expected);
}

#[tokio::test]
async fn the_reason_is_on_the_pull_request_before_it_is_closed() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let reason = "Another way\nis \"better\".";

    let github = &fixture.github;
    github.refuse_comments(Some("Resource not accessible"));
    let error = fixture.close_because(1, Some(reason)).await.unwrap_err();
    let expected = "pull request #1 was not closed: the reason could not be written there: \
                    Resource not accessible (HTTP 403)";
    assert_eq!(error.to_string(), expected);
    assert_eq!(fixture.status().state, PullRequestState::Open);
    github.refuse_comments(None);

    github.refuse_closes(Some("Try again"));
    fixture.close_because(1, Some(reason)).await.unwrap_err();
    assert_eq!(github.comments(1), [reason]);
    github.set_comments(1, &[("dev", "OWNER", reason)]);
    github.refuse_closes(None);

    let task = fixture.close_because(1, Some(reason)).await.unwrap();

    assert_eq!(task.state, TaskState::Passed);
    assert_eq!(github.comments(1), [reason]);
    assert_eq!(fixture.problems(), ["was closed without a merge"]);
    assert_eq!(github.merges(), Vec::<serde_json::Value>::new());
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[tokio::test]
async fn a_pull_request_stays_open_if_the_task_runs_again_while_github_is_asked() {
    let reason = "Another way";
    // The second answer is the one to the comment, which is written by then.
    for (answers, comments) in [(&["first"][..], &[][..]), (&["first", "second"], &[reason])] {
        let mut fixture = Fixture::pushed_here("echo mine > code").await;
        let (github, task) = (&fixture.github, fixture.store().task(id(1)).unwrap());
        let seen = Seen {
            task: task.id,
            run: Some(task.runs),
        };
        github.hold_next_answer(answers[0]);
        let close =
            { &fixture.scheduler }.close_pull_request(project(), seen, 1, Some(reason.to_owned()));
        let runs_again = async {
            for (at, answer) in answers.iter().enumerate() {
                until("GitHub is asked", || github.held(answer).exists()).await;
                if let Some(next) = answers.get(at + 1) {
                    github.hold_next_answer(next);
                } else {
                    let update = StateChanged::new(task.state, Trigger::Update, "test".to_owned());
                    let mut store = fixture.store();
                    store.change_state(task.id, update.unwrap()).unwrap();
                }
                github.hand_out(answer);
            }
        };

        let (result, ()) = tokio::join!(close, runs_again);

        let error = result.unwrap_err();
        assert!(matches!(error, Error::TaskRanAgain { .. }), "{error}");
        assert_eq!(github.comments(1), comments);
        fixture.round().await;
        assert_eq!(fixture.status().state, PullRequestState::Open);
    }
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
/// Otherwise the answer would be that the pull request of the later run was closed as asked.
#[tokio::test]
async fn to_close_what_is_closed_already_is_refused_too_if_the_task_ran_again() {
    let fixture = Fixture::pushed_here("echo mine > code").await;
    let task = fixture.close(1).await.unwrap();
    let close = |run| {
        let run = Some(run);
        let seen = Seen { task: task.id, run };
        { &fixture.scheduler }.close_pull_request(project(), seen, 1, None)
    };

    close(task.runs).await.unwrap();
    let error = close(task.runs + 1).await.unwrap_err();

    assert!(matches!(error, Error::TaskRanAgain { .. }), "{error}");
}

#[tokio::test]
async fn a_reason_that_nook_keeps_in_another_form_is_written_once() {
    for reason in ["a".repeat(5000), " Another\r\nway \n".to_owned()] {
        let fixture = Fixture::with_pull_request("echo mine > code").await;
        let github = &fixture.github;
        github.refuse_closes(Some("Try again"));
        fixture.close_because(1, Some(&reason)).await.unwrap_err();
        github.set_comments(1, &[("dev", "OWNER", &reason)]);
        github.refuse_closes(None);

        fixture.close_because(1, Some(&reason)).await.unwrap();

        assert_eq!(github.comments(1), [reason]);
    }
}

#[tokio::test]
async fn another_comment_does_not_stand_for_the_reason() {
    let fixture = Fixture::with_pull_request("echo mine > code").await;
    let on_a_line = [("mika", "code", 1, "No", false)];
    fixture.github.set_line_comments(1, &on_a_line);
    fixture.github.set_comments(1, &[("mika", "MEMBER", "Yes")]);

    fixture.close_because(1, Some("No")).await.unwrap();

    assert_eq!(fixture.github.comments(1), ["No"]);
}

#[tokio::test]
async fn a_pull_request_is_not_ended_while_its_task_is_pushed() {
    let fixture = Fixture::ready_to_merge().await;
    let target = fixture.plan_merge().await.unwrap().target;
    let pushing = Pushing::new(&fixture.scheduler, &project(), id(1)).unwrap();

    let merged = fixture.confirm(target, MergeMethod::Merge).await;
    let closed = fixture.close(1).await;
    drop(pushing);

    for refused in [merged, closed] {
        let error = refused.unwrap_err();
        assert!(matches!(error, Error::PushInProgress { .. }), "{error}");
    }
    assert_eq!(fixture.status().state, PullRequestState::Open);
}

#[tokio::test]
async fn a_push_that_soon_ends_without_a_pull_request_does_not_stop_a_drop() {
    let fixture = Fixture::with_first().await;
    let pushing = Pushing::new(&fixture.scheduler, &project(), id(1)).unwrap();
    let scheduler = fixture.scheduler.clone();
    let dropped = tokio::spawn(async move { scheduler.drop_task(project(), id(1), None).await });
    sleep(Duration::from_millis(200)).await;
    assert!(!dropped.is_finished());
    // Without the wait, it would not have ended yet either, but would have begun.
    let closing = fixture
        .scheduler
        .running()
        .as_ref()
        .map(|it| it.closing.clone());
    assert_eq!(closing, Some(Vec::new()));
    drop(pushing);

    let dropped = dropped.await.unwrap().unwrap();

    assert_eq!(dropped.task.state, TaskState::Dropped);
}

#[tokio::test]
async fn a_task_that_got_a_pull_request_since_it_was_read_is_not_kept_from_pushing() {
    let fixture = Fixture::new();
    let seen = fixture.run("echo mine > code").await;
    fixture.push(id(1)).await;
    let store = fixture.store();
    let keep = |task: &Task| {
        let kept = fixture
            .scheduler
            .keep_from_pushing(&store, &project(), task);
        kept.map(drop)
    };

    let error = keep(&seen).unwrap_err();

    assert!(matches!(error, Error::PushInProgress { .. }), "{error}");
    keep(&store.task(id(1)).unwrap()).unwrap();
}
