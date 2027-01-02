use std::fs;
use std::num::NonZeroUsize;
use std::thread;
use std::time::Duration;

use nook_protocol::event::{BranchLeft, Event, TaskCreated};
use nook_test_support::{run_until_stopped, wait_until};
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;
use tokio::time::{resume, timeout};

use super::fixture::{App, DO_NOTHING};
use super::{STORE_RETRY, Scheduler};
use crate::Error;
use crate::records::config::load_project;
use crate::records::hold::Limits;
use crate::records::store::fixture::{change, created, group};
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::task_log::operations;
use crate::repository::branch::BranchName;
use crate::repository::project::ProjectName;
use crate::system::lock::ProjectLock;
use crate::system::paths::NookDir;

/// The paused clock moves on only when every task is idle and no blocking work runs. So the timeout
/// passes exactly when both the scheduler and the client wait to try again.
#[tokio::test(start_paused = true)]
async fn a_task_whose_store_cannot_be_opened_ends_once_it_can() {
    let app = App::new(&format!("max_parallel = 1\n{DO_NOTHING}"));
    let (scheduler, project, nook) = (&app.scheduler, &app.project, &app.nook);
    let mut store = app.open_store();
    let mut request = || {
        let limits = Limits::new(NonZeroUsize::MIN);
        let created = store.request_task(&limits, false, &[], &[], |id, trigger, _| {
            let branch = BranchName::for_task(id);
            let worktree = nook.task_worktree(project, &branch);
            let branch = branch.as_str().to_owned();
            let created = TaskCreated::new(trigger, branch, worktree, "requested".to_owned())?;
            let created = created.with_agent("fake".to_owned());
            Ok(created.with_prompt("a prompt".to_owned()))
        });
        created.unwrap()
    };
    let (first, second) = (request(), request());
    let loaded = load_project(nook, project).unwrap();

    let dir = nook.project_dir(project);
    let aside = app.home.path().join("aside");
    fs::rename(&dir, &aside).unwrap();
    fs::write(&dir, "").unwrap();
    let id = first.id;
    let running = scheduler.running().as_mut().map(|running| {
        running.start(scheduler, project, first, &loaded);
    });
    assert!(running.is_some(), "the scheduler is open");
    let early = timeout(STORE_RETRY / 2, scheduler.wait(project, id)).await;
    assert!(early.is_err(), "the client should still wait: {early:?}");

    fs::remove_file(&dir).unwrap();
    fs::rename(&aside, &dir).unwrap();
    resume();

    let first = scheduler.wait(project, id).await.unwrap();
    assert_eq!(first.state, TaskState::Error);
    assert!(first.reason.contains("nobody can tell"), "{first:?}");
    let second = scheduler.wait(project, second.id).await.unwrap();
    assert_eq!(second.state, TaskState::NeedsReview, "{second:?}");
}

#[tokio::test]
async fn an_error_of_nook_leaves_in_doubt_what_an_agent_got_that_told_of_nothing() {
    let app = App::new(DO_NOTHING);
    let mut store = app.open_store();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let ready = change(TaskState::Preparing, TaskState::Running, "ready");
    store.change_state(task.id, ready).unwrap();
    let logs = app.nook.task_logs(&app.project, task.id);
    fs::create_dir_all(&logs).unwrap();
    fs::write(operations::path(&logs), "").unwrap();

    let reason = "the disk is full".to_owned();
    let recorded = app
        .scheduler
        .record_error(&app.project, task.id, reason, false);

    recorded.unwrap();
    let last = store.events(task.id).unwrap().pop().unwrap().event;
    let Event::StateChanged(change) = last else {
        panic!("{last:?}");
    };
    assert_eq!(change.to, TaskState::Error);
    assert!(change.agent_in_doubt);
}

#[tokio::test]
async fn an_error_of_nook_does_not_hide_that_the_agent_ran() {
    let app = App::new(DO_NOTHING);
    let mut store = app.open_store();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let ready = change(TaskState::Preparing, TaskState::Running, "ready");
    store.change_state(id, ready).unwrap();
    store.record_process_group(id, group(7, None)).unwrap();
    let done = change(TaskState::Running, TaskState::Verifying, "it is done");
    store.keep_end(id, &done);

    let reason = "the disk is full".to_owned();
    let recorded = app.scheduler.record_error(&app.project, id, reason, false);

    recorded.unwrap();
    assert!(store.task(id).unwrap().tokens.sum().is_some());
}

