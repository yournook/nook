//! Whole runs are in `service/scheduler/gates/tests.rs`.

use std::collections::BTreeMap;
use std::time::SystemTime;

use nook_test_support::{FakeGitHub, TempHome, TestRepo};

use super::*;

/// Somebody is at work since the first commit of `main` counted, and GitHub has named it.
struct Fixture {
    _home: TempHome,
    repo: TestRepo,
    nook: NookDir,
    project: Project,
    environment: Environment,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write(CONFIG_FILE, "gate = 1\n").commit("before");
        FakeGitHub::new(home.path()).be_origin_of(&repo);
        let project = Project {
            name: "app".parse().unwrap(),
            display_name: "app".parse().unwrap(),
            git_dir: repo.path().join(".git"),
        };
        let fixture = Self {
            nook: NookDir::new(home.nook_dir()),
            environment: Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]),
            _home: home,
            repo,
            project,
        };
        let (counted, name) = (Some(fixture.counted()), &fixture.project.name);
        remember(&fixture.nook, name, counted, Before::Forgotten).unwrap();
        fixture
    }

    fn counted(&self) -> Counted {
        let counts = Counts::read(&self.nook, &self.project).unwrap();
        Counted::read(&self.project, &counts, &self.environment).unwrap()
    }

    fn is_watched(&self) -> bool {
        Known::read(&self.nook, &self.project.name).is_watched
    }

    fn ends(&self, counts: &Counted, is_changed: bool, is_at_work: bool) {
        let watched = counts.watch_on(&self.nook, &self.project, is_changed, || is_at_work);
        watched.unwrap();
    }
}

/// Git deletes a commit that nothing uses.
#[test]
fn a_commit_of_github_that_is_gone_does_not_keep_nook_from_saying_what_changed() {
    let fixture = Fixture::new();
    let (nook, project) = (&fixture.nook, &fixture.project);
    let (repo, environment) = (&project.git_dir, &fixture.environment);
    let asks = github_base::whom_to_ask(nook, &project.name, repo, environment);
    let origin = asks.unwrap().unwrap().origin;
    let gone = "1234567890123456789012345678901234567890".to_owned();
    let named = BTreeMap::from([("main".to_owned(), gone)]);
    github_base::heard(nook, &project.name, &origin, &named, SystemTime::now()).unwrap();

    fixture.repo.write(CONFIG_FILE, "gate = 2\n").commit("mine");
    let change = fixture.counted().change(nook, project, Heard::Answer);
    let Some(GatesChange::Changed(differences)) = change.unwrap() else {
        panic!("it has changed");
    };
    let [Difference::NookToml { why, .. }] = &differences[..] else {
        panic!("{differences:?}");
    };
    assert_eq!(*why, WhyChanged::Own);
}

#[test]
fn nook_looks_again_until_a_stop_has_named_the_change() {
    let fixture = Fixture::new();
    fixture.repo.write(CONFIG_FILE, "gate = 2\n").commit("mine");
    let counts = fixture.counted();
    fixture.ends(&counts, true, false);
    assert!(fixture.is_watched(), "no stop has named it");
    let (nook, project) = (&fixture.nook, &fixture.project);
    counts.clone().name_in_stop(nook, project).unwrap();
    fixture.ends(&counts, true, true);
    assert!(fixture.is_watched(), "somebody else is at work");
    fixture.ends(&counts, true, false);
    assert!(!fixture.is_watched());

    let fixture = Fixture::new();
    fixture.ends(&fixture.counted(), false, false);
    assert!(!fixture.is_watched(), "nothing has changed");
}
