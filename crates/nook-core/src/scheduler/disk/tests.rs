mod changes;
mod told;

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Instant, UNIX_EPOCH};

use nook_test_support::{TempHome, TestRepo, wait_until_exists};
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::super::fixture::{App, DEADLINE, leaves_alone, queue_task, until, while_disk_is_away};
use super::*;
use crate::delete::remove_all;
use crate::descent::tests::make_deep;
use crate::lock::ProjectLock;
use crate::logging::logged;
use crate::scheduler::Work;
use crate::task::TaskState;
use crate::worktree::reclaim::tests::{IN_THE_WAY, once_out_is_gone};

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

#[test]
fn nothing_is_measured_for_a_project_whose_disk_is_away() {
    let app = that_builds();
    drop(app.open_store());
    leaves_alone(&app.nook, &app.project, || {
        let now = SystemTime::now();
        let due = app.scheduler.to_measure(&app.project, now, &mut || true);
        assert!(due.is_empty());
    });
}

/// The daemon measures on a thread that has no Tokio runtime and may hang.
#[tokio::test]
async fn what_measures_starts_no_task_once_a_disk_is_back() {
    let app = that_builds();
    let id = queue_task(&app.nook, &app.project);
    while_disk_is_away(&app.nook, &app.project, || {
        assert_eq!(app.scheduler.look_for_database(&app.project), None);
        let start = app.scheduler.try_start_queued_of(&app.project);
        start.unwrap_err();
    });
    let mut stuck = Stuck::new(DEADLINE);
    let measure = app
        .scheduler
        .measure_project(&app.project, [None; 2], &mut stuck);
    measure.await;
    let task = app.open_store().task(id).unwrap();
    assert_eq!(task.state, TaskState::Queued, "{}", task.reason);

    let scheduler = app.scheduler.clone();
    let tries = tokio::spawn(scheduler.start_passed_over(Duration::from_millis(10)));
    assert_eq!(app.end(id).await.state, TaskState::Passed);
    tries.abort();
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
    make_deep(&task.worktree.join("out"));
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
    // Not every way to delete the home gets that deep.
    remove_all(&task.worktree).unwrap();
}

#[test]
fn a_number_is_old_after_a_run_and_after_a_day() {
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
        is_early: false,
    };
    let early = |runs| Measure {
        is_early: true,
        ..measure(runs, false, None)
    };
    for (measure, limit) in [
        (early(2), SETTLED),
        (early(1), SHORTEST),
        (measure(2, true, Some(0)), LONGEST),
        (measure(2, true, None), PARTLY),
        (measure(2, false, Some(0)), PARTLY),
        (measure(1, true, Some(0)), SHORTEST),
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

/// The end of a run is recorded a moment before the run is over.
#[tokio::test]
async fn a_look_before_a_run_is_over_does_not_count_as_a_measure() {
    let app = that_builds();
    fs::write(app.home.path().join("go"), "").unwrap();
    let task = app.run("wait").await;
    let mut place = due(&app, Duration::ZERO).await.pop().unwrap();
    // After such a one, the next measure would wait.
    app.scheduler
        .begin_change(&app.project, task.id)
        .has_changed = true;
    fs::remove_file(app.home.path().join("go")).unwrap();
    let retry = app
        .scheduler
        .retry(app.project.clone(), task.id, None, None);
    place.task.runs = retry.await.unwrap().runs;

    measure_at(&app, &place);
    fs::write(app.home.path().join("go"), "").unwrap();
    let ended = app.end(task.id).await;

    assert_eq!(ended.runs, place.task.runs);
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
}

/// As if the disk were full, so that all output that nobody uses goes.
async fn reclaim(app: &App) {
    let reclaim = |this: &Scheduler| this.reclaim_until(|| false);
    app.scheduler.blocking(reclaim).await;
}

#[tokio::test]
async fn output_that_nook_has_removed_is_not_offered_any_longer() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    assert!(sum_of(&app).await.reclaimable_bytes >= BIG);

    reclaim(&app).await;

    assert!(!task.worktree.join("out").exists());
    assert_eq!(disk_of(&app, task.id).await, None);
    let says = sum_of(&app).await.describe();
    assert_eq!(says, "1 worktree, not measured yet");
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
    let disk = disk_of(&app, task.id).await.unwrap();
    assert_eq!(disk.reclaimable_bytes, Some(0));

    // There is nothing more to remove, so the number stays.
    reclaim(&app).await;
    assert_eq!(disk_of(&app, task.id).await, Some(disk));
}

