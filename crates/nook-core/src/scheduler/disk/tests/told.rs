//! Tests of what a client that follows a project is told about its worktrees.

use tokio::time::{pause, resume};

use super::*;
use crate::protocol::Response;
use crate::subscription::{LiveTasks, Subscription};

/// The messages that `client` gets next.
async fn next(client: &mut Subscription) -> Vec<Response> {
    let messages = timeout(DEADLINE, client.next()).await;
    messages.expect("nothing is told").unwrap()
}

/// Whether there is nothing to tell `client`.
async fn is_silent(client: &mut Subscription) -> bool {
    // The time passes at once when all wait.
    pause();
    let told = timeout(DEADLINE, client.next()).await;
    resume();
    told.is_err()
}

/// What `messages` say about the worktrees.
fn disk_in(messages: &[Response]) -> Vec<&WorktreesDisk> {
    let found = messages.iter().filter_map(|message| match message {
        Response::WorktreesDisk(disk) => Some(disk),
        _ => None,
    });
    found.collect()
}

/// Takes in the only message there is, which is about the worktrees, and returns it.
async fn next_disk(client: &mut Subscription) -> WorktreesDisk {
    let messages = next(client).await;
    let [Response::WorktreesDisk(disk)] = &messages[..] else {
        panic!("{messages:?}");
    };
    disk.clone()
}

#[tokio::test]
async fn who_follows_a_project_is_told_at_first_also_that_nothing_is_known() {
    let app = that_builds();
    app.run("build").await;
    let client = app.scheduler.subscribe(app.project.clone(), None);
    let mut client = client.await.unwrap();
    let first = next(&mut client).await;
    let [disk] = disk_in(&first)[..] else {
        panic!("{first:?}");
    };
    assert_eq!(disk.tasks, []);
    assert_eq!(disk.all.describe(), "1 worktree, not measured yet");
    assert!(is_silent(&mut client).await);

    // One that comes back and missed no event does not know it either.
    let last = app.open_store().last_seq().unwrap();
    let client = app.scheduler.subscribe(app.project.clone(), Some(last));
    let resumed = next(&mut client.await.unwrap()).await;
    assert_eq!(disk_in(&resumed), [disk]);
}

/// No event comes with a number, and nobody has to ask for it.
#[tokio::test]
async fn who_waits_is_told_as_soon_as_a_worktree_is_measured() {
    let app = that_builds();
    let task = app.run("build").await;
    let client = app.scheduler.subscribe(app.project.clone(), None);
    let mut client = client.await.unwrap();
    next(&mut client).await;
    let mut told = pin!(client.next());
    pause();
    let early = timeout(DEADLINE, &mut told).await;
    assert!(early.is_err(), "{early:?}");
    resume();

    measure_after(&app, Duration::ZERO).await;

    let told = timeout(DEADLINE, told).await.expect("nothing is told");
    let told = told.unwrap();
    let [disk] = disk_in(&told)[..] else {
        panic!("{told:?}");
    };
    assert_eq!(disk.of(task.id).disk, disk_of(&app, task.id).await);
    assert!(disk.of(task.id).disk.is_some());
}

#[tokio::test]
async fn a_number_that_comes_and_goes_is_told_with_the_same_values_as_to_who_asks() {
    let app = that_builds();
    let task = app.run("build").await;
    let subscribe = async |after| {
        let client = app.scheduler.subscribe(app.project.clone(), after);
        client.await.unwrap()
    };
    let mut client = subscribe(None).await;
    next(&mut client).await;

    measure_after(&app, Duration::ZERO).await;
    let told = next_disk(&mut client).await;
    let expected = TaskDisk {
        disk: disk_of(&app, task.id).await,
        ..TaskDisk::unknown(task.id)
    };
    assert!(expected.disk.is_some());
    assert_eq!(told.tasks, [expected]);
    assert_eq!(told.all, sum_of(&app).await);
    let mut live = LiveTasks::default();
    assert_eq!(live.disk(), None);
    live.apply(Response::WorktreesDisk(told.clone()));
    assert_eq!(live.disk(), Some(&told));
    // A client that comes back has not heard of it either.
    let last = app.open_store().last_seq().unwrap();
    let resumed = next(&mut subscribe(Some(last)).await).await;
    assert_eq!(disk_in(&resumed), [&told]);

    // It could not get back, and stays where the person finds it.
    once_out_is_gone(&task.worktree, "src/file", IN_THE_WAY);
    reclaim(&app).await;
    let told = next_disk(&mut client).await;
    let details = app.scheduler.task_details(&app.project, task.id);
    let kept_output = details.await.unwrap().kept_output;
    let [place] = &kept_output[..] else {
        panic!("{kept_output:?}");
    };
    let expected = TaskDisk {
        kept_output: vec![place.clone()],
        ..TaskDisk::unknown(task.id)
    };
    assert_eq!(told.tasks, [expected]);
    assert_eq!(told.all.describe(), "1 worktree, not measured yet");

    // Nobody tells Nook of this, so it is seen at the next look.
    fs::remove_dir_all(place).unwrap();
    due(&app, Duration::ZERO).await;
    assert_eq!(next_disk(&mut client).await.tasks, []);
}

#[tokio::test]
async fn who_follows_a_project_is_told_only_what_is_new_in_that_one() {
    let app = that_builds();
    app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let client = app.scheduler.subscribe(app.project.clone(), None);
    let mut client = client.await.unwrap();
    next(&mut client).await;
    let revision = |project: &ProjectName| app.scheduler.0.measures.borrow().revision(project);

    assert!(due(&app, Duration::ZERO).await.is_empty());
    assert!(is_silent(&mut client).await, "it is all as before");
    let before = revision(&app.project);
    let other = "other".parse().unwrap();
    app.scheduler.change_measures(&other, |_| ());
    assert_eq!((revision(&other), revision(&app.project)), (1, before));
    assert!(is_silent(&mut client).await);

    // This one begins and ends with the same number.
    let id = TaskId::new(1).unwrap();
    drop(app.scheduler.begin_change(&app.project, id));
    assert!(revision(&app.project) > before);
    assert!(is_silent(&mut client).await);
}

/// Nobody has looked at the disk since, but the events say it.
#[tokio::test]
async fn a_worktree_counts_from_the_event_on_with_which_it_is_made() {
    let app = that_builds();
    let client = app.scheduler.subscribe(app.project.clone(), None);
    let mut client = client.await.unwrap();
    let first = next(&mut client).await;
    assert_eq!(disk_in(&first), [&WorktreesDisk::default()]);
    app.run("build").await;
    let told = async {
        loop {
            let messages = next(&mut client).await;
            if let Some(disk) = disk_in(&messages).pop() {
                return disk.all.worktrees;
            }
        }
    };
    assert_eq!(timeout(DEADLINE, told).await.unwrap(), 1);
}
