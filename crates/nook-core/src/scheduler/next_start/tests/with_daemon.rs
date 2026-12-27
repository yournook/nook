//! Tests of each step of an automatic retry that waits after a failure until it is known whether the
//! daemon stops too, see [`crate::retry_stop::with_daemon`]. The steps really run, and each test
//! goes on only once the wait has begun.

use std::pin::pin;
use std::thread;

use tokio::sync::oneshot;

use super::*;
use crate::retry_stop::FAILURES_IN_A_ROW;
use crate::retry_stop::with_daemon::MOMENT;

/// Something that goes wrong in the second run of a task.
struct Failing {
    what: &'static str,
    /// What the agent does in that run.
    agent: &'static str,
    /// The end of the settings.
    rest: &'static str,
    /// Whether the run fails because of it.
    fails: bool,
    /// Happens before the run.
    before: fn(&App, TaskId),
}

const NOTHING: fn(&App, TaskId) = |_, _| {};

const FAILS: Failing = Failing {
    what: "agent",
    agent: "exit 1",
    rest: PASSING,
    fails: true,
    before: NOTHING,
};

/// One for each place that waits, except for [`crate::agent`] when a conversation is gone.
const ALL: [Failing; 8] = [
    FAILS,
    Failing {
        what: "setup",
        rest: "[worktree]\nsetup = \"test ! -e again\"\n",
        before: |app, id| fs::write(app.nook.setup_again(&app.project, id), "").unwrap(),
        ..FAILS
    },
    Failing {
        what: "commit",
        agent: "echo x > a; git checkout -q -b another",
        ..FAILS
    },
    Failing {
        what: "gate",
        agent: "echo x > a",
        rest: "[[gate]]\nname = \"test\"\ncommand = \"false\"\n",
        ..FAILS
    },
    Failing {
        what: "review",
        agent: "echo x > a",
        rest: "[[gate]]\nname = \"test\"\ncommand = \"false\"\non_fail = \"review\"\n",
        fails: false,
        ..FAILS
    },
    Failing {
        what: "a gate that cannot start",
        agent: "echo x > a",
        before: |app, id| {
            // Its log cannot be opened.
            let logs = app.nook.task_logs(&app.project, id);
            fs::create_dir_all(logs.join("run-2/check-1.stdout")).unwrap();
        },
        ..FAILS
    },
    Failing {
        what: "tests that cannot be compared",
        agent: "mkdir tests; echo '#[test] fn a() {}' > tests/a.rs",
        rest: "[[gate]]\nname = \"test\"\ncommand = '''\n\
               o=$(git rev-parse HEAD:tests) && objects=$(git rev-parse --git-common-dir)/objects\n\
               rm \"$objects/$(printf %.2s $o)/${o#??}\"'''\n",
        ..FAILS
    },
    Failing {
        what: "Nook's own Git",
        agent: "echo x > a",
        rest: "[[gate]]\nname = \"test\"\n\
               command = '''echo '[' >> \"$(git rev-parse --git-common-dir)/config\"'''\n",
        ..FAILS
    },
];

impl Failing {
    /// The automatic retry of a task has failed so, and waits. One more failure stops the automatic
    /// retries of the project. From here on, time passes only while nothing else happens.
    async fn waits(&self) -> (App, TaskId) {
        let Self { what, agent, .. } = self;
        let script = format!("[ -e again ] || {{ touch again; exit 1; }}\n{agent}");
        let app = app(&script, &format!("{RETRY}{}", self.rest));
        let failed = app.run_one().await;
        assert_eq!(failed.state, TaskState::Error, "{what}: {}", failed.reason);
        app.fail_retries(FAILURES_IN_A_ROW - 1);
        (self.before)(&app, failed.id);
        let mut waited_for = app.scheduler.supervisor().waited_for.subscribe();
        assert_eq!(
            *waited_for.borrow(),
            0,
            "{what}: the first run was no retry"
        );
        app.start_as(failed.id, failed.next_start().unwrap()).await;
        tokio::select! {
            waits = waited_for.wait_for(|times| *times > 0) => drop(waits.unwrap()),
            ended = app.ended(failed.id) => panic!("{what} did not wait: {}", ended.reason),
        }
        // At once, so that a slow computer does not use the wait up.
        tokio::time::pause();
        let task = app.task(failed.id);
        assert!(task.state.is_active(), "{what}: {}", task.reason);
        // An agent that did its work before that is kept.
        let kept = app.open_store().kept(failed.id).unwrap().ended;
        assert_eq!(kept.and_then(|ended| ended.run_end), None, "{what}");
        (app, failed.id)
    }

