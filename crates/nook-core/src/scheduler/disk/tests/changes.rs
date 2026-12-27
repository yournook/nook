//! Tests of the number of a worktree that Nook changes without a run of the task.

use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::worktree::Teardown;
use crate::worktree::reclaim::tests::git_fails_once_out_is_gone;

/// What a teardown does after which Git cannot read the worktree any more, so that Nook does not
/// remove it. It also removes the output, as `cargo clean` does.
const REFUSED: &str = "rm -rf out && echo x > \"$(git rev-parse --absolute-git-dir)/HEAD\"";

/// [`that_builds`] with this `teardown`, in which `HOME` is the home directory.
fn that_tears_down(teardown: &str) -> App {
    let app = that_builds();
    let teardown = teardown.replace("HOME", app.home.path().to_str().unwrap());
    let settings = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    let settings = format!("{settings}teardown = '''{teardown}'''\n");
    app.repo.write_nook_toml(&settings);
    app.repo.commit("add a teardown");
    app
}

/// Closes a task in one of the ways that a person has. Returns whether Nook did it.
async fn close(app: &App, id: TaskId, drops: bool) -> bool {
    let project = app.project.clone();
    if drops {
        app.scheduler.drop_task(project, id, None).await.is_ok()
    } else {
        app.scheduler.clean(project, id).await.is_ok()
    }
}

/// The file that [`REFUSED`] breaks, with what it had.
fn head_of(task: &Task) -> (PathBuf, Vec<u8>) {
    let git_dir = nook_test_support::git(&task.worktree, &["rev-parse", "--absolute-git-dir"]);
    let head = Path::new(git_dir.trim()).join("HEAD");
    let has = fs::read(&head).unwrap();
    (head, has)
}

#[tokio::test]
async fn a_worktree_is_not_measured_and_has_no_number_while_its_task_closes() {
    let go = wait_until_exists("\"HOME/may-end\"");
    let app = that_tears_down(&format!("touch HOME/begun; {go}"));
    for drops in [true, false] {
        let task = app.run("build").await;
        let place = due(&app, Duration::ZERO).await.pop().unwrap();
        measure_at(&app, &place);
        assert!(is_measured(&app, task.id));

        let look = async {
            let begun = app.home.path().join("begun");
            until("the teardown runs", || begun.exists()).await;
            assert_eq!(disk_of(&app, task.id).await, None);
            assert_eq!(sum_of(&app).await.reclaimable_bytes, 0);
            measure_at(&app, &place);
            assert!(!is_measured(&app, task.id));
            fs::remove_file(begun).unwrap();
            fs::write(app.home.path().join("may-end"), "").unwrap();
        };
        let (closed, ()) = tokio::join!(close(&app, task.id, drops), look);

        assert!(closed);
        assert_eq!(sum_of(&app).await, ProjectDiskUse::default());
        fs::remove_file(app.home.path().join("may-end")).unwrap();
    }
}

#[tokio::test]
async fn a_worktree_that_stays_after_the_teardown_is_measured_again() {
    for drops in [true, false] {
        let app = that_tears_down(REFUSED);
        let task = app.run("build").await;
        measure_after(&app, Duration::ZERO).await;
        let before = disk_of(&app, task.id).await.unwrap();
        assert!(before.reclaimable_bytes >= Some(BIG), "{before:?}");
        let (head, has) = head_of(&task);
        assert!(!is_woken(&app).await);

        assert!(!close(&app, task.id, drops).await);

        assert!(task.worktree.exists());
        assert_eq!(disk_of(&app, task.id).await, None);
        assert!(is_woken(&app).await);
        fs::write(&head, &has).unwrap();
        assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
        let disk = disk_of(&app, task.id).await.unwrap();
        assert_eq!(disk.reclaimable_bytes, Some(0));

        // A merged task that cannot be closed is tried again every minute.
        assert!(!close(&app, task.id, drops).await);
        fs::write(&head, &has).unwrap();
        assert_eq!(disk_of(&app, task.id).await, None);
        assert!(due(&app, SHORTEST / 2).await.is_empty());
        assert_eq!(measure_after(&app, SHORTEST).await, [task.id]);
    }
}

