use nook_test_support::{TempHome, TestRepo, system_path};
use tokio::task::spawn_blocking;

use super::*;
use crate::records::store::fixture::{Fixture, created};

#[tokio::test]
async fn the_temporary_files_stay_if_nobody_can_say_whether_the_task_left_a_process() {
    let remove_twice = || {
        let Fixture { nook, project, .. } = &Fixture::new();
        let mut store = EventStore::create(nook, project).unwrap();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let temporary = task_dir::create(nook, project, task.id).unwrap();
        // Git reads it for a process that the agent left, and ignores without a word that it
        // is gone.
        let of_git = nook.git_config_of_agent(project, task.id);
        fs::write(&of_git, "x").unwrap();
        let teardown = Teardown {
            nook,
            supervisor: &Supervisor::new(),
            project,
            config: None,
            environment: [("PATH", system_path())].into_iter().collect(),
            logs: nook.task_logs(project, task.id),
            is_empty: false.into(),
        };
        let rename = |from, to| {
            let sql = format!("ALTER TABLE {from} RENAME TO {to}");
            store.conn().execute_batch(&sql).unwrap();
        };

        rename("events", "gone");
        teardown.remove_rest(&store, &task);
        assert!(temporary.join(task_dir::MARK).exists() && of_git.exists());

        rename("gone", "events");
        teardown.remove_rest(&store, &task);
        assert!(!temporary.exists() && !of_git.exists());
    };
    spawn_blocking(remove_twice).await.unwrap();
}

#[test]
fn a_worktree_with_an_uncommitted_change_cannot_be_removed() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("code", "x\n");
    repo.commit("initial commit");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let prepared = [PathBuf::from(".env")];
    let check = || check_removable(&git, (&prepared, &Ignored::default()), &[], None);
    repo.write(".env", "TOKEN=1\n");
    check().unwrap();

    repo.write("new", "x\n");
    let error = check().unwrap_err().to_string();
    assert!(error.contains("uncommitted changes"), "{error}");
    assert!(error.contains("?? new"), "{error}");
    assert!(!error.contains(".env"), "{error}");
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[tokio::test]
async fn a_worktree_stays_if_nobody_can_tell_what_git_ignores() {
    let close = || {
        let Fixture { nook, project, .. } = &Fixture::new();
        let mut store = EventStore::create(nook, project).unwrap();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "x\n").commit("one");
        let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
        let git = Arc::new(git);
        fs::write(repo.path().join(".git/index"), "damaged").unwrap();
        let teardown = Teardown {
            nook,
            supervisor: &Supervisor::new(),
            project,
            config: None,
            environment: Environment::default(),
            logs: nook.task_logs(project, task.id),
            is_empty: false.into(),
        };
        let (git, teardown) = (Some(&git), Some(&teardown));

        let ended = tear_down(&mut store, repo.path(), &task, git, &[], teardown);

        let error = ended.unwrap_err().to_string();
        let why = "was not removed, because nobody can tell what Git ignores in it: ";
        assert!(error.contains(why), "{error}");
    };
    spawn_blocking(close).await.unwrap();
}
