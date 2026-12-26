use std::sync::mpsc;
use std::time::UNIX_EPOCH;

use nook_test_support::{TestRepo, wait_until_exists};
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::super::fixture::{App, DEADLINE, until};
use super::*;
use crate::lock::ProjectLock;
use crate::scheduler::Work;
use crate::task::TaskState;

const BIG: u64 = 300_000;

/// The gate makes `out/`, which Git ignores. The agent of a task with the prompt `wait` waits for
/// the file `go` in the home directory, and fails. One task runs at a time.
fn that_builds() -> App {
    let app = App::new("");
    let go = format!("\"{}/go\"", app.home.path().display());
    app.repo.write_nook_toml(&format!(
        "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", '''\n\
         case \"$0\" in *wait*) {}\nexit 1 ;; esac\necho x >> code\n''', \"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\n\
         command = \"mkdir -p out && head -c {BIG} /dev/urandom > out/built\"\n\
         [worktree]\nreclaim = [\"./out\", \"src\"]\n",
        wait_until_exists(&go)
    ));
    app.repo.write(".gitignore", "out/\n");
    app.repo.write("src/file", "x\n");
    app.repo.commit("build something");
    app
}

fn blocks(paths: &[PathBuf]) -> u64 {
    let found = paths.iter().map(|path| fs::symlink_metadata(path).unwrap());
    found.map(|found| found.blocks() * 512).sum()
}

/// Which tasks have a worktree that is to be measured `after` this time.
async fn due(app: &App, after: Duration) -> Vec<Place> {
    let now = SystemTime::now() + after;
    let project = app.project.clone();
    let look = move |this: &Scheduler| this.to_measure(&project, now, &mut || true);
    app.scheduler.blocking(look).await
}

fn measure_at(app: &App, place: &Place) {
    app.scheduler.measure_now(&app.project, place, &mut || true);
}

/// Measures what is due `after` this time, and returns the tasks.
async fn measure_after(app: &App, after: Duration) -> Vec<TaskId> {
    let mut measured = Vec::new();
    for place in due(app, after).await {
        measure_at(app, &place);
        measured.push(place.task.id);
    }
    measured
}

async fn drop_task(app: &App, id: TaskId) {
    let dropped = app.scheduler.drop_task(app.project.clone(), id, None);
    dropped.await.unwrap();
}

async fn disk_of(app: &App, id: TaskId) -> Option<DiskUse> {
    let details = app.scheduler.task_details(&app.project, id);
    details.await.unwrap().disk
}

async fn sum_of(app: &App) -> ProjectDiskUse {
    app.scheduler.project_disk_use(&app.project).await.unwrap()
}

#[tokio::test]
async fn a_task_has_the_size_of_its_worktree_with_and_without_output() {
    let app = that_builds();
    let task = app.run("build").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    assert_eq!(disk_of(&app, task.id).await, None);
    assert_eq!(
        sum_of(&app).await.describe(),
        "1 worktree, not measured yet"
    );

    let before = SystemTime::now();
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);

    let disk = disk_of(&app, task.id).await.unwrap();
    let out = ["out", "out/built"].map(|path| task.worktree.join(path));
    assert_eq!(disk.reclaimable_bytes, Some(blocks(&out)));
    assert!(disk.reclaimable_bytes >= Some(BIG), "{disk:?}");
    assert!(disk.is_complete && disk.bytes > blocks(&out), "{disk:?}");
    assert!((before..=SystemTime::now()).contains(&disk.measured_at));
    let sum = sum_of(&app).await;
    assert_eq!(
        (sum.worktrees, sum.incomplete, sum.bytes),
        (1, 0, disk.bytes)
    );

    fs::remove_dir_all(task.worktree.join("out")).unwrap();
    assert_eq!(measure_after(&app, LONGEST).await, [task.id]);
    let without = disk_of(&app, task.id).await.unwrap();
    assert_eq!(without.reclaimable_bytes, Some(0));
    assert_eq!(without.bytes, disk.bytes - disk.reclaimable_bytes.unwrap());
}

