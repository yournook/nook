//! Tests of what a client that follows a project is told about its worktrees.

use std::slice;

use tokio::time::{pause, resume};

use super::*;
use crate::event::AgentNote;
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

/// Takes in the only message there is, which is about the worktrees, and returns it.
async fn next_disk(client: &mut Subscription) -> WorktreesDisk {
    let mut messages = next(client).await;
    match (messages.pop(), &messages[..]) {
        (Some(Response::WorktreesDisk(disk)), []) => disk,
        told => panic!("{told:?}"),
    }
}

/// A client that gets everything `after` an event, and what it is told at first of the worktrees.
/// That comes last.
async fn follow(app: &App, after: Option<u64>) -> (Subscription, WorktreesDisk) {
    let client = app.scheduler.subscribe(app.project.clone(), after);
    let mut client = client.await.unwrap();
    let first = next(&mut client).await;
    let is_disk = |message: &Response| matches!(message, Response::WorktreesDisk(_));
    assert!(!first.iter().any(is_disk), "{first:?}");
    let disk = next_disk(&mut client).await;
    (client, disk)
}

/// Records an event that has nothing to do with a worktree.
fn note(app: &App, id: TaskId) {
    let note = AgentNote {
        text: "a note".to_owned(),
        is_cut: false,
        is_complete: true,
        before_sent_back: false,
    };
    let mut store = app.scheduler.open_store(&app.project).unwrap();
    store.record_note(id, note).unwrap();
}

/// How often what the worktrees take was added up.
fn times_added(app: &App) -> usize {
    app.scheduler.0.times_added.load(Ordering::SeqCst)
}

#[tokio::test]
async fn who_follows_a_project_is_told_at_first_also_that_nothing_is_known() {
    let app = that_builds();
    app.run("build").await;
    let (mut client, disk) = follow(&app, None).await;
    assert_eq!(disk.tasks, []);
    assert_eq!(disk.all.describe(), "1 worktree, not measured yet");
    assert!(is_silent(&mut client).await);

    // One that comes back and missed no event does not know it either.
    let last = app.open_store().last_seq().unwrap();
    assert_eq!(follow(&app, Some(last)).await.1, disk);
}

