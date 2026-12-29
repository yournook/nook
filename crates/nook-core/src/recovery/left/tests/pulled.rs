//! Tests of a task that is settled while its daemon serves its clients, so that a person can have pulled
//! since the run read the refs. They protect `docs/security-model.md#what-nook-protects`.

use nook_test_support::{FakeGitHub, write_executable};

use super::*;
use crate::environment::Environment;

/// What `work` returns. It can wait for the remote in a runtime that another thread drives.
fn in_runtime<T>(work: impl FnOnce() -> T) -> T {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_all().build().unwrap();
    let (over, is_over) = tokio::sync::oneshot::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(|| runtime.block_on(is_over));
        let _entered = runtime.enter();
        // Also if this panics, or nobody would end the other thread.
        let _over = over;
        work()
    })
}

/// A repository from GitHub with the branches `a` and `main`, whose task is left active.
struct Cloned {
    fixture: Fixture,
    /// With it, Git reaches what stands for GitHub, and creates the file `asked` in the home.
    environment: Environment,
}

impl Cloned {
    /// The task is Verifying if it `is_checked`, and Running if not.
    fn new(is_checked: bool) -> Self {
        let mut fixture = Fixture::new(false);
        FakeGitHub::new(fixture.home.path()).be_origin_of(&fixture.repo);
        fixture.repo.git(&["branch", "a"]);
        fixture.start_agent();
        if is_checked {
            fixture.change(Trigger::AgentSucceeded);
            fixture.record_result();
        }
        let ssh = fixture.home.path().join("asks");
        let asks = format!(
            "#!/bin/sh\ntouch '{0}/asked'\nexec '{0}/github/bin/ssh' \"$@\"\n",
            fixture.home.path().display()
        );
        write_executable(&ssh, &asks);
        let environment = [
            ("PATH", system_path()),
            ("GIT_SSH_COMMAND", ssh.to_str().unwrap()),
            ("GIT_SSH_VARIANT", "simple"),
        ];
        Self {
            fixture,
            environment: environment.into_iter().collect(),
        }
    }

    /// Commits to `branch`, as a pull does it if GitHub has the commit, which is so if it `is_pushed`.
    /// Returns how the branch moved.
    fn moves(&self, branch: &str, is_pushed: bool) -> RefChange {
        let repo = &self.fixture.repo;
        repo.git(&["checkout", "-q", branch]);
        let new = repo.write(branch, "theirs\n").commit("what others did");
        repo.git(&["checkout", "-q", "main"]);
        if is_pushed {
            let remote = self.fixture.home.path().join("github/app.git");
            repo.git(&["push", "-q", remote.to_str().unwrap(), branch]);
        }
        RefChange {
            name: format!("refs/heads/{branch}"),
            old: Some(self.fixture.head.clone()),
            new: Some(new),
        }
    }

    /// What becomes of the task in a daemon that serves its clients.
    fn settle(&mut self) -> Result<Task, Error> {
        self.settle_while(None)
    }

    /// The same while `still_runs` may still run.
    fn settle_while(&mut self, still_runs: Option<&str>) -> Result<Task, Error> {
        let task = self.fixture.task();
        let Fixture {
            nook,
            project,
            repo,
            patience,
            store,
            ..
        } = &mut self.fixture;
        let left = Left {
            nook,
            project,
            git_dir: &repo.path().join(".git"),
            task: &task,
            still_runs: still_runs.map(str::to_owned),
            agent_may_run: still_runs.is_some(),
            is_repeated: true,
            patience,
            asks_with: Some(&self.environment),
        };
        in_runtime(|| left.settle(store))
    }

    fn was_asked(&self) -> bool {
        self.fixture.home.path().join("asked").exists()
    }

    /// The names of what was recorded last: what a person has to look at, and what was only pulled.
    fn found(&self) -> [Vec<String>; 2] {
        let history = self.fixture.store.history(self.fixture.id).unwrap();
        let last = { history.runs.last().unwrap().ref_changes.last() }.cloned();
        let last = last.unwrap_or_default();
        [last.changes, last.pulled].map(|it| it.into_iter().map(|it| it.name).collect())
    }
}

const MAIN: &str = "refs/heads/main";

