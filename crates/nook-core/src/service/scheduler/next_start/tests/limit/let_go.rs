//! Between the end of a run and the moment in which it lets go of the worktree: what a person asks
//! for then, and a run that hangs there.

use super::*;

#[tokio::test]
async fn a_person_who_interrupts_a_task_just_after_its_limit_keeps_it_from_being_resumed() {
    for lets_go in [false, true] {
        let app = limited(PASSING);
        let stopped = app.stopped_at(1, Some(this_second() + hours(2))).await;
        let id = stopped.id;
        assert!(stopped.next_start().is_some(), "{}", stopped.reason);
        let interruption = app.hang(id);
        if lets_go {
            app.end_hang(id);
        }
        let interrupt = || app.scheduler.interrupt(app.project.clone(), id);

        interrupt().await.unwrap();

        let declined = app.task(id);
        assert_eq!(declined.no_resume(), Some(NoResume::Declined));
        assert_eq!(
            (declined.state, declined.next_start()),
            (stopped.state, None)
        );
        assert_eq!(app.planned().await, []);
        assert!(
            !interruption.is_requested(),
            "nothing runs that could be told"
        );
        // There is nothing left to do for another one.
        let events = app.open_store().events(id).unwrap();
        interrupt().await.unwrap();
        assert_eq!(app.open_store().events(id).unwrap(), events);
    }
}

/// `nook task stop` and `s` in the terminal UI.
#[tokio::test]
async fn a_person_who_stops_a_task_just_after_its_limit_is_told_that_it_was_too_late() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() + hours(2))).await;
    let id = stopped.id;
    app.hang(id);

    let refused = app.scheduler.stop(&app.project, id).await.unwrap_err();

    let says = "task 1 is error; only a preparing, running, or verifying task can be stopped";
    assert_eq!(refused.to_string(), says);
    // The screen still says when it resumes, and offers not to.
    assert_eq!(app.task(id), stopped);
}

#[tokio::test]
async fn a_task_at_its_limit_is_not_resumed_after_a_stop_of_its_project_until_that_goes_on() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let (id, planned) = (stopped.id, stopped.next_start().unwrap());
    app.hang(id);
    let name = || app.project.clone();
    let stop = app.scheduler.stop_project(name(), None, true);
    let lets_go = async {
        let is_stopped = || app.open_store().stop().unwrap().is_some();
        until("the project is stopped", is_stopped).await;
        app.end_hang(id);
    };

    let (stop, ()) = tokio::join!(stop, lets_go);

    stop.unwrap();
    assert_eq!(app.planned().await, []);
    app.start_all().await;
    assert_eq!(app.planned().await, [(name(), id, planned)]);
}

#[tokio::test]
async fn a_daemon_that_stops_just_after_the_limit_leaves_the_resume_to_the_next_one() {
    let mut app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    app.hang(stopped.id);

    let mut stops = app.scheduler.close();
    timeout(DEADLINE, stops.shutdown()).await.expect("it stops");
    app.restart().await;

    assert_eq!(app.task(stopped.id), stopped);
    let planned = stopped.next_start().unwrap();
    let found = [(app.project.clone(), stopped.id, planned)];
    assert_eq!(app.planned().await, found);
}

/// The conversation is a run of its own, but the task then waits for the same start as before.
#[tokio::test]
async fn a_resume_waits_for_what_the_last_try_left_also_after_a_conversation_that_did_nothing() {
    let app = limited_with_setup();
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    app.set_up_with(id, "exit 3");
    app.start_as(id, stopped.next_start().unwrap()).await;
    let failed = app.ended(id).await;
    app.until_over(id).await;
    // As if nobody could stop the setup.
    let left = Unstoppable::of(&app, id, None).await;
    app.set_up_with(id, "");
    let planned = failed.next_start().unwrap();
    let talks = app.scheduler.start_conversation(app.project.clone(), id);
    let begun = timeout(DEADLINE, talks).await.expect("it begins");
    assert_eq!(begun.unwrap().runs, 3);
    app.until_begun(2).await;
    app.go(2, "exit 0");
    let back = app.end(id).await;
    assert_eq!((back.state, &back.reason), (failed.state, &failed.reason));
    assert_eq!(back.next_start(), Some(planned));

    let waits = app.start_as(id, planned).await;

    let why = waits.start_failed.unwrap().to_string();
    let says = format!(
        "no resume yet: its process group {} may still run",
        left.group
    );
    assert_eq!((waits.runs, why), (3, says));
    drop(left);
    app.start_as(id, planned).await;
    app.work(3, 1).await;
    assert_eq!(app.ended(id).await.state, TaskState::Passed);
}