/// No event comes with a number, and nobody has to ask for it.
#[tokio::test]
async fn who_waits_is_told_as_soon_as_a_worktree_is_measured() {
    let app = that_builds();
    let task = app.run("build").await;
    let (mut client, _) = follow(&app, None).await;
    let mut told = pin!(client.next());
    pause();
    let early = timeout(DEADLINE, &mut told).await;
    assert!(early.is_err(), "{early:?}");
    resume();

    measure_after(&app, Duration::ZERO).await;

    let told = timeout(DEADLINE, told).await.expect("nothing is told");
    let told = told.unwrap();
    let [Response::WorktreesDisk(disk)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(disk.of(task.id).disk, disk_of(&app, task.id).await);
    assert!(disk.of(task.id).disk.is_some());
}

#[tokio::test]
async fn a_number_that_comes_and_goes_is_told_with_the_same_values_as_to_who_asks() {
    let app = that_builds();
    let task = app.run("build").await;
    let (mut client, _) = follow(&app, None).await;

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
    assert_eq!(follow(&app, Some(last)).await.1, told);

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
    let (mut client, _) = follow(&app, None).await;
    let revision = |project: &ProjectName| app.scheduler.0.measures.borrow().revision(project);

    assert!(due(&app, Duration::ZERO).await.is_empty());
    assert!(is_silent(&mut client).await, "it is all as before");
    let before = revision(&app.project);
    let other = "other".parse().unwrap();
    let id = TaskId::new(1).unwrap();
    let kept = vec![(id, vec![PathBuf::from("/t/1.kept/1")])];
    let keep = |measures: &mut Measures| measures.keep(&other, kept);
    app.scheduler.change_measures(keep);
    assert!(revision(&other) > 0);
    assert_eq!(revision(&app.project), before);
    assert!(is_silent(&mut client).await);

    // This one begins and ends with the same number.
    drop(app.scheduler.begin_change(&app.project, id));
    assert!(revision(&app.project) > before);
    assert!(is_silent(&mut client).await);
}

/// Most looks find nothing, and a project can have a thousand closed tasks.
#[tokio::test]
async fn a_look_wakes_nobody_if_nothing_is_new() {
    let app = that_builds();
    let closed = app.run("build").await;
    drop_task(&app, closed.id).await;
    let open = app.run("build").await;
    // Each of the changes that ended just now has woken them.
    let mut measures = app.scheduler.measures();
    measures.mark_unchanged();

    // Nobody has seen the worktrees yet, but the events said the same of them.
    assert_eq!(due(&app, Duration::ZERO).await.len(), 1);
    assert!(!measures.has_changed().unwrap());

    measure_after(&app, Duration::ZERO).await;
    assert!(measures.has_changed().unwrap(), "there is a number");
    measures.mark_unchanged();
    assert!(due(&app, SHORTEST).await.is_empty());
    assert!(!measures.has_changed().unwrap());

    // One that a person removes counts at the next look, and only at that one.
    fs::remove_dir_all(&open.worktree).unwrap();
    for is_new in [true, false] {
        assert!(due(&app, Duration::ZERO).await.is_empty());
        assert_eq!(measures.has_changed().unwrap(), is_new);
        measures.mark_unchanged();
    }
}

#[tokio::test]
async fn the_worktrees_are_added_up_once_for_all_and_not_again_for_other_events() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let (mut client, disk) = follow(&app, None).await;
    let before = times_added(&app);
    let (mut another, same) = follow(&app, None).await;
    assert_eq!(same, disk);
    assert_eq!(sum_of(&app).await, disk.all);
    assert_eq!(times_added(&app), before);

    for _ in 0..3 {
        note(&app, task.id);
        for client in [&mut client, &mut another] {
            assert!(matches!(next(client).await[..], [Response::Event(_)]));
            assert!(is_silent(client).await);
        }
        assert_eq!(sum_of(&app).await, disk.all);
        // This one gets an event that the sum is older than.
        assert_eq!(follow(&app, None).await.1, disk);
    }
    assert_eq!(times_added(&app), before);

    // More events than are looked through.
    for _ in 0..FEW_EVENTS {
        note(&app, task.id);
    }
    assert_eq!(sum_of(&app).await, disk.all);
    assert_eq!(times_added(&app), before + 1);

    drop_task(&app, task.id).await;
    assert_eq!(sum_of(&app).await, ProjectDiskUse::default());
}

#[tokio::test]
#[expect(
    clippy::await_holding_lock,
    reason = "it stands for a sum that takes long"
)]
async fn events_do_not_wait_until_the_worktrees_are_added_up() {
    let app = that_builds();
    let task = app.run("build").await;
    let (mut client, _) = follow(&app, None).await;
    let added = Arc::clone(&app.scheduler.0.added.lock().unwrap()[&app.project]);
    let adding = added.lock().unwrap();

    // The sum is asked for because of the first one, and goes on during the others.
    drop_task(&app, task.id).await;
    let mut has = Vec::new();
    while !has.contains(&TaskState::Dropped) {
        for message in next(&mut client).await {
            if let Response::Event(recorded) = message
                && let Event::StateChanged(change) = recorded.event
            {
                has.push(change.to);
            }
        }
    }
    {
        let mut told = pin!(client.next());
        // The map, this test, and the one that adds up.
        let is_asked = until("the sum is asked for", || Arc::strong_count(&added) > 2);
        tokio::select! {
            told = &mut told => panic!("{told:?}"),
            () = is_asked => {}
        }
        note(&app, task.id);
        let told = timeout(DEADLINE, told).await.expect("it waits for the sum");
        let told = told.unwrap();
        assert!(matches!(told[..], [Response::Event(_)]), "{told:?}");
    }

    drop(adding);
    assert_eq!(next_disk(&mut client).await, WorktreesDisk::default());
}