/// Nothing has changed, so there is nothing to find out.
#[tokio::test]
async fn a_close_that_is_refused_before_the_teardown_keeps_the_number() {
    let app = that_tears_down("touch HOME/begun");
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let before = disk_of(&app, task.id).await;
    assert!(before.is_some());
    fs::write(task.worktree.join("mine"), "x").unwrap();

    let revision = || app.scheduler.0.measures.borrow().revision(&app.project);
    let told = revision();
    let is_refused = async |drops| {
        // Somebody else changes the repository meanwhile.
        let lock = ProjectLock::try_acquire(&app.nook.project_lock(&app.project)).unwrap();
        let closes = || !app.scheduler.running().as_ref().unwrap().closing.is_empty();
        let meanwhile = async {
            until("it waits for the lock", closes).await;
            assert_eq!(disk_of(&app, task.id).await, before);
            drop(lock.expect("nobody has it"));
        };
        let (is_closed, ()) = tokio::join!(close(&app, task.id, drops), meanwhile);
        assert!(!is_closed);
        assert!(!app.home.path().join("begun").exists());
        assert_eq!(disk_of(&app, task.id).await, before);
        // A merged task that cannot be closed is tried again every minute.
        assert_eq!(revision(), told, "nobody hears of it");
        assert!(!is_woken(&app).await);
        assert!(due(&app, SHORTEST).await.is_empty());
    };
    is_refused(false).await;

    // This is seen last, right before the teardown.
    fs::remove_file(task.worktree.join("mine")).unwrap();
    let worktree = task.worktree.to_str().unwrap();
    app.repo.git(&["worktree", "lock", worktree]);
    for drops in [true, false] {
        is_refused(drops).await;
    }
}

/// Such as on a full disk, where Nook removes the output soon after each run.
#[tokio::test]
async fn output_that_goes_after_each_run_is_measured_each_time_at_once() {
    let app = that_builds();
    let settings = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
    let fails = settings.replace("> out/built", "> out/built && false");
    app.repo.write_nook_toml(&fails);
    app.repo.commit("let the gate fail");
    let task = app.run("build").await;
    assert_eq!(task.state, TaskState::Failed, "{}", task.reason);
    measure_after(&app, Duration::ZERO).await;
    for runs_again in [true, false] {
        assert!(task.worktree.join("out/built").exists());
        reclaim(&app).await;
        assert!(!task.worktree.join("out").exists());
        assert_eq!(disk_of(&app, task.id).await, None);
        assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
        let disk = disk_of(&app, task.id).await.unwrap();
        assert_eq!(disk.reclaimable_bytes, Some(0));
        if runs_again {
            let project = app.project.clone();
            let recheck = app.scheduler.recheck(project, task.id, Vec::new());
            recheck.await.unwrap();
            app.end(task.id).await;
            // This number takes the place of an old one, and not of one that went.
            assert_eq!(measure_after(&app, SHORTEST).await, [task.id]);
        }
    }
}

/// Tries to close task `id`, and gives up before or after its teardown `begins`.
fn close_in_vain(app: &App, id: TaskId, begins: bool) {
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    let close = |teardown: Teardown<'_>| {
        if begins {
            (teardown.begins)();
        }
    };
    app.scheduler.closing(&app.project, id, &loaded, close);
}

/// If the teardown has begun, nobody knows how far it got.
#[tokio::test]
async fn a_close_that_panics_leaves_no_number_once_its_teardown_has_begun() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    for begins in [false, true] {
        let close = |teardown: Teardown<'_>| {
            if begins {
                (teardown.begins)();
            }
            panic!("in a test")
        };
        let close = || {
            app.scheduler
                .closing::<()>(&app.project, task.id, &loaded, close);
        };
        catch_unwind(AssertUnwindSafe(close)).unwrap_err();

        assert_eq!(disk_of(&app, task.id).await.is_none(), begins);
        assert_eq!(is_woken(&app).await, begins);
    }
    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
}

/// A large worktree takes longer than the minute until the next try to close its task.
#[tokio::test]
async fn a_measure_goes_on_while_a_close_is_refused_before_the_teardown() {
    let app = that_builds();
    let task = app.run("build").await;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    let mut tries = 0;
    app.scheduler.measure_now(&app.project, &place, &mut || {
        tries += 1;
        close_in_vain(&app, task.id, false);
        true
    });
    assert!(tries > 0 && is_measured(&app, task.id));
}

/// Its number would not count, and the next try to close the task ends the next measure too.
#[tokio::test]
async fn a_measure_ends_at_once_when_a_teardown_begins_and_the_next_one_waits() {
    let app = that_builds();
    let task = app.run("build").await;
    for file in 0..3000 {
        fs::write(task.worktree.join(format!("out/{file}")), "x").unwrap();
    }
    measure_after(&app, Duration::ZERO).await;
    close_in_vain(&app, task.id, true);
    let place = due(&app, Duration::ZERO).await.pop().unwrap();

    let mut asked = 0;
    app.scheduler.measure_now(&app.project, &place, &mut || {
        asked += 1;
        if asked == 1 {
            close_in_vain(&app, task.id, true);
        }
        true
    });

    assert_eq!(asked, 1, "it goes on");
    assert!(!is_measured(&app, task.id));
    assert!(is_woken(&app).await);
    assert!(due(&app, Duration::ZERO).await.is_empty());
    close_in_vain(&app, task.id, true);
    assert!(due(&app, SHORTEST / 2).await.is_empty());
    assert_eq!(measure_after(&app, SHORTEST).await, [task.id]);
    assert!(is_measured(&app, task.id));
}

