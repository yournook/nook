//! Tests of the number of a worktree that Nook changes without a run of the task.

use super::*;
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

    assert!(!close(&app, task.id, false).await);

    assert!(!app.home.path().join("begun").exists());
    assert_eq!(disk_of(&app, task.id).await, before);
    assert!(!is_woken(&app).await);
    assert!(due(&app, SHORTEST).await.is_empty());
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
    assert!(!is_woken(&app).await);
}
