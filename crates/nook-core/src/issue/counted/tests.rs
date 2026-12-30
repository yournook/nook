use nook_test_support::{
    Allow, CountedIssue, FakeGitHub, FixedGh, TempHome, assert_malformed_answers_refused,
};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::*;
use crate::environment::Environment;

/// Whether `issue` counts if `noor` may write, `mika` may not, and GitHub does not say it of `kim`.
/// Returns whose rights were asked for too.
fn counts(issue: &CountedIssue) -> (Result<bool, String>, Vec<String>) {
    let entry: Entry = serde_json::from_value(issue.json()).unwrap();
    let mut asked = Vec::new();
    let counts = entry.counts("nook", &mut |login| {
        asked.push(login.to_owned());
        match login {
            "noor" => Ok(true),
            "mika" => Ok(false),
            _ => Err("nobody knows".to_owned()),
        }
    });
    (counts.map(|it| it != Counts::Nobody), asked)
}

/// Somebody with rights has chosen it, so it counts. But they wrote none of its text.
/// docs/lead.md#tasks-from-issues
#[test]
fn who_wrote_an_issue_is_named_if_it_counts_only_by_its_label() {
    let (_home, github, environment) = repository();
    let chosen = |number, author| CountedIssue {
        author,
        labels: &["nook"],
        labeled: &[("nook", Some("noor"), 1)],
        ..CountedIssue::new(number)
    };
    github.set_counted_issues(&[
        chosen(3, Some(("noor", "MEMBER"))),
        chosen(4, Some(("eve", "NONE"))),
        chosen(5, None),
    ]);
    let found = reads(&environment, None).unwrap();
    let strangers: Vec<_> = { found.counted.iter() }
        .map(|it| it.stranger.as_deref())
        .collect();
    assert_eq!(strangers, [None, Some("eve"), Some("a deleted account")]);
}

/// Without the others, it would look as if it could begin.
#[test]
fn an_issue_with_more_blockers_than_nook_reads_is_unclear() {
    let (_home, github, environment) = repository();
    let blocked = |number, count: u64| {
        let blockers: Vec<_> = (100..100 + count).map(|it| (it, false)).collect();
        CountedIssue {
            blocked_by: Box::leak(blockers.into_boxed_slice()),
            ..CountedIssue::new(number)
        }
    };
    github.set_counted_issues(&[blocked(3, 50), blocked(4, 51)]);
    let found = reads(&environment, None).unwrap();
    assert_eq!(numbers_of(&found), [3]);
    let why = "more issues block it than Nook reads".to_owned();
    assert_eq!(found.unclear, [(4, why)]);
}

/// What it is about, the issue, whether it counts, and whose rights are asked for.
type Case = (
    &'static str,
    CountedIssue,
    Result<bool, String>,
    &'static [&'static str],
);

/// docs/lead.md#tasks-from-issues
#[test]
#[expect(clippy::too_many_lines, reason = "it is a table")]
fn an_issue_counts_only_if_somebody_who_may_write_has_written_or_chosen_it_as_it_is() {
    let own = CountedIssue::new(1);
    let foreign = CountedIssue {
        author: Some(("eve", "NONE")),
        ..own
    };
    let chosen = CountedIssue {
        labels: &["Nook"],
        labeled: &[("nook", Some("noor"), 5)],
        ..foreign
    };
    let unclear = || Err("nobody knows".to_owned());
    let cases: [Case; 18] = [
        ("by a writer", own, Ok(true), &["noor"]),
        (
            "a member who may only read",
            CountedIssue {
                author: Some(("mika", "MEMBER")),
                ..own
            },
            Ok(false),
            &["mika"],
        ),
        (
            "nobody can tell of the author",
            CountedIssue {
                author: Some(("kim", "COLLABORATOR")),
                ..own
            },
            unclear(),
            &["kim"],
        ),
        (
            "by a stranger, who is not asked about",
            foreign,
            Ok(false),
            &[],
        ),
        (
            "the author is gone",
            CountedIssue {
                author: None,
                ..own
            },
            Ok(false),
            &[],
        ),
        ("chosen by a writer", chosen, Ok(true), &["noor"]),
        (
            "chosen, and nobody can tell of the author",
            CountedIssue {
                author: Some(("kim", "OWNER")),
                ..chosen
            },
            Ok(true),
            &["kim", "noor"],
        ),
        (
            "chosen by one who may not write",
            CountedIssue {
                labeled: &[("nook", Some("mika"), 5)],
                ..chosen
            },
            Ok(false),
            &["mika"],
        ),
        (
            "nobody can tell of who has chosen it",
            CountedIssue {
                labeled: &[("nook", Some("kim"), 5)],
                ..chosen
            },
            unclear(),
            &["kim"],
        ),
        (
            "who has chosen it is gone",
            CountedIssue {
                labeled: &[("nook", None, 5)],
                ..chosen
            },
            Ok(false),
            &[],
        ),
        (
            "the last one counts",
            CountedIssue {
                labeled: &[("nook", Some("noor"), 4), ("nook", Some("mika"), 5)],
                ..chosen
            },
            Ok(false),
            &["mika"],
        ),
        (
            "another label",
            CountedIssue {
                labels: &["bug"],
                labeled: &[("bug", Some("noor"), 5)],
                ..chosen
            },
            Ok(false),
            &[],
        ),
        (
            "another label later changes nothing",
            CountedIssue {
                labels: &["bug", "nook"],
                labeled: &[("nook", Some("noor"), 4), ("bug", Some("mika"), 5)],
                ..chosen
            },
            Ok(true),
            &["noor"],
        ),
        (
            "the label was taken away",
            CountedIssue {
                labels: &[],
                ..chosen
            },
            Ok(false),
            &[],
        ),
        (
            "changed before",
            CountedIssue {
                edited: Some(4),
                renamed: Some(3),
                ..chosen
            },
            Ok(true),
            &["noor"],
        ),
        (
            "changed in the same second",
            CountedIssue {
                edited: Some(5),
                ..chosen
            },
            Ok(false),
            &[],
        ),
        (
            "renamed after it",
            CountedIssue {
                edited: Some(1),
                renamed: Some(6),
                ..chosen
            },
            Ok(false),
            &[],
        ),
        (
            "what a writer wrote counts also after a change",
            CountedIssue {
                edited: Some(9),
                ..own
            },
            Ok(true),
            &["noor"],
        ),
    ];
    for (what, issue, expected, asked) in cases {
        let (found, logins) = counts(&issue);
        assert_eq!(found, expected, "{what}");
        assert_eq!(logins, asked, "{what}");
    }
}

