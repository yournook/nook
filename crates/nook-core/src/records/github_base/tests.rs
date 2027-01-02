//! Whole runs are in `service/scheduler/base/tests.rs`.

use std::time::Duration;

use nook_test_support::{FakeGitHub, TempHome, TestRepo};

use super::*;

const UNKNOWN: &str = "1234567890123456789012345678901234567890";

/// GitHub is asked for `main` of this repository.
struct Fixture {
    _home: TempHome,
    repo: TestRepo,
    nook: NookDir,
    project: ProjectName,
    origin: Origin,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("code", "base\n").commit("initial commit");
        FakeGitHub::new(home.path()).be_origin_of(&repo);
        let (nook, project) = (NookDir::new(home.nook_dir()), "app".parse().unwrap());
        let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
        let asks = whom_to_ask(&nook, &project, repo.path(), &environment);
        let origin = asks.unwrap().unwrap().origin;
        Self {
            _home: home,
            repo,
            nook,
            project,
            origin,
        }
    }

    fn names(&self, commit: &str, at: SystemTime) -> Known {
        let named = BTreeMap::from([("main".to_owned(), commit.to_owned())]);
        heard(&self.nook, &self.project, &self.origin, &named, at).unwrap();
        Known::read(&self.nook, &self.project)
    }
}

#[test]
fn an_answer_counts_unless_a_later_question_has_one() {
    // Whole seconds are kept exactly, so the second question has the same time as the first.
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let fixture = Fixture::new();
    assert_eq!(fixture.names("one", at).last("main"), Some("one"));
    assert_eq!(fixture.names("two", at).last("main"), Some("two"));
    let before = at - Duration::from_secs(1);
    assert_eq!(fixture.names("three", before).last("main"), Some("two"));
}

/// Most questions have the same answer as before, and a task can run for days.
#[test]
fn a_commit_that_is_named_again_and_again_drives_no_earlier_one_out() {
    let (fixture, at) = (Fixture::new(), SystemTime::now() - Duration::from_hours(1));
    fixture.names("first", at);
    for later in 1..=KEPT as u64 {
        fixture.names("last", at + Duration::from_secs(later));
    }
    let known = Known::read(&fixture.nook, &fixture.project);
    assert!(known.has_named("main", "first"));
    assert!(known.has_named("main", "last"));
}

#[test]
fn nothing_is_known_of_a_commit_that_the_repository_does_not_have() {
    let (fixture, at) = (Fixture::new(), SystemTime::now());
    let (repo, here) = (fixture.repo.path(), fixture.repo.head());
    let known = fixture.names(UNKNOWN, at);
    assert_eq!(known.on_github(repo, "main", &here).unwrap(), None);
    let known = fixture.names(&here, at);
    let on_github = known.on_github(repo, "main", &here).unwrap().unwrap();
    assert_eq!((on_github.ahead, on_github.behind), (0, 0));
}