impl App {
    /// Starts all that is `planned` as at `now`, in order. One that waits for a run which hangs
    /// would wait for ever, so that is let go before the test fails.
    async fn start_all_as(&self, planned: &[Planned], now: SystemTime) {
        let starts = self.scheduler.clone().start_in_order(planned.to_vec(), now);
        let started = timeout(DEADLINE, starts).await;
        if started.is_err() {
            for (_, id, _) in planned {
                self.end_hang(*id);
            }
        }
        assert_eq!(
            started.expect("no start waits for a run that hangs"),
            planned
        );
    }
}

#[tokio::test]
async fn a_run_that_hangs_delays_only_the_resume_of_its_own_task_and_that_one_says_so() {
    let app = limited(PASSING);
    let end = Some(this_second() - hours(1));
    let first = app.stopped_at(1, end).await;
    let second = app.stopped_at(2, end).await.id;
    let id = first.id;
    app.hang(id);
    let planned = app.planned().await;
    let order: Vec<_> = planned.iter().map(|(_, id, _)| *id).collect();
    assert_eq!(order, [id, second]);

    // Each run lets go a moment after its end, so that alone is nothing to tell.
    let just_after = first.state_since + FOLLOW_INTERVAL - Duration::from_millis(1);
    app.start_all_as(&planned, just_after).await;

    assert_eq!(app.task(second).runs, 2);
    assert_eq!(app.task(id), first);
    app.work(3, 2).await;
    assert_eq!(app.end(second).await.state, TaskState::Passed);

    app.start_all_as(&planned[..1], first.state_since + FOLLOW_INTERVAL)
        .await;
    let waits = app.task(id);
    let why = waits.start_failed.as_ref().unwrap().to_string();
    let says = "no resume yet: the last run of task 1 still works in its worktree";
    assert_eq!(why, says);
    assert_eq!(app.planned().await, planned[..1]);

    app.end_hang(id);
    app.start_all_as(&planned[..1], SystemTime::now()).await;
    app.work(4, 1).await;
    let resumed = app.end(id).await;
    assert_eq!(
        (resumed.state, resumed.start_failed),
        (TaskState::Passed, None)
    );
}

/// What the look found then can have been that the task can start only now.
#[tokio::test]
async fn a_task_that_was_due_again_during_its_start_is_looked_at_as_soon_as_that_is_over() {
    let app = limited(PASSING);
    let stopped = app.stopped_at(1, Some(this_second() - hours(1))).await;
    let id = stopped.id;
    // The end of the run said so already.
    let said = app.scheduler.0.to_start.notified();
    timeout(DEADLINE, said).await.expect("the run is over");
    app.hang(id);
    let lock = ProjectLock::acquire(&app.nook.project_lock(&app.project)).unwrap();
    let looks = Cell::new(0);
    let clock = || {
        looks.set(looks.get() + 1);
        SystemTime::now()
    };
    let is_look = |look| {
        let looks = &looks;
        // Without the reason, the next one comes only after the whole interval.
        timeout(
            FOLLOW_INTERVAL / 2,
            until("a look", move || looks.get() >= look),
        )
    };
    let goes_on = async {
        // Its start waits for the lock.
        is_look(1).await.unwrap();
        app.scheduler.0.to_start.notify_one();
        is_look(2).await.unwrap();
        assert_eq!(app.task(id), stopped);
        drop(lock);
        let looks_again = is_look(3).await;
        // Before the test can fail: a start that waits for the run would keep it from ending.
        app.end_hang(id);
        looks_again.expect("it looks again");
        app.work(2, 1).await;
        app.end(id).await
    };

    let resumed = tokio::select! {
        () = app.scheduler.clone().start_planned_tasks(clock) => unreachable!(),
        resumed = goes_on => resumed,
    };

    assert_eq!((resumed.state, resumed.runs), (TaskState::Passed, 2));
}