#[tokio::test]
async fn a_number_from_while_nook_removes_output_does_not_count() {
    let app = that_builds();
    let task = app.run("build").await;
    let other = app.run("build").await;
    let places = due(&app, Duration::ZERO).await;
    let [of_other, of_task] = &places[..] else {
        panic!("both are due");
    };
    assert_eq!((of_other.task.id, of_task.task.id), (other.id, task.id));
    let begin = || {
        let mut removal = app.scheduler.begin_change(&app.project, task.id);
        removal.has_changed = true;
        removal
    };
    measure_at(&app, of_task);
    measure_at(&app, of_other);

    let removal = begin();
    assert!(!is_measured(&app, task.id));
    assert!(is_measured(&app, other.id), "nothing of that one goes");
    measure_at(&app, of_task);
    assert!(!is_measured(&app, task.id), "it is still going on");
    drop(removal);
    measure_at(&app, of_task);
    assert!(is_measured(&app, task.id));

    // It begins, or begins and ends, while this one measures.
    for ends in [false, true] {
        drop(begin());
        let mut removal = None;
        let mut measures = false;
        app.scheduler.measure_now(&app.project, of_task, &mut || {
            if !measures {
                measures = true;
                removal = (!ends).then_some(begin());
            }
            true
        });
        assert!(measures && !is_measured(&app, task.id), "{ends}");
        drop(removal);
    }
}

#[tokio::test]
async fn output_that_cannot_be_removed_keeps_its_number_and_is_not_measured_again_and_again() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let before = disk_of(&app, task.id).await;
    assert!(before.is_some());
    let removal = app.scheduler.begin_change(&app.project, task.id);
    assert_eq!(disk_of(&app, task.id).await, None, "nobody can tell yet");
    drop(removal);
    assert_eq!(disk_of(&app, task.id).await, before);

    let set = |mode| {
        let mode = fs::Permissions::from_mode(mode);
        fs::set_permissions(&task.worktree, mode).unwrap();
    };
    set(0o500);
    if fs::write(task.worktree.join("probe"), "").is_ok() {
        // Root can change everything.
        return;
    }
    reclaim(&app).await;
    set(0o700);

    assert!(task.worktree.join("out/built").exists());
    assert_eq!(disk_of(&app, task.id).await, before);
    let due = due(&app, SHORTEST).await;
    assert!(due.is_empty(), "there is nothing new to measure");
}

#[tokio::test]
async fn output_that_cannot_be_searched_is_not_said_to_stay() {
    let app = that_builds();
    let task = app.run("build").await;
    let closed = task.worktree.join("out/closed");
    fs::create_dir(&closed).unwrap();
    let set = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    if fs::read_dir(&closed).is_ok() {
        // Root can read everything.
        return;
    }
    measure_after(&app, Duration::ZERO).await;
    let disk = disk_of(&app, task.id).await.unwrap();
    assert_eq!(disk.reclaimable_bytes, None);

    set(0o700);
    assert_eq!(measure_after(&app, PARTLY).await, [task.id]);
    let disk = disk_of(&app, task.id).await.unwrap();
    assert!(disk.reclaimable_bytes >= Some(BIG), "{disk:?}");
}

/// The output has left the worktree, although nobody may delete it.
#[tokio::test]
async fn output_that_cannot_get_back_is_not_counted_and_the_task_says_where_it_is() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let before = disk_of(&app, task.id).await.unwrap();
    once_out_is_gone(&task.worktree, "src/file", IN_THE_WAY);

    reclaim(&app).await;

    let details = app.scheduler.task_details(&app.project, task.id);
    let [place] = &details.await.unwrap().kept_output[..] else {
        panic!("it was kept");
    };
    assert!(place.join("built").exists());
    assert_eq!(disk_of(&app, task.id).await, None);
    assert!(is_woken(&app).await, "there is something new to measure");
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
    let now = disk_of(&app, task.id).await.unwrap();
    // What is in the way takes some blocks too.
    assert!(now.bytes + BIG / 2 < before.bytes, "{before:?} {now:?}");
    assert!(now.reclaimable_bytes < Some(BIG / 2), "{now:?}");
}

