use std::fs;

use super::{NewTask, Work};
use crate::Error;
use crate::issue::Issue;
use crate::prompt::LONGEST_TEXT;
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
        assert_eq!(task.worktree, worktrees.join(&task.branch));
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
async fn a_text_that_no_agent_can_get_makes_no_task() {
    let fixture = App::new(DO_NOTHING);
    let request = |work| {
        let new = NewTask::new(fixture.project.clone(), work);
        fixture.scheduler.request(new)
    };
    let long = "x".repeat(LONGEST_TEXT + 1);
    for work in [
        Work::Prompt(long.clone()),
        Work::Conversation(Some(long.clone())),
    ] {
        let refused = request(work).await.unwrap_err().to_string();
        let why = "the text is too long: it has 121 KiB, and an agent can get 120 KiB";
        assert!(refused.starts_with(why), "{refused}");
    }
    assert_eq!(fixture.open_store().tasks().unwrap(), []);

    let longest = Work::Prompt(long[1..].to_owned());
    let task = request(longest).await.unwrap();
    let task = fixture.scheduler.wait(&fixture.project, task.id).await;
    assert_eq!(task.unwrap().state, TaskState::NeedsReview);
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
