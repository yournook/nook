use std::fs;

use super::{NewTask, Work};
use crate::Error;
use crate::issue::Issue;
use crate::scheduler::fixture::{App, DO_NOTHING};
use crate::task::{Task, TaskState};

impl App {
    /// Starts a task from an issue with `title`, and waits for its end.
    async fn start(&self, branch: Option<&str>, title: &str) -> Result<Task, Error> {
        let new = NewTask {
            branch: branch.map(str::to_owned),
            issue: Some(Issue {
                number: 52,
                url: "https://github.com/yournook/app/issues/52".to_owned(),
                title: title.to_owned(),
                body: String::new(),
            }),
            ..NewTask::new(self.project.clone(), Work::Prompt(title.to_owned()))
        };
        let task = self.scheduler.request(new).await?;
        self.scheduler.wait(&self.project, task.id).await
    }

    /// The branch of a task whose name the user did not touch. It has started.
    #[track_caller]
    fn branch_of(&self, task: Result<Task, Error>) -> String {
        let task = task.unwrap();
        assert_eq!(task.state, TaskState::NeedsReview, "{task:?}");
        let worktrees = self.nook.worktrees(&self.project);
        let directory = task.branch.replace('/', "-");
        assert_eq!(task.worktree, worktrees.join(directory));
        assert!(task.worktree.join("nook.toml").exists(), "{task:?}");
        self.repo.git(&[
            "rev-parse",
            "--verify",
            &format!("refs/heads/{}", task.branch),
        ]);
        task.branch
    }
}

#[tokio::test]
async fn a_task_from_an_issue_gets_a_free_name_whatever_has_the_one_from_the_title() {
    let fixture = App::new(DO_NOTHING);
    fixture.repo.git(&["branch", "Fix-Local"]);
    fixture.repo.git(&["branch", "fix/login"]);
    let on_origin = "refs/remotes/origin/fix-remote";
    fixture.repo.git(&["update-ref", on_origin, "HEAD"]);
    let left_over = fixture
        .nook
        .worktrees(&fixture.project)
        .join("fix-left-over");
    fs::create_dir_all(left_over).unwrap();
    for (title, branch) in [
        ("Fix the crash", "fix-the-crash"),
        ("Fix the crash!", "fix-the-crash-2"),
        ("Fix the crash?", "fix-the-crash-3"),
        ("Fix local", "fix-local-2"),
        ("Fix", "fix-2"),
        ("Fix remote", "fix-remote-2"),
        ("Fix left over", "fix-left-over-2"),
        ("直す", "issue-52"),
        ("直して", "issue-52-2"),
    ] {
        let task = fixture.start(None, title).await;
        assert_eq!(fixture.branch_of(task), branch, "{title:?}");
    }

    // The worktree of this one is `a-b`.
    fixture.start(Some("a/b"), "Other").await.unwrap();
    let task = fixture.start(None, "A b").await;
    assert_eq!(fixture.branch_of(task), "a-b-2");

    // Only the record of this one is left, but its branch may be on GitHub.
    let task = fixture.start(None, "Fix it").await.unwrap();
    let worktree = task.worktree.to_str().unwrap();
    fixture
        .repo
        .git(&["worktree", "remove", "--force", worktree]);
    fixture.repo.git(&["branch", "-D", "fix-it"]);
    let task = fixture.start(None, "Fix it").await;
    assert_eq!(fixture.branch_of(task), "fix-it-2");
}

impl App {
    /// The branch of a new task without an issue. It has started.
    async fn branch_without_issue(&self) -> String {
        let task = self.scheduler.request(self.new_task()).await.unwrap();
        self.branch_of(self.scheduler.wait(&self.project, task.id).await)
    }
}

#[tokio::test]
async fn a_task_without_an_issue_gets_a_branch_also_next_to_a_branch_nook() {
    for (there, branches) in [
        ("refs/heads/nook", ["nook-1", "nook-2-2"]),
        ("refs/heads/Nook", ["nook-1", "nook-2-2"]),
        ("refs/remotes/origin/nook", ["nook-1", "nook-2-2"]),
        // This one is in the way of nothing.
        ("refs/heads/nook-x", ["nook/1", "nook/2"]),
    ] {
        let app = App::new(DO_NOTHING);
        app.repo.git(&["update-ref", there, "HEAD"]);
        app.repo.git(&["branch", "nook-2"]);
        for branch in branches {
            assert_eq!(app.branch_without_issue().await, branch, "{there}");
        }
    }
}