/// The request reads the configuration and then waits for `running`, and `meanwhile` happens then.
/// Returns its answer, and the state of the task after it.
async fn another_run_while(
    kind: &str,
    meanwhile: impl FnOnce(&NookDir, &ProjectName, &mut Option<super::Running>),
) -> (Result<Task, Error>, TaskState) {
    let app = App::new(
        "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
         interactive_args = [\"{prompt}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"false\"\n",
    );
    let (scheduler, project) = (&app.scheduler, &app.project);
    let id = app.request().await;
    let task = scheduler.wait(project, id).await.unwrap();
    assert_eq!(task.state, TaskState::Failed, "{task:?}");
    block_until("the run is over", || {
        scheduler.is_over(project, id).unwrap()
    });

    let mut held = scheduler.running();
    let asked = thread::spawn({
        let (scheduler, project) = (scheduler.clone(), project.clone());
        let runtime = tokio::runtime::Handle::current();
        let kind = kind.to_owned();
        move || match kind.as_str() {
            "recheck" => runtime.block_on(scheduler.recheck(project, id, Vec::new())),
            "retry" => runtime.block_on(scheduler.retry(project, id, None, None)),
            _ => runtime.block_on(scheduler.start_conversation(project, id)),
        }
    });
    // It takes the project lock after it has read the configuration.
    let lock = app.nook.project_lock(project);
    block_until("the run holds the project lock", || {
        ProjectLock::try_acquire(&lock).unwrap().is_none()
    });
    meanwhile(&app.nook, project, &mut held);
    drop(held);
    let asked = asked.join().unwrap();
    (asked, app.open_store().task(id).unwrap().state)
}

#[tokio::test]
async fn another_run_does_not_start_in_a_project_that_was_removed_meanwhile() {
    for kind in ["recheck", "retry", "conversation"] {
        let (asked, state) = another_run_while(kind, |nook, project, _| {
            crate::repository::project::unregister(nook, project, &mut |_| Ok(())).unwrap();
        })
        .await;
        let error = asked.unwrap_err();
        assert!(
            matches!(error, Error::ProjectNotFound { .. }),
            "{kind}: {error:?}"
        );
        assert_eq!(state, TaskState::Failed, "{kind}");
    }
}

#[tokio::test]
async fn another_run_does_not_start_once_the_scheduler_is_closed() {
    for kind in ["recheck", "retry", "conversation"] {
        let (asked, state) = another_run_while(kind, |_, _, running| {
            drop(running.take());
        })
        .await;
        assert_eq!(
            asked.unwrap_err().to_string(),
            "the daemon is stopping and accepts no new processes",
            "{kind}"
        );
        assert_eq!(state, TaskState::Failed, "{kind}");
    }
}

#[tokio::test]
async fn no_task_is_created_once_the_scheduler_is_closed() {
    let app = App::new("[[agent]]\nname = \"fake\"\ncommand = \"true\"\n");
    drop(app.scheduler.close());

    let request = app.scheduler.request(app.new_task());

    assert_eq!(
        request.await.unwrap_err().to_string(),
        "the daemon is stopping and accepts no new processes"
    );
    assert_eq!(app.open_store().tasks().unwrap(), []);
}

/// A daemon that runs tasks all day keeps only the runs that may still go on.
#[tokio::test]
async fn the_runs_that_are_over_are_not_kept() {
    let app = App::new(DO_NOTHING);
    let (scheduler, project) = (&app.scheduler, &app.project);
    for _ in 0..4 {
        let id = app.request().await;
        scheduler.wait(project, id).await.unwrap();
        block_until("the run is over", || {
            scheduler.is_over(project, id).unwrap()
        });
    }

    let kept = scheduler.running().as_ref().unwrap().tasks.len();
    assert!(kept <= 2, "{kept} runs are kept");
}

#[track_caller]
fn block_until(what: &str, is_so: impl Fn() -> bool) {
    wait_until(Duration::from_secs(60), || {
        if is_so() { Ok(()) } else { Err(what) }
    });
}

/// `ask` asks for another run when the one interrupted in the step `during` has recorded Error and
/// not yet compared the refs. Checks that the task is then in the state `started`.
///
/// The store signals an event after it has recorded it, and the signal waits while somebody looks
/// at the channel. That holds the run, and with it the thread of the test, so everything meanwhile
/// is done on other threads.
pub(super) async fn run_again_while_the_earlier_run_ends(
    during: TaskState,
    started: TaskState,
    ask: fn(&Scheduler, &ProjectName, TaskId) -> Result<Task, Error>,
) {
    let runs = format!("exec {}", run_until_stopped());
    let (agent, gate) = match during {
        TaskState::Running => (runs.as_str(), "true"),
        _ => ("true", runs.as_str()),
    };
    let app = App::new(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", \"{agent}\", \"{{prompt}}\"]\n\
         interactive_args = [\"-c\", \"{agent}\", \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"{gate}\"\n"
    ));
    let (scheduler, project) = (&app.scheduler, &app.project);
    let store = app.open_store();
    let mut recorded = scheduler.0.stores.subscribe(project);
    let id = app.request().await;
    let is_last = |event: &Event| match during {
        TaskState::Running => matches!(event, Event::AgentStarted(_)),
        _ => matches!(event, Event::ProcessGroupStarted(_)),
    };
    let step_runs = async {
        while store.task(id).unwrap().state != during
            || !is_last(&store.events(id).unwrap().last().unwrap().event)
        {
            recorded.changed().await.unwrap();
        }
    };
    let in_time = timeout(Duration::from_secs(60), step_runs).await.is_ok();
    assert!(in_time, "not {during}: {:?}", store.task(id).unwrap());

    let commit = app.repo.git(&["rev-parse", "nook/1"]);
    let left = Event::BranchLeft(BranchLeft {
        commit,
        is_quiet: true,
    });
    app.open_store().record(id, left).unwrap();
    let (holds, held) = oneshot::channel();
    let holder = spawn_blocking({
        let (scheduler, project) = (scheduler.clone(), project.clone());
        move || {
            let recorded = scheduler.0.stores.subscribe(&project);
            let signal = recorded.borrow();
            holds.send(()).unwrap();
            // The signal of any other event would hold the run before Error.
            wait_until(Duration::from_secs(60), || {
                match store.task(id).unwrap().state {
                    TaskState::Error => Ok(()),
                    state => Err((state, format!("{:?}", store.events(id).unwrap().last()))),
                }
            });
            let asked = spawn_blocking({
                let scheduler = scheduler.clone();
                move || ask(&scheduler, &project, id)
            });
            block_until("the request waits for the earlier run", || {
                scheduler.0.ended.receiver_count() == 1
            });
            drop(signal);
            asked
        }
    });
    held.await.unwrap();
    scheduler.interrupt_active(project.clone(), id).unwrap();
    let mut asked = holder.await.unwrap();

    let Ok(again) = timeout(Duration::from_secs(60), &mut asked).await else {
        drop(scheduler.close());
        scheduler.0.ended.send_replace(());
        panic!("the request and the earlier run wait for each other");
    };
    assert_eq!(again.unwrap().unwrap().state, started);
    scheduler.stop(project, id).await.unwrap();
}

/// Nook retries a task by itself, so it can run again before who waits looks.
#[tokio::test]
async fn who_waits_gets_the_first_end_also_if_the_task_runs_again() {
    let app = App::new(DO_NOTHING);
    let mut store = app.open_store();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let id = task.id;
    let failed = change(TaskState::Preparing, TaskState::Failed, "the first");
    let failed = store.change_state(id, failed).unwrap();
    let again = change(TaskState::Failed, TaskState::Preparing, "again");
    store.change_state(id, again).unwrap();
    let (_tell, news) = tokio::sync::watch::channel(());
    let scheduler = &app.scheduler;
    let end = scheduler.first_end(&app.project, id, task.state_event, news);
    let end = timeout(Duration::from_secs(60), end).await;
    assert_eq!(end.expect("it has ended").unwrap(), failed);
}