#[tokio::test]
async fn settings_that_cannot_be_read_leave_only_the_output_unknown() {
    let app = that_builds();
    let task = app.run("build").await;
    app.repo.write_nook_toml("[worktree]\nreclaim = 7\n");
    app.repo.commit("a mistake");
    measure_after(&app, Duration::ZERO).await;
    let disk = disk_of(&app, task.id).await.unwrap();
    assert!(disk.is_complete && disk.bytes >= BIG, "{disk:?}");
    assert_eq!(disk.reclaimable_bytes, None);
    let sum = sum_of(&app).await;
    assert_eq!((sum.incomplete, sum.reclaimable_unknown), (0, 1));
    // It is tried again sooner than if all was known.
    assert!(due(&app, SHORTEST).await.is_empty());
    assert_eq!(due(&app, PARTLY).await.len(), 1);
}

#[tokio::test]
async fn output_that_is_not_measured_to_its_end_has_no_number() {
    let app = that_builds();
    let task = app.run("build").await;
    // Nook can remove what is so deep, but does not measure it.
    fs::create_dir_all(task.worktree.join("out").join("d/".repeat(110))).unwrap();
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    let mut go_on = || true;
    let outputs =
        app.scheduler
            .outputs(&app.project, &place.task, &mut Pace::new(BURST, &mut go_on));
    assert_eq!(outputs.unwrap(), [Path::new("out")]);
    measure_at(&app, &place);
    let disk = disk_of(&app, task.id).await.unwrap();
    assert!(!disk.is_complete && disk.bytes >= BIG, "{disk:?}");
    assert_eq!(disk.reclaimable_bytes, None);
    let sum = sum_of(&app).await;
    assert_eq!((sum.incomplete, sum.reclaimable_unknown), (1, 0));
}

#[test]
fn a_number_is_old_after_a_run_after_a_removal_and_after_a_day() {
    let measured_at = UNIX_EPOCH + LONGEST;
    let measure = |runs, is_complete, reclaimable_bytes| Measure {
        which: Which {
            made: 1,
            is_closed: false,
        },
        identity: (1, None),
        shared: Arc::default(),
        runs,
        disk: DiskUse {
            bytes: 7,
            is_complete,
            reclaimable_bytes,
            measured_at,
        },
    };
    for (measure, limit) in [
        (measure(Some(2), true, Some(0)), LONGEST),
        (measure(Some(2), true, None), PARTLY),
        (measure(Some(2), false, Some(0)), PARTLY),
        (measure(Some(1), true, Some(0)), SHORTEST),
        (measure(None, true, Some(0)), SHORTEST),
    ] {
        let is_old = |now| measure.is_old(2, now);
        let instant = Duration::from_millis(1);
        assert!(!is_old(measured_at), "{measure:?}");
        assert!(
            !is_old(measured_at + limit.saturating_sub(instant)),
            "{measure:?}"
        );
        assert!(is_old(measured_at + limit), "{measure:?}");
        // The clock was set back.
        assert!(
            is_old(UNIX_EPOCH + LONGEST.saturating_sub(instant)),
            "{measure:?}"
        );
    }
}

#[tokio::test]
async fn a_worktree_is_left_alone_while_its_task_runs_and_its_old_number_stays() {
    let app = that_builds();
    fs::write(app.home.path().join("go"), "").unwrap();
    let task = app.run("wait").await;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    measure_at(&app, &place);
    let before = disk_of(&app, task.id).await.unwrap();
    assert!(due(&app, PARTLY).await.is_empty());

    fs::remove_file(app.home.path().join("go")).unwrap();
    let retry = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    retry.await.unwrap();
    // The agent cannot end before the file is there again.
    assert!(due(&app, LONGEST).await.is_empty());
    // This one was chosen before the run began.
    measure_at(&app, &place);
    assert_eq!(disk_of(&app, task.id).await.unwrap(), before);

    fs::write(app.home.path().join("go"), "").unwrap();
    app.end(task.id).await;
    assert!(due(&app, Duration::ZERO).await.is_empty(), "too soon");
    assert_eq!(measure_after(&app, SHORTEST).await, [task.id]);
    assert_ne!(disk_of(&app, task.id).await.unwrap(), before);
    assert!(due(&app, SHORTEST).await.is_empty());
}