/// What the link leads to can be on a disk that is away.
#[tokio::test]
async fn a_worktree_that_somebody_puts_elsewhere_counts_but_is_not_measured() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let elsewhere = app.home.path().join("elsewhere");
    fs::rename(&task.worktree, &elsewhere).unwrap();
    for leads_to in [elsewhere.clone(), app.home.path().join("none")] {
        symlink(&leads_to, &task.worktree).unwrap();
        assert!(due(&app, LONGEST).await.is_empty(), "{leads_to:?}");
        assert_eq!(disk_of(&app, task.id).await, None, "{leads_to:?}");
        let says = sum_of(&app).await.describe();
        assert_eq!(says, "1 worktree, not measured yet", "{leads_to:?}");
        fs::remove_file(&task.worktree).unwrap();
    }

    fs::rename(&elsewhere, &task.worktree).unwrap();
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
}

#[tokio::test]
async fn a_new_number_comes_as_soon_as_nook_has_removed_output() {
    let app = that_builds();
    let task = app.run("build").await;
    let measuring = tokio::spawn(app.scheduler.clone().measure_worktrees(DEADLINE * 60));
    until("it is measured", || is_measured(&app, task.id)).await;
    reclaim(&app).await;
    until("it is measured again", || is_measured(&app, task.id)).await;
    let disk = disk_of(&app, task.id).await.unwrap();
    assert_eq!(disk.reclaimable_bytes, Some(0));
    measuring.abort();
}

#[tokio::test]
async fn after_one_hang_the_rest_of_that_disk_waits_and_another_one_goes_on() {
    let app = that_builds();
    let task = app.run("build").await;
    let (answer, answered) = mpsc::channel::<()>();
    let mut stuck = Stuck::new(Duration::from_millis(1));
    let away = [Some(1), Some(1)];
    let hangs = move |_: &mut dyn FnMut() -> bool| answered.recv().is_ok();
    assert_eq!(stuck.run(away, "another project", hangs).await, None);

    stuck.patience = DEADLINE;
    let measure = app
        .scheduler
        .measure_project(&app.project, away, &mut stuck);
    measure.await;
    assert!(!is_measured(&app, task.id));
    let here = [Some(2), Some(1)];
    let measure = app
        .scheduler
        .measure_project(&app.project, here, &mut stuck);
    measure.await;
    assert!(is_measured(&app, task.id));
    drop(answer);
}

#[tokio::test]
async fn nobody_waits_for_a_disk_that_does_not_even_say_what_it_is() {
    let app = that_builds();
    let task = app.run("build").await;
    let repo = TestRepo::init(app.home.path().join("aaa"));
    app.home.register_project("aaa", repo.path());
    let away = app.nook.worktrees(&app.project);
    let (answer, answered) = mpsc::channel::<()>();
    let answered = Arc::new(Mutex::new(answered));
    let (asked_here, asked_away) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (here, there) = (asked_here.clone(), asked_away.clone());
    let disks_of = move |paths: &[PathBuf; 2]| {
        if paths[0] == away {
            there.fetch_add(1, Ordering::SeqCst);
            let _ = answered.lock().unwrap().recv();
        } else {
            here.fetch_add(1, Ordering::SeqCst);
        }
        disks_of(paths)
    };
    let often = Duration::from_millis(1);
    let measuring = tokio::spawn(app.scheduler.clone().measure_on(often, SETTLED, disks_of));
    let asked = |of: &AtomicUsize| of.load(Ordering::SeqCst);
    until("the other one goes on", || asked(&asked_here) > 2).await;
    assert_eq!(asked(&asked_away), 1, "one thread waits for it");
    assert!(!is_measured(&app, task.id));

    answer.send(()).unwrap();
    until("it is measured", || is_measured(&app, task.id)).await;
    until("it is asked again", || asked(&asked_away) > 1).await;
    drop(answer);
    measuring.abort();
}

