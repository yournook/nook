//! Tests of what is merged. Whole runs are in `scheduler/follow/tests/solve/another_task.rs`.

use nook_test_support::{TempHome, TestRepo};

use super::*;

/// A repository whose `main` has `code`, and the commit of task 9, which changes that.
struct Fixture {
    _home: TempHome,
    repo: TestRepo,
    main: String,
    own: Own,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let main = repo.write("code", "base\n").commit("initial commit");
        let commit = on(&repo, &main, "code", "mine\n");
        let own = Own {
            repo: repo.path().join(".git"),
            id: id(9),
            commit,
            recorded: BuiltOn {
                start: main.clone(),
                of: Vec::new(),
                from_github: None,
            },
        };
        Self {
            _home: home,
            repo,
            main,
            own,
        }
    }

    fn on(&self, from: &str, file: &str, text: &str) -> String {
        on(&self.repo, from, file, text)
    }
}

/// Writes `file` on top of `from`, and returns the commit. `main` is checked out again then.
fn on(repo: &TestRepo, from: &str, file: &str, text: &str) -> String {
    repo.git(&["checkout", "-q", "--detach", from]);
    let commit = repo.write(file, text).commit(file);
    repo.git(&["checkout", "-q", "main"]);
    commit
}

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

fn merging(number: u64, commit: &str) -> Merging {
    Merging {
        task: id(number),
        pull_request: number + 100,
        commit: commit.to_owned(),
    }
}

fn taken(number: u64, commit: &str) -> Taken {
    Taken {
        task: id(number),
        commit: Some(commit.to_owned()),
    }
}

#[test]
fn the_first_one_that_conflicts_counts_and_the_others_stay_independent() {
    let fixture = Fixture::new();
    let apart = fixture.on(&fixture.main, "other", "theirs\n");
    let one = fixture.on(&fixture.main, "code", "theirs\n");
    let two = fixture.on(&fixture.main, "code", "of somebody else\n");
    let gone = "c0de".repeat(10);
    let refs = fixture.repo.git(&["for-each-ref"]);

    let others = vec![
        merging(1, &gone),
        merging(2, &apart),
        merging(3, &one),
        merging(4, &two),
    ];
    let (other, conflict) = fixture.own.first_conflict(others).unwrap().unwrap();

    assert_eq!(other, merging(3, &one));
    let expected = UpdateConflict {
        commit: fixture.own.commit.clone(),
        built_on: BuiltOn {
            start: one.clone(),
            of: vec![taken(3, &one)],
            from_github: None,
        },
        files: vec!["code".to_owned()],
        base: None,
        taken_in: Some(id(3)),
        left_in: None,
        not_asked: None,
    };
    assert_eq!(conflict, expected);
    // Nothing moves.
    assert_eq!(fixture.repo.git(&["for-each-ref"]), refs);

    let none = vec![merging(1, &gone), merging(2, &apart)];
    assert_eq!(fixture.own.first_conflict(none).unwrap(), None);
}

/// The task has something that the other one does not have, such as a newer base branch or a task that
/// it needs. It has to keep that.
#[test]
fn the_agent_gets_a_merge_with_what_the_task_is_built_on_if_the_other_one_lacks_that() {
    let mut fixture = Fixture::new();
    let newer = fixture.on(&fixture.main, "newer", "x\n");
    fixture.own.commit = fixture.on(&newer, "code", "mine\n");
    fixture.own.recorded.start.clone_from(&newer);
    fixture.own.recorded.of = vec![taken(5, &newer)];
    let theirs = fixture.on(&fixture.main, "code", "theirs\n");

    let found = fixture.own.first_conflict(vec![merging(3, &theirs)]);

    let conflict = found.unwrap().unwrap().1;
    let start = &conflict.built_on.start;
    let show = fixture.repo.git(&["show", "-s", "--format=%P %s", start]);
    assert!(show.starts_with(&format!("{newer} {theirs} ")), "{show}");
    let files = ["ls-tree", "--name-only", start];
    assert_eq!(fixture.repo.git(&files), "code\nnewer");
    let code = fixture.repo.git(&["show", &format!("{start}:code")]);
    assert_eq!(code, "theirs");
    // By their numbers, and what the task had stays recorded.
    let expected = [taken(3, &theirs), taken(5, &newer)];
    assert_eq!(conflict.built_on.of, expected);
}

/// The agent of the task knows nothing about either side.
#[test]
fn nothing_is_taken_in_if_it_conflicts_with_what_the_task_is_built_on() {
    let mut fixture = Fixture::new();
    let newer = fixture.on(&fixture.main, "code", "newer\n");
    fixture.own.commit = fixture.on(&newer, "code", "mine\n");
    fixture.own.recorded.start = newer;
    let theirs = fixture.on(&fixture.main, "code", "theirs\n");
    // The agent could solve this one, but only the lowest number counts.
    let next = fixture.on(&fixture.own.recorded.start, "code", "next\n");

    let others = vec![merging(3, &theirs), merging(4, &next)];
    let found = fixture.own.first_conflict(others);

    assert_eq!(found.unwrap(), None);
    let found = fixture.own.first_conflict(vec![merging(4, &next)]);
    assert!(found.unwrap().is_some());
}