#[tokio::test]
async fn a_number_is_old_once_output_was_removed_also_while_it_is_measured() {
    let app = that_builds();
    let task = app.run("build").await;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    measure_at(&app, &place);
    assert!(due(&app, SHORTEST).await.is_empty());

    // A day after the run, its output goes.
    let reclaim = |this: &Scheduler| this.reclaim_until(|| false);
    app.scheduler.blocking(reclaim).await;
    assert!(!task.worktree.join("out").exists());
    assert_eq!(due(&app, SHORTEST).await.len(), 1);

    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    app.scheduler.measure_now(&app.project, &place, &mut || {
        scheduler.note_reclaimed(&project, task.id);
        true
    });
    assert_eq!(due(&app, SHORTEST).await.len(), 1);
}

#[tokio::test]
async fn a_closed_task_counts_only_while_its_worktree_is_there() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    drop_task(&app, task.id).await;
    assert_eq!(sum_of(&app).await, ProjectDiskUse::default());
    assert_eq!(disk_of(&app, task.id).await, None);

    // As if it could not be removed. It counts from the next look on.
    fs::create_dir_all(task.worktree.join("out")).unwrap();
    fs::write(task.worktree.join("out/built"), vec![7; 300_000]).unwrap();
    assert_eq!(sum_of(&app).await, ProjectDiskUse::default());
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    let says = sum_of(&app).await.describe();
    assert_eq!(says, "1 worktree, not measured yet");
    assert_eq!(disk_of(&app, task.id).await, None, "it was another one");
    measure_at(&app, &place);
    let disk = disk_of(&app, task.id).await.unwrap();
    assert!(disk.bytes >= BIG, "{disk:?}");
    assert_eq!(disk.reclaimable_bytes, Some(0), "Nook does not look there");
    let sum = sum_of(&app).await;
    assert_eq!((sum.worktrees, sum.bytes), (1, disk.bytes));

    fs::remove_dir_all(&task.worktree).unwrap();
    assert!(due(&app, LONGEST).await.is_empty());
    assert_eq!(sum_of(&app).await, ProjectDiskUse::default());
}

#[tokio::test]
async fn a_worktree_that_nook_makes_anew_has_no_number_of_the_one_before() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    drop_task(&app, task.id).await;
    let retry = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    retry.await.unwrap();
    let again = app.end(task.id).await;
    assert_eq!(again.worktree, task.worktree);
    // Nobody has looked since.
    assert_eq!(disk_of(&app, task.id).await, None);
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
    assert!(disk_of(&app, task.id).await.is_some());
}

#[tokio::test]
async fn a_worktree_that_somebody_else_replaces_or_removes_loses_its_number() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let away = app.home.path().join("away");
    fs::rename(&task.worktree, &away).unwrap();
    fs::create_dir(&task.worktree).unwrap();
    assert_eq!(due(&app, Duration::ZERO).await.len(), 1);
    assert_eq!(disk_of(&app, task.id).await, None);
    assert_eq!(sum_of(&app).await.worktrees, 1);

    fs::remove_dir(&task.worktree).unwrap();
    assert!(due(&app, Duration::ZERO).await.is_empty());
    assert_eq!(sum_of(&app).await, ProjectDiskUse::default());
}