#[tokio::test]
async fn a_project_that_is_added_again_does_not_wait_for_the_disk_it_was_on() {
    let app = that_builds();
    let [away, here] = ["away", "here"].map(|name| {
        let repo = TestRepo::init(app.home.path().join(name));
        repo.path().join(".git").canonicalize().unwrap()
    });
    app.home.register_project("aaa", away.parent().unwrap());
    let (answer, answered) = mpsc::channel::<()>();
    let answered = Arc::new(Mutex::new(answered));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (asks, on_it) = (asked.clone(), away.clone());
    let disks_of = move |paths: &[PathBuf; 2]| {
        asks.lock().unwrap().push(paths[1].clone());
        if paths[1] == on_it {
            let _ = answered.lock().unwrap().recv();
        }
        disks_of(paths)
    };
    let often = Duration::from_millis(1);
    let measuring = tokio::spawn(app.scheduler.clone().measure_on(often, SETTLED, disks_of));
    let is_asked = |of: &PathBuf| asked.lock().unwrap().contains(of);
    until("it is asked about the first one", || is_asked(&away)).await;

    let registry = app.home.nook_dir().join("projects.toml");
    let text = fs::read_to_string(&registry).unwrap();
    let [from, to] = [&away, &here].map(|path| path.to_str().unwrap());
    assert!(text.contains(from));
    fs::write(&registry, text.replace(from, to)).unwrap();

    until("it is asked about the second one", || is_asked(&here)).await;
    drop(answer);
    measuring.abort();
}

#[test]
fn what_is_not_there_yet_is_on_the_disk_of_what_is() {
    let home = TempHome::new();
    let disk = |path: &Path| Some(fs::metadata(path).unwrap().dev());
    let devices = Path::new("/dev");
    let paths = [home.path().join("none/deeper"), devices.to_owned()];
    let found = disks_of(&paths);
    assert_eq!(found, [disk(home.path()), disk(devices)]);
    assert_ne!(found[0], found[1]);
}

