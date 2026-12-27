use nook_test_support::{FakeGitHub, TempHome, TestRepo};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::{Issue, NamedIssue, named_issue};
use crate::environment::Environment;
use crate::store::fixture::{Fixture, created};

fn issue(title: &str, body: &str) -> Issue {
    Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: title.to_owned(),
        body: body.to_owned(),
    }
}

fn text(title: &str, body: &str) -> String {
    issue(title, body).text()
}

#[test]
fn what_the_user_adds_is_a_paragraph_after_the_text() {
    let issue = issue("Fix it", "Now.\n");
    assert_eq!(issue.text_with(None), "Fix it\n\nNow.");
    let added = issue.text_with(Some("Keep it short."));
    assert_eq!(added, "Fix it\n\nNow.\n\nKeep it short.");
}

#[test]
fn a_cleaned_issue_cannot_control_a_terminal_and_has_a_title_of_one_line() {
    let raw = issue("Fix\n\u{1b}[31mit\tnow", "a\r\n\u{1b}]0;title\u{7}\tb\u{0}");
    assert_eq!(raw.cleaned(), issue("Fix it now", "a\n\tb"));
}

/// What nook finds under `number`, or why it finds nothing.
fn named(
    number: u64,
    path: Option<&str>,
    set_up: impl FnOnce(&FakeGitHub),
) -> Result<NamedIssue, String> {
    let home = TempHome::new();
    let github = FakeGitHub::new(home.path());
    set_up(&github);
    let repo = TestRepo::init(home.path().join("repo"));
    repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
    let fakes = home.path().join("github/bin");
    let with_gh = format!("{}:{}", fakes.display(), std::env::var("PATH").unwrap());
    let path = path.map_or(with_gh, str::to_owned);
    // Without a HOME, a real `gh` would write its files into this repository.
    let own_home = home.path().display().to_string();
    let environment = Environment::from_iter([("PATH", path), ("HOME", own_home)]);
    let repo = repo.path().to_owned();
    let work = move || named_issue(&repo, &environment, number);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let found = runtime.block_on(async { spawn_blocking(work).await });
    found.unwrap().map_err(|error| error.to_string())
}

#[test]
fn an_issue_is_found_by_its_number_whether_it_is_open_or_closed() {
    for is_closed in [false, true] {
        let found = named(52, None, |github| {
            github.set_issues(&[(61, "Other", "", &[]), (52, "Fix it", "Now.", &["bug"])]);
            if is_closed {
                github.close_issue(52);
            }
        });
        let issue = issue("Fix it", "Now.");
        assert_eq!(found, Ok(NamedIssue { issue, is_closed }));
    }
}

#[test]
fn what_is_no_issue_of_the_repository_is_named() {
    let one = |github: &FakeGitHub| github.set_issues(&[(52, "Fix it", "", &[])]);
    for (number, says) in [
        (
            53,
            "GitHub has no issue #53 in yournook/app that your login can see; \
             `gh auth status` shows the login",
        ),
        (9999, "#9999 is a pull request and not an issue"),
    ] {
        assert_eq!(named(number, None, one), Err(says.to_owned()));
    }
    let moved = named(52, None, |github| {
        one(github);
        github.move_issue(52, "https://github.com/yournook/other/issues/7", 7);
    });
    let says = "issue #52 was moved to https://github.com/yournook/other/issues/7";
    assert_eq!(moved, Err(says.to_owned()));
}

#[test]
fn a_missing_gh_and_a_missing_login_are_named() {
    let says = "the GitHub CLI `gh` was not found; install it from https://cli.github.com \
                and run `gh auth login`";
    let found = named(52, Some("/nonexistent"), |_| {});
    assert_eq!(found, Err(says.to_owned()));
    let says = "you are not logged in to GitHub; run `gh auth login`";
    let found = named(52, None, |github| github.log_out(true));
    assert_eq!(found, Err(says.to_owned()));
}

#[test]
fn the_text_is_the_title_and_the_body_if_there_is_one() {
    assert_eq!(text("Fix it", "Now.\n\nAll.\n"), "Fix it\n\nNow.\n\nAll.");
    assert_eq!(text("ログインを直す", " \n"), "ログインを直す");
}

#[test]
fn a_title_like_an_option_or_a_command_does_not_come_first() {
    assert_eq!(text("--help", ""), "Issue #52: --help");
    assert_eq!(text(" /clear", "now"), "Issue #52: /clear\n\nnow");
}

#[test]
fn the_issue_of_a_task_is_kept() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let issue = issue("Fix \"it\"", "Now.\n\nAll.");
    let from_issue = created("nook/1").with_issue(Some(issue.clone()));
    let id = store.create_task(|_| from_issue).unwrap().id;
    store.create_task(|_| created("nook/2")).unwrap();

    let tasks = store.tasks().unwrap();
    assert_eq!(tasks[0].id, id);
    assert_eq!(tasks[0].issue, Some(issue));
    assert_eq!(tasks[1].issue, None);
    assert_eq!(fixture.open().tasks().unwrap(), tasks);
}