#[tokio::test]
async fn a_task_without_an_issue_gets_no_branch_below_one_that_another_task_had() {
    let app = App::new(DO_NOTHING);
    let task = app.start(Some("nook"), "Fix it").await.unwrap();
    // Only the record of it is left, but its branch may be on GitHub.
    let worktree = task.worktree.to_str().unwrap();
    app.repo.git(&["worktree", "remove", "--force", worktree]);
    app.repo.git(&["branch", "-D", "nook"]);

    assert_eq!(app.branch_without_issue().await, "nook-2");
}

#[tokio::test]
async fn a_name_that_the_user_typed_is_refused_if_it_cannot_be_next_to_another() {
    let app = App::new(DO_NOTHING);
    app.repo.git(&["branch", "fix"]);
    app.repo.git(&["branch", "add/menu"]);
    app.repo
        .git(&["update-ref", "refs/remotes/origin/far", "HEAD"]);
    // This one ends and stays open, and Git does not have its branch anymore.
    let open = app.start(Some("open/x"), "Open").await.unwrap();
    app.repo.git(&[
        "worktree",
        "remove",
        "--force",
        open.worktree.to_str().unwrap(),
    ]);
    app.repo.git(&["branch", "-D", "open/x"]);

    for (name, other, taken) in [
        ("fix/login", "fix", "in the repository"),
        ("Fix/login", "fix", "in the repository"),
        ("add", "add/menu", "in the repository"),
        ("far/away", "far", "in the repository"),
        ("open", "open/x", "used by task 1"),
        ("open/x/y", "open/x", "used by task 1"),
        ("Open-X", "open/x", "used by task 1"),
    ] {
        let refused = app.start(Some(name), "Fix it").await.unwrap_err();
        let says =
            format!("the branch {name:?} cannot be next to {other:?}, which is already {taken}");
        assert_eq!(refused.to_string(), says);
    }

    // None of them has made a task.
    let task = app.start(Some("fixes/login"), "Fix it").await;
    assert_eq!(task.as_ref().unwrap().id.get(), 2);
    assert_eq!(app.branch_of(task), "fixes/login");
}

#[tokio::test]
async fn a_name_that_the_user_typed_makes_a_task_also_if_the_repository_has_that_branch() {
    let app = App::new(DO_NOTHING);
    app.repo.git(&["branch", "mine"]);
    let task = app.start(Some("mine"), "Fix it").await.unwrap();
    assert_eq!(task.state, TaskState::Error);
    assert_eq!(
        task.reason,
        "the branch \"mine\" already exists, so the task was not started"
    );
}

#[tokio::test]
async fn a_name_that_the_user_typed_can_be_below_that_of_a_closed_task() {
    let app = App::new(DO_NOTHING);
    let task = app.start(Some("fix"), "Fix it").await.unwrap();
    let dropped = app
        .scheduler
        .drop_task(app.project.clone(), task.id, None)
        .await;
    dropped.unwrap();
    app.repo.git(&["branch", "-D", "fix"]);

    let task = app.start(Some("fix/login"), "Fix it").await;
    assert_eq!(app.branch_of(task), "fix/login");
}

#[tokio::test]
async fn a_request_opens_the_store_before_it_locks_what_all_projects_share() {
    let app = App::new(DO_NOTHING);
    app.opens_the_store_before_it_locks(|scheduler| {
        scheduler.request_now(app.new_task(), None).unwrap();
    });
}

#[tokio::test]
async fn a_name_that_the_user_typed_is_taken_as_it_is_or_refused() {
    let fixture = App::new(DO_NOTHING);
    let task = fixture.start(Some("mine"), "Fix the crash").await.unwrap();
    assert_eq!(task.branch, "mine");
    let again = fixture.start(Some("mine"), "Fix the crash").await;
    assert_eq!(
        again.unwrap_err().to_string(),
        "the branch \"mine\" is already used by task 1"
    );
    let wrong = fixture.start(Some("a..b"), "Fix the crash").await;
    assert_eq!(
        wrong.unwrap_err().to_string(),
        "\"a..b\" is not a valid branch name"
    );
}
