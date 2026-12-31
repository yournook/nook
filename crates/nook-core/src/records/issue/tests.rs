use std::fs;

use nook_test_support::{FakeGitHub, TempHome, TestRepo, wait_until_exists, write_executable};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::known::{IssueRef, KnownIssue, KnownIssues};
use super::{Issue, NamedIssue, OpenIssues, named_issue, open_issues};
use crate::records::store::fixture::{Fixture, created};
use crate::system::environment::Environment;

fn issue(title: &str, body: &str) -> Issue {
    Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: title.to_owned(),
        body: body.to_owned(),
    }
}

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

/// `gh` runs `before` with the number of the page in `$page` before it answers. A page that is not
/// there is an error.
fn listed(pages: &[Vec<u64>], before: &str) -> Result<OpenIssues, String> {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
    let dir = home.path().display();
    for (page, numbers) in (1..).zip(pages) {
        let entry = |number: &u64| {
            json!({
                "number": number, "html_url": "", "title": "", "body": null, "labels": [],
                "state": "open",
            })
        };
        let entries: Value = numbers.iter().map(entry).collect();
        fs::write(home.path().join(page.to_string()), entries.to_string()).unwrap();
    }
    let gh = format!(
        "#!/bin/sh\ncd '{dir}' || exit\npage=${{4##*=}}\n: > \"asked-$page\"\n{before}\n\
         cat \"$page\"\n"
    );
    fs::create_dir(home.path().join("bin")).unwrap();
    write_executable(&home.path().join("bin/gh"), &gh);
    let path = format!("{dir}/bin:{}", std::env::var("PATH").unwrap());
    let environment = Environment::from_iter([("PATH", path), ("HOME", dir.to_string())]);
    let repo = repo.path().to_owned();
    let work = move || open_issues(&repo, &environment);
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let found = runtime.block_on(async { spawn_blocking(work).await });
    fs::write(home.path().join("listed"), "").unwrap();
    found.unwrap().map_err(|error| error.to_string())
}

fn numbers(listed: &OpenIssues) -> Vec<u64> {
    let issues = listed.issues.iter();
    issues.map(|listed| listed.issue.number).collect()
}

/// The first of the other pages is answered only once all of them were asked for.
#[test]
fn the_pages_after_a_full_one_are_asked_for_at_once_and_listed_in_order() {
    // Somebody opened an issue after the first page was read, so the second one begins with the
    // last issue of the first.
    let page = |page: u64| {
        let first = 2000 - 100 * page + u64::from(page > 0);
        (first - 99..=first).rev().collect()
    };
    let pages: Vec<Vec<u64>> = (0..10).map(page).collect();
    let all = (2..=10).map(|page| wait_until_exists(&format!("asked-{page}")));
    let all = all.collect::<Vec<_>>().join("\n");
    let before = format!("if [ \"$page\" = 2 ]; then\n{all}\nfi");
    let listed = listed(&pages, &before).unwrap();
    assert_eq!(numbers(&listed), (1002..=2000).rev().collect::<Vec<_>>());
    assert!(listed.has_more);
}

#[test]
fn pages_after_the_last_one_are_neither_waited_for_nor_an_error() {
    let pages = [(51..=150).rev().collect(), (1..=50).rev().collect()];
    let before = format!(
        "if [ \"$page\" = 3 ]; then {}; fi",
        wait_until_exists("listed")
    );
    let listed = listed(&pages, &before).unwrap();
    assert_eq!(numbers(&listed), (1..=150).rev().collect::<Vec<_>>());
    assert!(!listed.has_more);
}

#[test]
fn a_page_that_cannot_be_read_is_an_error_and_no_shorter_list() {
    let pages = [101, 1].map(|first| (first..first + 100).collect());
    let error = listed(&pages, "").unwrap_err();
    assert!(error.contains("No such file"), "{error}");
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

#[test]
fn an_issue_is_open_if_the_last_list_with_the_label_had_it() {
    let known = |is_missing| {
        KnownIssues::new(vec![KnownIssue {
            is_missing,
            ..KnownIssue::unread(&issue("Fix it", ""), "nook")
        }])
    };
    let of = |repository: Option<&str>, number| IssueRef {
        repository: repository.map(str::to_owned),
        number,
    };
    assert!(known(false).is_open(&of(None, 52), "nook"));
    assert!(!known(true).is_open(&of(None, 52), "nook"));
    assert!(!known(false).is_open(&of(None, 52), "other"));
    assert!(!known(false).is_open(&of(None, 53), "nook"));
    assert!(!known(false).is_open(&of(Some("yournook/other"), 52), "nook"));
}
