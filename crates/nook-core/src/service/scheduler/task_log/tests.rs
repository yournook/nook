use std::fs;

use nook_protocol::event::{Event, StateChanged};

use super::KEPT;
use crate::records::store::fixture::created;
use crate::records::task::TaskState;
use crate::records::transition::Trigger;
use crate::service::scheduler::Scheduler;
use crate::service::scheduler::fixture::{App, DO_NOTHING};

/// Protects `docs/security-model.md#what-nook-protects`, "The files of old tasks go."
#[tokio::test]
async fn only_the_tasks_that_were_closed_last_keep_their_logs_and_diffs() {
    let app = App::new(DO_NOTHING);
    let mut store = app.open_store();
    let ids: Vec<_> = (0..KEPT + 3)
        .map(|number| {
            let task = store.create_task(|_| created(&format!("nook/{number}")));
            task.unwrap().id
        })
        .collect();
    let (nook, project) = (&app.nook, &app.project);
    let files = |id| (nook.task_logs(project, id), nook.task_diff(project, id));
    for &id in &ids {
        let (logs, diff) = files(id);
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(diff.parent().unwrap()).unwrap();
        fs::write(diff, "a diff").unwrap();
    }
    // One without a diff, such as a task that never ran, does not keep the others from going.
    fs::remove_file(files(ids[3]).1).unwrap();
    // The first one stays open, and the second one is closed last.
    let (open, late) = (ids[0], ids[1]);
    for &id in ids[2..].iter().chain([&late]) {
        let cancelled = StateChanged::new(TaskState::Queued, Trigger::Cancel, "cancelled".into());
        store
            .record(id, Event::StateChanged(cancelled.unwrap()))
            .unwrap();
    }

    app.scheduler.blocking(Scheduler::remove_left_behind).await;

    let gone: Vec<_> = ids
        .iter()
        .copied()
        .filter(|&id| {
            let (logs, diff) = files(id);
            assert!(!diff.exists() || logs.exists(), "task {id}");
            !logs.exists()
        })
        .collect();
    assert_eq!(gone, ids[2..4]);
    assert!(![open, late].iter().any(|id| gone.contains(id)));

    // What cannot be deleted is an error, which the daemon writes into its log.
    fs::create_dir_all(files(ids[3]).1).unwrap();
    assert!(app.scheduler.delete_old_logs(project).is_err());
}