/// Such as after the daemon was killed while it removed output.
#[tokio::test]
async fn output_that_nook_moves_away_later_is_told_whoever_does_it() {
    for way in ["output", "leftovers", "close", "details"] {
        let app = that_builds();
        let task = app.run("build").await;
        fs::remove_dir_all(task.worktree.join("out")).unwrap();
        if way == "leftovers" {
            fs::remove_dir_all(&task.worktree).unwrap();
        }
        due(&app, Duration::ZERO).await;
        let own = task_dir::create(&app.nook, &app.project, task.id).unwrap();
        let place = own.with_added_extension("kept").join("1");
        fs::create_dir_all(own.join(".nook-reclaimed-0/0/tool")).unwrap();
        let (mut client, disk) = follow(&app, None).await;
        assert_eq!(disk.tasks, [], "nobody has decided about it yet");

        match way {
            "output" => reclaim(&app).await,
            "leftovers" => {
                let look = |this: &Scheduler| this.remove_left_behind();
                app.scheduler.blocking(look).await;
            }
            "close" => drop_task(&app, task.id).await,
            _ => {
                // Nobody has told Nook of this.
                fs::create_dir_all(&place).unwrap();
                let details = app.scheduler.task_details(&app.project, task.id);
                details.await.unwrap();
            }
        }
        // The details would look by themselves.
        let kept = task_dir::kept(&app.nook, &app.project, task.id.into());
        assert_eq!(kept, [place], "{way}");

        let told = async {
            loop {
                for message in next(&mut client).await {
                    if let Response::WorktreesDisk(disk) = message
                        && disk.of(task.id).kept_output == kept
                    {
                        return;
                    }
                }
            }
        };
        timeout(DEADLINE, told).await.expect(way);
        // It was seen when it was moved, and not only because an event came with it.
        let measures = app.scheduler.measures();
        due(&app, Duration::ZERO).await;
        assert!(!measures.has_changed().unwrap(), "{way}");
    }
}

/// Such as when the daemon starts and the first look has not come to this project yet.
#[tokio::test]
async fn output_that_is_told_before_the_first_look_is_told_to_be_gone_too() {
    let app = that_builds();
    let task = app.run("build").await;
    let own = task_dir::create(&app.nook, &app.project, task.id).unwrap();
    let place = own.with_added_extension("kept").join("1");
    fs::create_dir_all(&place).unwrap();
    let (mut client, disk) = follow(&app, None).await;
    assert_eq!(disk.of(task.id).kept_output, slice::from_ref(&place));
    assert!(is_silent(&mut client).await);

    fs::remove_dir_all(&place).unwrap();
    let details = app.scheduler.task_details(&app.project, task.id);
    assert_eq!(details.await.unwrap().kept_output, Vec::<PathBuf>::new());

    assert_eq!(next_disk(&mut client).await.tasks, []);
}

/// Or one that has read the disk before another one could store what it saw after that.
#[tokio::test]
async fn one_look_at_what_nook_keeps_waits_for_the_other() {
    let app = that_builds();
    let id = TaskId::new(1).unwrap();
    let own = task_dir::create(&app.nook, &app.project, id).unwrap();
    let first = app.scheduler.0.kept_look.lock().unwrap();
    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    let second = std::thread::spawn(move || scheduler.look_at_kept(&project));
    // Long enough for one that does not wait. One that does passes on every machine.
    std::thread::sleep(Duration::from_millis(100));
    let place = own.with_added_extension("kept").join("1");
    fs::create_dir_all(&place).unwrap();
    drop(first);
    second.join().unwrap();

    let measures = app.scheduler.0.measures.borrow();
    assert_eq!(measures.kept[&app.project], [(id, vec![place])]);
}

#[tokio::test]
async fn the_events_of_another_database_are_not_those_since_the_last_sum() {
    let apps = [that_builds(), that_builds()];
    let stores = apps.each_ref().map(|app| {
        app.scheduler
            .open_store(&app.project)
            .expect("there is a database")
    });
    for app in &apps {
        app.run("build").await;
    }
    let [events, others] = stores.each_ref().map(|it| it.events_after(0, 100).unwrap());
    let seqs = |events: &[RecordedEvent]| -> Vec<u64> { events.iter().map(|it| it.seq).collect() };
    let since = |last| events_since(&stores[0], last).map(|events| seqs(&events));

    assert_eq!(since(None), Some(seqs(&events)));
    assert_eq!(since(Some(&events[1])), Some(seqs(&events[2..])));
    assert_eq!(since(events.last()), Some(vec![]));
    assert_eq!(since(Some(&others[1])), None);
    let beyond = RecordedEvent {
        seq: 1_000,
        ..others[1].clone()
    };
    assert_eq!(since(Some(&beyond)), None, "the new one is shorter");
}