#[test]
fn a_pull_during_the_wait_for_the_next_look_needs_nobody() {
    for (is_pushed, is_later) in [(true, true), (false, true), (true, false)] {
        let mut cloned = Cloned::new(true);
        cloned.moves("main", is_pushed);

        let state = if is_later {
            cloned.settle().unwrap().state
        } else {
            // The daemon starts, and nobody waits for the remote then.
            cloned.fixture.settle().to
        };

        assert_eq!(state, TaskState::Verifying);
        let case = format!("{is_pushed} {is_later}");
        assert_eq!(cloned.was_asked(), is_later, "{case}");
        let main = vec![MAIN.to_owned()];
        let expected = if is_pushed && is_later {
            [vec![], main]
        } else {
            [main, vec![]]
        };
        assert_eq!(cloned.found(), expected, "{case}");
    }
}

#[test]
fn the_remote_is_asked_only_about_what_it_has_not_confirmed_yet() {
    let mut cloned = Cloned::new(true);
    assert_eq!(cloned.settle().unwrap().state, TaskState::Verifying);
    assert!(!cloned.was_asked(), "nothing has moved");

    let mut cloned = Cloned::new(true);
    let known = RefsChanged {
        changes: Vec::new(),
        pulled: vec![cloned.moves("main", true)],
        heard: HeardOfRefs::NoChange,
    };
    note(&mut cloned.fixture.store, cloned.fixture.id, known).unwrap();
    cloned.moves("a", true);

    cloned.settle().unwrap();

    let both = ["refs/heads/a", MAIN].map(str::to_owned).to_vec();
    assert_eq!(cloned.found(), [vec![], both]);
}

/// The agent can have set another repository as the remote, or can still do it.
#[test]
fn the_remote_is_not_trusted_if_nobody_knows_that_it_is_still_the_same() {
    for is_worktree_gone in [true, false] {
        let mut cloned = Cloned::new(true);
        cloned.moves("main", true);
        let still_runs = if is_worktree_gone {
            fs::remove_dir_all(&cloned.fixture.worktree).unwrap();
            None
        } else {
            Some("something runs")
        };

        let ended = cloned.settle_while(still_runs).unwrap();

        assert_eq!(ended.state, TaskState::Error);
        assert!(!cloned.was_asked(), "{is_worktree_gone}");
        assert_eq!(cloned.found(), [vec![MAIN.to_owned()], vec![]]);
    }
}

/// It is tried again every second then.
#[test]
fn the_remote_is_not_asked_while_nothing_can_be_recorded() {
    let mut cloned = Cloned::new(true);
    cloned.moves("main", true);
    let refuses = "CREATE TRIGGER refusal BEFORE INSERT ON refs_read
                   BEGIN SELECT RAISE(ABORT, 'refused by the test'); END";
    cloned.fixture.store.conn().execute_batch(refuses).unwrap();

    let error = cloned.settle().unwrap_err();

    assert!(matches!(error, Error::EventStore { .. }), "{error}");
    assert!(!cloned.was_asked());
    let accepts = "DROP TRIGGER refusal";
    cloned.fixture.store.conn().execute_batch(accepts).unwrap();
    cloned.settle().unwrap();
    assert_eq!(cloned.found(), [vec![], vec![MAIN.to_owned()]]);
}

/// The daemon in which the end could not be recorded serves its clients too. The remote is not trusted
/// while the agent still runs, also if it could read no other project.
#[test]
fn a_pull_before_a_kept_end_is_recorded_needs_nobody_once_the_agent_has_ended() {
    for still_runs in [false, true] {
        let mut cloned = Cloned::new(false);
        let mut agent = in_runtime(|| {
            let recorded = cloned.fixture.record_running_agent(true);
            tokio::runtime::Handle::current().block_on(recorded)
        });
        if !still_runs {
            agent.kill().unwrap();
            agent.wait().unwrap();
        }
        cloned.fixture.keep_end(Trigger::AgentFailed, None);
        cloned.moves("main", true);
        let (task, git_dir) = (
            cloned.fixture.task(),
            cloned.fixture.repo.path().join(".git"),
        );
        let Fixture {
            nook,
            project,
            store,
            ..
        } = &mut cloned.fixture;

        let environment = &cloned.environment;
        let recorded =
            in_runtime(|| record_kept_end(nook, project, &git_dir, store, &task, environment));
        // Before anything can fail, so that nothing is left of the test.
        let _ = agent.kill();
        agent.wait().unwrap();

        assert!(recorded.unwrap());
        assert_eq!(cloned.was_asked(), !still_runs);
        let main = vec![MAIN.to_owned()];
        let expected = if still_runs {
            [main, vec![]]
        } else {
            [vec![], main]
        };
        assert_eq!(cloned.found(), expected);
    }
}