/// Such as when Nook cannot move output away and puts it back.
#[tokio::test]
async fn a_measure_that_a_change_of_nothing_ended_is_made_again_at_once() {
    let app = that_builds();
    let task = app.run("build").await;
    // Only after such a one does the next measure wait.
    app.scheduler
        .begin_change(&app.project, task.id)
        .has_changed = true;
    let place = due(&app, Duration::ZERO).await.pop().unwrap();
    app.scheduler.measure_now(&app.project, &place, &mut || {
        drop(app.scheduler.begin_change(&app.project, task.id));
        true
    });
    assert!(!is_measured(&app, task.id));

    assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
    assert!(is_measured(&app, task.id));
}

#[tokio::test]
async fn a_worktree_is_not_due_while_nook_changes_it_and_the_end_of_that_wakes_the_look() {
    let app = that_builds();
    let task = app.run("build").await;
    let ids = async |after| -> Vec<_> {
        let due = due(&app, after).await;
        due.iter().map(|place| place.task.id).collect()
    };
    for is_known in [false, true] {
        let change = app.scheduler.begin_change(&app.project, task.id);
        assert_eq!(ids(LONGEST).await, []);
        assert!(!is_woken(&app).await);
        drop(change);
        assert!(is_woken(&app).await);
        // Nothing has changed, so a number from before is still right.
        let expected = if is_known { vec![] } else { vec![task.id] };
        assert_eq!(measure_after(&app, Duration::ZERO).await, expected);
        assert!(is_measured(&app, task.id));
    }
}

/// Nook can only remove what is new there, which is small.
#[tokio::test]
async fn output_that_got_back_under_another_name_is_measured_again_also_if_git_failed() {
    let in_its_place = "mkdir -p out/new";
    for git_fails in [false, true] {
        let app = that_builds();
        let task = app.run("build").await;
        measure_after(&app, Duration::ZERO).await;
        if git_fails {
            git_fails_once_out_is_gone(&task.worktree, "src/file", in_its_place);
        } else {
            let sees = format!("{in_its_place}; echo > not-ignored");
            once_out_is_gone(&task.worktree, "src/file", &sees);
        }

        let project = app.project.clone();
        let remove = move |this: &Scheduler| logged(|| this.reclaim(&project, task.id));
        let (removed, log) = app.scheduler.blocking(remove).await;

        assert_eq!(removed.is_err(), git_fails, "{removed:?}");
        assert!(log.contains("so it is in ./out.nook-kept now"), "{log}");
        assert!(task.worktree.join("out.nook-kept/built").exists());
        assert_eq!(disk_of(&app, task.id).await, None);
        assert!(is_woken(&app).await);
        assert_eq!(measure_after(&app, Duration::ZERO).await, [task.id]);
        let disk = disk_of(&app, task.id).await.unwrap();
        assert!(disk.bytes >= BIG, "{disk:?}");
        assert!(disk.reclaimable_bytes < Some(BIG), "{disk:?}");
    }
}

/// The first one is gone, whatever becomes of the second one.
#[tokio::test]
async fn one_output_that_is_gone_is_enough_to_measure_again() {
    for gets_back in [true, false] {
        let app = that_builds();
        let settings = fs::read_to_string(app.repo.path().join("nook.toml")).unwrap();
        let two = settings.replace("\"./out\"", "\"./out\", \"deps\"");
        app.repo.write_nook_toml(&two);
        app.repo.write(".gitignore", "out/\ndeps/\n");
        app.repo.commit("remove two directories");
        let task = app.run("build").await;
        fs::create_dir(task.worktree.join("deps")).unwrap();
        fs::write(task.worktree.join("deps/file"), "x").unwrap();
        measure_after(&app, Duration::ZERO).await;
        assert!(disk_of(&app, task.id).await.is_some());
        if gets_back {
            let sees = "test -d deps || echo > not-ignored";
            once_out_is_gone(&task.worktree, "src/file", sees);
        }

        reclaim(&app).await;

        assert!(!task.worktree.join("out").exists());
        assert_eq!(task.worktree.join("deps/file").exists(), gets_back);
        assert_eq!(disk_of(&app, task.id).await, None);
        assert!(is_woken(&app).await);
    }
}

#[tokio::test]
async fn output_that_got_back_to_its_place_keeps_its_number_also_if_git_failed() {
    let app = that_builds();
    let task = app.run("build").await;
    measure_after(&app, Duration::ZERO).await;
    let before = disk_of(&app, task.id).await;
    git_fails_once_out_is_gone(&task.worktree, "src/file", "true");

    let project = app.project.clone();
    let remove = move |this: &Scheduler| this.reclaim(&project, task.id);
    app.scheduler.blocking(remove).await.unwrap_err();

    assert!(task.worktree.join("out/built").exists());
    assert_eq!(disk_of(&app, task.id).await, before);
    assert!(due(&app, SHORTEST).await.is_empty());
}