#[tokio::test]
async fn a_disk_that_is_away_changes_nothing_of_what_is_known() {
    let app = that_builds();
    let closed = app.run("build").await;
    let open = app.run("build").await;
    drop_task(&app, closed.id).await;
    assert_eq!(measure_after(&app, Duration::ZERO).await, [open.id]);
    let before = sum_of(&app).await;
    assert_eq!(before.worktrees, 1);

    // The directory of the worktrees is on another disk, which is not there now.
    let worktrees = open.worktree.parent().unwrap();
    let disk = app.home.path().join("disk");
    fs::rename(worktrees, &disk).unwrap();
    std::os::unix::fs::symlink(app.home.path().join("none"), worktrees).unwrap();
    assert!(due(&app, LONGEST).await.is_empty());
    assert_eq!(sum_of(&app).await, before);

    fs::remove_file(worktrees).unwrap();
    fs::rename(&disk, worktrees).unwrap();
    assert!(due(&app, SHORTEST).await.is_empty());
    assert_eq!(sum_of(&app).await, before);
}

#[tokio::test]
async fn a_file_that_two_worktrees_have_counts_once_in_the_sum() {
    let app = that_builds();
    let one = app.run("build").await;
    let other = app.run("build").await;
    let shared = one.worktree.join("shared");
    fs::write(&shared, vec![7; 500_000]).unwrap();
    fs::hard_link(&shared, other.worktree.join("shared")).unwrap();
    // Only one of them has this one, so it stays in the sum.
    let code = one.worktree.join("code");
    fs::hard_link(code, app.home.path().join("outside")).unwrap();
    measure_after(&app, Duration::ZERO).await;
    let [first, second] = [one.id, other.id].map(|id| disk_of(&app, id));
    let both = first.await.unwrap().bytes + second.await.unwrap().bytes;
    assert_eq!(sum_of(&app).await.bytes, both - blocks(&[shared]));
}

#[tokio::test]
async fn a_look_ends_when_it_may_not_go_on() {
    let app = that_builds();
    app.run("build").await;
    app.run("build").await;
    for may_look in 0..=2 {
        let mut looked = 0;
        let due = app
            .scheduler
            .to_measure(&app.project, SystemTime::now(), &mut || {
                looked += 1;
                looked <= may_look
            });
        assert_eq!(due.len(), may_look);
    }
}

#[tokio::test]
async fn a_worktree_counts_for_the_task_that_has_it_now() {
    let app = that_builds();
    let first = app.run("build").await;
    drop_task(&app, first.id).await;
    app.repo.git(&["branch", "-D", &first.branch]);
    // As if it could not be removed at first. Nobody looks between that and the next task.
    fs::create_dir(&first.worktree).unwrap();
    assert_eq!(due(&app, Duration::ZERO).await.len(), 1);
    fs::remove_dir(&first.worktree).unwrap();
    let mut again = app.new_task();
    again.branch = Some(first.branch.parse().unwrap());
    let id = app.scheduler.request(again).await.unwrap().id;
    let second = app.end(id).await;
    assert_eq!(second.worktree, first.worktree);
    assert_eq!(sum_of(&app).await.worktrees, 1);

    assert_eq!(measure_after(&app, Duration::ZERO).await, [second.id]);
    assert_eq!(sum_of(&app).await.worktrees, 1);
}

#[tokio::test]
async fn the_directory_of_somebody_else_does_not_count() {
    let app = that_builds();
    let mut first = app.new_task();
    first.work = Work::Prompt("wait".to_owned());
    let first = app.scheduler.request(first).await.unwrap().id;
    let has_worktree = |id| {
        let history = app.open_store().history(id).unwrap();
        history.has_recorded_worktree()
    };
    until("the first one has a worktree", || has_worktree(first)).await;
    // There is no slot for this one, so it has none yet.
    let second = app.scheduler.request(app.new_task()).await.unwrap();
    fs::create_dir(&second.worktree).unwrap();
    fs::write(second.worktree.join("mine"), "x").unwrap();
    assert_eq!(sum_of(&app).await.worktrees, 1);

    drop_task(&app, second.id).await;
    assert!(due(&app, Duration::ZERO).await.is_empty());
    assert!(second.worktree.join("mine").exists());
    assert_eq!(sum_of(&app).await.worktrees, 1);
    fs::write(app.home.path().join("go"), "").unwrap();
    app.end(first).await;
    assert_eq!(measure_after(&app, Duration::ZERO).await, [first]);
}