    fn assert_no_result(&self, app: &App, id: TaskId) {
        let history = app.open_store().history(id).unwrap();
        assert!(history.checks.is_empty(), "{}", self.what);
    }
}

#[tokio::test]
async fn no_step_of_an_automatic_retry_counts_that_fails_right_before_the_daemon_stops() {
    for failing in ALL {
        let (app, id) = failing.waits().await;
        if failing.what != "tests that cannot be compared" && failing.what != "Nook's own Git" {
            failing.assert_no_result(&app, id);
        }

        // The daemon has not come to keep that for this project.
        let mut running = app.scheduler.close();
        app.scheduler.supervisor().shutdown().await.unwrap();
        let ends = async { while running.join_next().await.is_some() {} };
        timeout(DEADLINE, ends).await.expect("it ends");

        let task = app.task(id);
        assert!(!task.state.is_active(), "{}: {}", failing.what, task.reason);
        let stop = app.open_store().retry_stop().unwrap();
        assert_eq!(stop, None, "{}: {}", failing.what, task.reason);
        // As after any other stop of the daemon.
        assert_eq!(task.next_start(), None, "{}", failing.what);
        if failing.what == "gate" || failing.what == "review" {
            failing.assert_no_result(&app, id);
        }
        tokio::time::resume();
    }
}

/// A stop that is not noticed takes the whole wait.
#[tokio::test]
async fn a_person_who_stops_a_task_that_waits_ends_the_wait_and_the_failure_counts() {
    for failing in ALL {
        let (app, id) = failing.waits().await;
        let began = Instant::now();

        let stopped = app.stop(id).await;

        let took = began.elapsed();
        assert!(took < MOMENT, "{}: {took:?}", failing.what);
        assert_eq!(stopped.next_start(), None, "{}", failing.what);
        let stop = app.open_store().retry_stop().unwrap();
        let counted = stop.is_some_and(|stop| stop.task == id);
        assert_eq!(
            counted, failing.fails,
            "{}: {}",
            failing.what, stopped.reason
        );
        tokio::time::resume();
    }
}

#[tokio::test]
async fn a_person_who_stops_the_project_now_ends_the_wait_and_the_failure_counts() {
    let (app, id) = FAILS.waits().await;
    let began = Instant::now();

    // This waits in a thread, and a paused clock stands still then. So a stop that is not noticed
    // would hang here, unless the clock goes on after a while.
    let stop = app.scheduler.stop_project(app.project.clone(), None, true);
    let mut stop = pin!(stop);
    let (tell, hangs) = oneshot::channel();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(10));
        // Nobody listens anymore if it did not hang.
        let _ = tell.send(());
    });
    let stopped = tokio::select! {
        stopped = &mut stop => stopped,
        _ = hangs => {
            tokio::time::resume();
            stop.await
        }
    };
    stopped.unwrap();
    app.ended(id).await;

    let took = began.elapsed();
    assert!(took < MOMENT, "{took:?}");
    let stop = app.open_store().retry_stop().unwrap().unwrap();
    assert_eq!(stop.task, id);
}

/// Nobody stops anything.
#[tokio::test]
async fn a_failure_of_an_automatic_retry_is_recorded_and_counts_once_the_wait_is_over() {
    let (app, id) = FAILS.waits().await;

    let ended = app.ended(id).await;

    assert_eq!(ended.state, TaskState::Error, "{}", ended.reason);
    let stop = app.open_store().retry_stop().unwrap().unwrap();
    assert_eq!(stop.task, id);
}