/// Nobody has looked at the disk since, but the events say it.
#[tokio::test]
async fn a_worktree_counts_from_the_event_on_with_which_it_is_made() {
    let app = that_builds();
    let (mut client, disk) = follow(&app, None).await;
    assert_eq!(disk, WorktreesDisk::default());
    app.run("build").await;
    let told = async {
        loop {
            if let [Response::WorktreesDisk(disk)] = &next(&mut client).await[..] {
                return disk.all.worktrees;
            }
        }
    };
    assert_eq!(timeout(DEADLINE, told).await.unwrap(), 1);
}

/// Records an event and prints how long `client` waits for it, and then for the sum if that `is_new`.
async fn print_waits(app: &App, id: TaskId, client: &mut Subscription, is_new: bool) {
    note(app, id);
    let since = Instant::now();
    assert!(matches!(next(client).await[..], [Response::Event(_)]));
    print!("an event {:?}", since.elapsed());
    if is_new {
        let since = Instant::now();
        next_disk(client).await;
        print!(", the sum {:?}", since.elapsed());
    }
    println!();
}

/// Prints how long a client that follows a project with 1,000 closed tasks waits.
#[tokio::test]
#[ignore = "it makes 1,000 tasks and only prints"]
async fn how_long_a_client_waits_with_1_000_closed_tasks() {
    let app = that_builds();
    let closed = app.run("build").await;
    drop_task(&app, closed.id).await;
    let open = app.run("build").await;
    let store = app.open_store();
    let copied = store.conn().execute(
        "WITH RECURSIVE ids(id) AS (SELECT 3 UNION ALL SELECT id + 1 FROM ids WHERE id < 1001) \
         INSERT INTO events (task_id, kind, data, recorded_at) \
         SELECT ids.id, kind, replace(data, ?1, ?1 || '-' || ids.id), recorded_at \
         FROM ids, events WHERE task_id = 1 ORDER BY ids.id, seq",
        [closed.worktree.to_str().unwrap()],
    );
    println!("{} copied events", copied.unwrap());
    let tasks = store.tasks().unwrap();
    let paths: HashSet<_> = tasks.iter().map(|task| &task.worktree).collect();
    assert_eq!(paths.len(), 1001);
    let last = store.last_seq().unwrap();
    let (mut client, _) = follow(&app, Some(last)).await;
    for _ in 0..5 {
        let since = Instant::now();
        app.scheduler.tasks(&app.project).await.unwrap();
        println!("the list {:?}", since.elapsed());
        let before = times_added(&app);
        let since = Instant::now();
        due(&app, Duration::ZERO).await;
        println!("a look {:?}", since.elapsed());
        print_waits(&app, open.id, &mut client, false).await;
        let since = Instant::now();
        sum_of(&app).await;
        println!("the same sum {:?}", since.elapsed());
        assert_eq!(times_added(&app), before);
        measure_after(&app, LONGEST).await;
        print_waits(&app, open.id, &mut client, true).await;
        assert_eq!(times_added(&app), before + 1);
    }
}

/// Prints how long a client waits while two worktrees with the same 100,000 files are measured.
#[tokio::test]
#[ignore = "it makes 100,000 files and only prints"]
async fn how_long_a_client_waits_while_100_000_files_are_measured() {
    let app = that_builds();
    let outs = [app.run("build").await, app.run("build").await].map(|it| it.worktree.join("out"));
    for file in 0..100_000 {
        let dirs = outs
            .each_ref()
            .map(|out| out.join((file / 100).to_string()));
        if file % 100 == 0 {
            for dir in &dirs {
                fs::create_dir(dir).unwrap();
            }
        }
        let [one, other] = dirs.map(|dir| dir.join(file.to_string()));
        fs::write(&one, "x").unwrap();
        fs::hard_link(one, other).unwrap();
    }
    let (mut client, _) = follow(&app, None).await;
    for place in due(&app, Duration::ZERO).await {
        let id = place.task.id;
        let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
        let measuring = spawn_blocking(move || {
            let since = Instant::now();
            scheduler.measure_now(&project, &place, &mut || true);
            since.elapsed()
        });
        for _ in 0..5 {
            print_waits(&app, id, &mut client, false).await;
        }
        assert!(!measuring.is_finished());
        println!("the measure {:?}", measuring.await.unwrap());
        print_waits(&app, id, &mut client, true).await;
    }
    println!("{:?}", sum_of(&app).await);
}