#[tokio::test]
async fn one_task_that_cannot_be_read_does_not_keep_the_sum() {
    let app = that_builds();
    let first = app.run("build").await;
    drop_task(&app, first.id).await;
    let second = app.run("build").await;
    let add = "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, 'new', '{}', 0)";
    let store = app.open_store();
    store.conn().execute(add, [first.id.get()]).unwrap();
    assert!(store.history(first.id).is_err());
    assert_eq!(measure_after(&app, Duration::ZERO).await, [second.id]);
    assert_eq!(sum_of(&app).await.incomplete, 0);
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
    symlink(app.home.path().join("none"), worktrees).unwrap();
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

/// Writes a file with a hole. It looks like one that ZFS has not given its blocks yet.
fn write_hole(worktree: &Path) {
    let file = fs::File::create(worktree.join("hole")).unwrap();
    file.set_len(1 << 30).unwrap();
}

#[tokio::test]
async fn a_number_from_before_the_files_have_their_blocks_is_not_complete_and_soon_measured_again()
{
    let app = that_builds();
    let other = app.run("build").await;
    let another = app.run("build").await;
    let task = app.run("build").await;
    write_hole(&another.worktree);
    write_hole(&task.worktree);
    let project = &app.project;
    let measure = async || {
        let mut stuck = Stuck::new(DEADLINE);
        let measured = app
            .scheduler
            .measure_project(project, [None; 2], &mut stuck);
        measured.await
    };
    // The last one that is measured is the first task, whose number is not early.
    assert!(measure().await);
    assert!(is_measured(&app, other.id));
    let disk = disk_of(&app, task.id).await.unwrap();
    assert!(!disk.is_complete && disk.bytes >= BIG, "{disk:?}");
    assert_eq!(sum_of(&app).await.incomplete, 2);
    assert!(!measure().await, "there is no new number");

    assert!(due(&app, SETTLED / 2).await.is_empty());
    let mut places = due(&app, SETTLED).await;
    let ids: Vec<_> = places.iter().map(|place| place.task.id).collect();
    assert_eq!(ids, [task.id, another.id]);
    let place = places.remove(0);
    fs::remove_file(another.worktree.join("hole")).unwrap();
    measure_at(&app, &places[0]);
    // It is still written. The second look does not have another one so soon.
    let again = || {
        let measured = app.scheduler.measure_now(project, &place, &mut || true);
        let last = disk_of(&app, task.id);
        async move { (measured, last.await.unwrap().is_complete) }
    };
    assert_eq!(again().await, (false, false));
    assert!(due(&app, SETTLED).await.is_empty());
    assert_eq!(due(&app, PARTLY).await.len(), 1);
    assert_eq!(again().await, (true, false), "an hour later");

    fs::remove_file(task.worktree.join("hole")).unwrap();
    assert_eq!(again().await, (false, true));
}

/// Whatever the runs before had, the files of a new one can lack their blocks again.
#[tokio::test]
async fn each_run_has_a_second_look() {
    let app = that_builds();
    let task = app.run("build").await;
    write_hole(&task.worktree);
    let mut place = due(&app, Duration::ZERO).await.pop().unwrap();
    let mut measure = |runs| {
        place.task.runs = runs;
        app.scheduler
            .measure_now(&app.project, &place, &mut || true)
    };
    assert_eq!([1, 2, 2].map(&mut measure), [true, true, false]);
}

#[tokio::test]
async fn nook_looks_again_by_itself_once_the_files_have_their_blocks() {
    let app = that_builds();
    let task = app.run("build").await;
    write_hole(&task.worktree);
    let looks = Arc::new(AtomicUsize::new(0));
    let looked = looks.clone();
    let disks_of = move |paths: &[PathBuf; 2]| {
        looked.fetch_add(1, Ordering::SeqCst);
        disks_of(paths)
    };
    let (interval, settled) = (DEADLINE * 60, Duration::from_millis(1));
    let measuring = app.scheduler.clone();
    let measuring = tokio::spawn(measuring.measure_on(interval, settled, disks_of));
    until("it looks again", || looks.load(Ordering::SeqCst) > 1).await;
    assert!(is_measured(&app, task.id));
    measuring.abort();
}

fn is_measured(app: &App, id: TaskId) -> bool {
    let key = (app.project.clone(), id);
    let measures = app.scheduler.0.measures.borrow();
    measures.changed(&key).is_some() && measures.last.contains_key(&key)
}

/// Whether the one that measures was told since the last time that Nook has changed a worktree.
async fn is_woken(app: &App) -> bool {
    let woken = app.scheduler.0.changed_by_nook.notified();
    timeout(Duration::ZERO, woken).await.is_ok()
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
    let forget = || { &app.scheduler.0.measures }.send_modify(|measures| measures.last.clear());
    forget();
    let often = Duration::from_millis(1);
    measuring.spawn(app.scheduler.clone().measure_worktrees(often));
    until("it is measured again", || is_measured(task.id)).await;
    forget();
    until("no run has ended since", || is_measured(task.id)).await;
}

/// The path of a worktree can be that of an earlier one of the same task, and what was there can go
/// by hand.
#[test]
fn a_number_is_only_for_the_worktree_that_was_measured_and_while_it_is_there() {
    let key: Key = ("app".parse().unwrap(), TaskId::new(1).unwrap());
    let which = Which {
        made: 2,
        is_closed: false,
    };
    let earlier = Which { made: 1, ..which };
    let measure = Measure {
        which,
        identity: (7, None),
        runs: 1,
        disk: DiskUse {
            bytes: BIG,
            is_complete: true,
            reclaimable_bytes: Some(0),
            measured_at: UNIX_EPOCH,
        },
        is_early: false,
        shared: Arc::default(),
    };
    for (seen, is_there, asked, has_one) in [
        (which, true, which, true),
        (which, false, which, false),
        (earlier, true, earlier, false),
        (earlier, true, which, true),
        (which, false, earlier, false),
    ] {
        let mut measures = Measures::default();
        measures.last.insert(key.clone(), measure.clone());
        measures.there.insert(key.clone(), (seen, is_there));
        let last = measures.last(&key, asked);
        assert_eq!(last.is_some(), has_one, "{seen:?} {is_there} {asked:?}");
    }
}