/// A repository whose `noor` may write.
fn repository() -> (TempHome, FakeGitHub, Environment) {
    let home = TempHome::new();
    let github = FakeGitHub::new(home.path());
    github.set_permission("noor", "write");
    let bin = home.path().join("github/bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    (home, github, Environment::from_iter([("PATH", path)]))
}

fn reads(environment: &Environment, numbers: Option<&[u64]>) -> Result<OpenIssues, Error> {
    let (environment, numbers) = (environment.clone(), numbers.map(<[u64]>::to_vec));
    let read = move || {
        let github = GitHub {
            environment: &environment,
            repository: "yournook/app",
        };
        let asked = numbers.as_deref().map_or(Asked::After(0), Asked::These);
        read(&github, "nook", asked)
    };
    // On a thread that may wait for `gh`, as in the daemon.
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let read = runtime.block_on(async { spawn_blocking(read).await });
    read.unwrap()
}

fn numbers_of(found: &OpenIssues) -> Vec<u64> {
    found.counted.iter().map(|it| it.issue.number).collect()
}

#[test]
fn the_open_issues_are_read_with_what_blocks_them_and_each_login_is_asked_about_once() {
    let (_home, github, environment) = repository();
    assert_eq!(numbers_of(&reads(&environment, None).unwrap()), [0; 0]);
    github.set_permission("ada", "admin");
    let of = |number, login| CountedIssue {
        author: Some((login, "MEMBER")),
        ..CountedIssue::new(number)
    };
    github.set_counted_issues(&[
        CountedIssue {
            title: "Add\u{7} it",
            blocked_by: &[(4, true), (5, false)],
            ..of(3, "noor")
        },
        of(4, "noor"),
        of(6, "ada"),
        of(7, "mika"),
        CountedIssue {
            is_open: false,
            ..of(8, "noor")
        },
    ]);

    let found = reads(&environment, None).unwrap();

    assert_eq!(numbers_of(&found), [3, 4, 6]);
    assert_eq!((&found.others[..], &found.unclear[..]), (&[7][..], &[][..]));
    assert!(!found.has_more);
    assert_eq!(found.counted[0].issue.title, "Add it");
    assert_eq!(
        found.counted[0].blocked_by,
        [IssueRef::new(None, 4, "yournook/app")]
    );
    let asked = github.requests();
    let asked = asked
        .iter()
        .filter(|it| it.contains("collaborators/noor/permission"));
    assert_eq!(asked.count(), 1);
}

#[test]
fn an_issue_of_which_github_does_not_say_whether_it_counts_is_told_apart() {
    let (_home, github, environment) = repository();
    github.set_counted_issues(&[CountedIssue::new(3)]);
    github.hide_permissions(true);
    let why = || {
        let found = reads(&environment, None).unwrap();
        assert_eq!((numbers_of(&found), found.others.len()), (vec![], 0));
        let [(3, why)] = &found.unclear[..] else {
            panic!("{found:?}");
        };
        why.clone()
    };
    let says = "GitHub does not say whether noor may write to the repository";
    let hidden = why();
    assert!(hidden.starts_with(says), "{hidden}");
    assert!(hidden.contains("Must have push access"), "{hidden}");
    // That GitHub does not know the login says nothing about the repository.
    github.hide_permissions(false);
    github.set_permission("noor", "unknown");
    assert_eq!(why(), says);
}

/// One that GitHub cannot read whole keeps nobody from the others.
#[test]
fn an_issue_that_github_cannot_read_whole_is_told_apart() {
    let (_home, github, environment) = repository();
    let of = |number| CountedIssue {
        blocked_by: &[(9, true)],
        ..CountedIssue::new(number)
    };
    github.set_counted_issues(&[of(3), of(4)]);
    github.break_counted_issue(Some(3));
    for numbers in [None, Some(&[3, 4][..])] {
        let found = reads(&environment, numbers).unwrap();
        assert_eq!((numbers_of(&found), found.others.len()), (vec![4], 0));
        let [(3, why)] = &found.unclear[..] else {
            panic!("{found:?}");
        };
        assert!(why.contains("A part is missing"), "{why}");
    }
}

/// An issue that was moved here is older than its number says.
#[test]
fn the_lowest_numbers_are_first_whenever_the_issues_were_made() {
    let (_home, github, environment) = repository();
    github.set_counted_issues(&[200, 5, 6].map(CountedIssue::new));
    assert_eq!(numbers_of(&reads(&environment, None).unwrap()), [5, 6, 200]);
}

#[test]
fn an_issue_that_is_asked_for_and_closed_or_moved_is_missing() {
    let (_home, github, environment) = repository();
    github.set_counted_issues(&[
        CountedIssue::new(3),
        CountedIssue {
            is_open: false,
            ..CountedIssue::new(4)
        },
        CountedIssue {
            repository: "yournook/other",
            ..CountedIssue::new(5)
        },
        CountedIssue::new(7),
    ]);
    let found = reads(&environment, Some(&[7, 3, 4, 5, 6])).unwrap();
    assert_eq!(numbers_of(&found), [7, 3]);
    // Nobody can tell what became of one that GitHub does not have.
    let unclear: Vec<_> = found.unclear.iter().map(|it| it.0).collect();
    assert_eq!((found.others.len(), unclear), (0, vec![6]));
}

#[test]
fn all_pages_are_read_up_to_a_limit_and_that_there_are_more_is_said() {
    let (_home, github, environment) = repository();
    let issues: Vec<_> = (1..=501).map(CountedIssue::new).collect();
    for (count, has_more) in [(51, false), (500, false), (501, true)] {
        github.set_counted_issues(&issues[..count]);
        let found = reads(&environment, None).unwrap();
        assert_eq!(
            numbers_of(&found),
            (1..=count.min(500) as u64).collect::<Vec<_>>()
        );
        assert_eq!(found.has_more, has_more, "{count}");
    }
}

#[test]
fn nothing_is_read_if_github_does_not_answer() {
    let (_home, github, environment) = repository();
    github.set_counted_issues(&[CountedIssue::new(3)]);
    github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    for numbers in [None, Some(&[3][..])] {
        let error = describe(&reads(&environment, numbers).unwrap_err());
        assert!(error.contains("Bad Gateway"), "{error}");
    }
}

/// Each author is a stranger, because the fixed answer cannot say who may write.
#[test]
fn an_answer_that_cannot_be_read_is_refused() {
    let issue = CountedIssue {
        author: Some(("eve", "NONE")),
        renamed: Some(2),
        labels: &["bug"],
        labeled: &[("bug", Some("noor"), 1)],
        blocked_by: &[(4, true)],
        ..CountedIssue::new(3)
    };
    let edited = {
        let mut edited = issue.json();
        edited["lastEditedAt"] = json!("2026-01-01T00:00:01Z");
        edited
    };
    // Both questions get the same answer, and each reads its part.
    let page = json!({ "pageInfo": { "hasNextPage": false, "endCursor": "a" }, "nodes": [{ "number": 3 }] });
    let listed: Value = json!({ "data": { "counts": {
        "issues": page, "nameWithOwner": "yournook/app", "i3": edited,
    } } });
    let home = TempHome::new();
    let gh = FixedGh::new(home.path());
    let environment = Environment::from_iter([("PATH", gh.path())]);
    let found = |bytes: &[u8], numbers| {
        gh.print(bytes);
        reads(&environment, numbers).is_ok_and(|found| found.unclear.is_empty())
    };
    assert!(found(listed.to_string().as_bytes(), None));
    let named = json!({ "data": { "counts": { "nameWithOwner": "yournook/app", "i3": edited } } });
    assert!(found(named.to_string().as_bytes(), Some(&[3])));
    // Another issue than the one that was asked for is an answer to something else.
    assert!(!found(named.to_string().as_bytes(), Some(&[4])));
    let endless = json!({ "data": { "counts": { "issues": {
        "pageInfo": { "hasNextPage": true, "endCursor": null }, "nodes": [],
    } } } });
    assert!(!found(endless.to_string().as_bytes(), None));
    let gone = json!({ "data": { "counts": null } });
    for numbers in [None, Some(&[3][..])] {
        assert!(!found(gone.to_string().as_bytes(), numbers));
    }
    let allowed = [
        Allow::null(
            "data.counts.issues.pageInfo.endCursor",
            "a page without an issue has none",
        ),
        Allow::null("data.counts.i3.author", "the account was deleted"),
        Allow::null("data.counts.i3.lastEditedAt", "nobody changed it"),
        Allow::null(
            "data.counts.i3.timelineItems.nodes[].actor",
            "the account was deleted",
        ),
    ];
    assert_malformed_answers_refused(&listed, &allowed, |bytes| found(bytes, None));
}