#[tokio::test]
async fn one_project_that_cannot_be_read_does_not_keep_the_others() {
    let app = that_builds();
    let task = app.run("build").await;
    for (name, database) in [("aaa", Some("no database")), ("bbb", None)] {
        let repo = TestRepo::init(app.home.path().join(name));
        app.home.register_project(name, repo.path());
        let path = app.nook.database(&name.parse().unwrap());
        if let Some(text) = database {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text.repeat(1000)).unwrap();
        }
        assert_eq!(path.exists(), database.is_some());
    }
    let measuring = tokio::spawn(app.scheduler.clone().measure_worktrees(DEADLINE * 60));
    until("the others are measured", || is_measured(&app, task.id)).await;
    measuring.abort();
    assert!(!app.nook.database(&"bbb".parse().unwrap()).exists());
    let broken = "aaa".parse().unwrap();
    assert_eq!(app.scheduler.project_disk_use(&broken).await, None);
    assert_eq!(sum_of(&app).await.worktrees, 1);
}

#[tokio::test]
async fn a_number_belongs_to_one_project() {
    let app = that_builds();
    let task = app.run("build").await;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    measure_at(&app, &place);
    let other = "other".parse().unwrap();
    let of = |project| app.scheduler.disk_use(project, task.id, place.which);
    assert!(of(&app.project).is_some());
    assert_eq!(of(&other), None);
}

#[tokio::test]
async fn nobody_waits_while_a_worktree_is_measured() {
    let app = that_builds();
    let task = app.run("build").await;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    let (measures, begun) = oneshot::channel();
    let (go, may_go) = mpsc::channel::<()>();
    let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
    let measuring = std::thread::spawn(move || {
        let mut measures = Some(measures);
        scheduler.measure_now(&project, &place, &mut || {
            if let Some(measures) = measures.take() {
                measures.send(()).unwrap();
                may_go.recv().unwrap();
            }
            true
        });
    });
    timeout(DEADLINE, begun).await.unwrap().unwrap();

    let ask = async {
        app.scheduler.tasks(&app.project).await.unwrap();
        assert_eq!(disk_of(&app, task.id).await, None);
        assert_eq!(sum_of(&app).await.incomplete, 1);
        app.run("another one").await;
    };
    timeout(DEADLINE, ask).await.unwrap();
    let lock = ProjectLock::try_acquire(&app.nook.project_lock(&app.project));
    assert!(lock.unwrap().is_some());

    go.send(()).unwrap();
    measuring.join().unwrap();
    assert!(disk_of(&app, task.id).await.is_some());
}

#[tokio::test]
async fn a_measure_ends_with_the_daemon() {
    let app = that_builds();
    let task = app.run("build").await;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    drop(app.scheduler.close());
    measure_at(&app, &place);
    assert!(!is_measured(&app, task.id));
}

fn is_measured(app: &App, id: TaskId) -> bool {
    let key = (app.project.clone(), id);
    app.scheduler
        .with_measures(|measures| measures.last.contains_key(&key))
}

#[tokio::test]
async fn a_worktree_is_measured_after_a_run_and_from_time_to_time() {
    let app = that_builds();
    let is_measured = |id| is_measured(&app, id);
    let earlier = app.run("build").await;
    let mut measuring = tokio::task::JoinSet::new();
    measuring.spawn(app.scheduler.clone().measure_worktrees(DEADLINE * 60));
    until("the one from before is measured", || {
        is_measured(earlier.id)
    })
    .await;
    let task = app.run("build").await;
    until("the one that ended is measured", || is_measured(task.id)).await;

    measuring.abort_all();
    { app.scheduler.0.measures.lock().unwrap() }.last.clear();
    let often = Duration::from_millis(1);
    measuring.spawn(app.scheduler.clone().measure_worktrees(often));
    until("it is measured again", || is_measured(task.id)).await;
    { app.scheduler.0.measures.lock().unwrap() }.last.clear();
    until("no run has ended since", || is_measured(task.id)).await;
}
