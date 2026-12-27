use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;

use nook_test_support::{TempHome, TestRepo, system_path};
use tokio::task::spawn_blocking;

use super::*;
use crate::logging::logged;
use crate::store::fixture::{Fixture, created};

/// Such as the shell of a person.
#[tokio::test]
async fn what_goes_on_in_the_worktree_that_goes_is_named_in_the_log() {
    spawn_blocking(empty_with_and_without_a_process)
        .await
        .unwrap();
}

fn empty_with_and_without_a_process() {
    let Fixture { nook, project, .. } = &Fixture::new();
    let home = TempHome::new();
    let mut store = EventStore::create(nook, project).unwrap();
    let mut created = created("nook/1");
    created.worktree = home.path().join("worktree");
    fs::create_dir(&created.worktree).unwrap();
    let task = store.create_task(|_| created).unwrap();
    let teardown = Teardown {
        nook,
        supervisor: &Supervisor::new(),
        project,
        config: None,
        environment: Environment::default(),
        logs: nook.task_logs(project, task.id),
        begins: &|| {},
    };
    let log = || logged(|| teardown.empty(&store, &task)).1;
    let says = "these work in the worktree that goes";
    assert!(!log().contains(says));

    let mut cat = std::process::Command::new("cat");
    cat.current_dir(&task.worktree);
    cat.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut cat = crate::spawn::spawn_blocking(&mut cat).unwrap();
    // The system may not say where a process works that is just starting.
    let mut input = cat.stdin.take().unwrap();
    input.write_all(b"x\n").unwrap();
    let mut output = BufReader::new(cat.stdout.take().unwrap());
    output.read_line(&mut String::new()).unwrap();
    let named = log();
    let goes_on = cat.try_wait().unwrap().is_none();
    drop(input);
    cat.wait().unwrap();

    let ids = format!("ids=[{}]", cat.id());
    assert!(named.contains(says) && named.contains(&ids), "{named}");
    assert!(goes_on);
}

/// The names of the processes of the task are in the store.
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
            begins: &|| {},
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
    let check = || check_removable(&git, &[PathBuf::from(".env")], &[], None);
    repo.write(".env", "TOKEN=1\n");
    check().unwrap();

    repo.write("new", "x\n");
    let error = check().unwrap_err().to_string();
    assert!(error.contains("uncommitted changes"), "{error}");
    assert!(error.contains("?? new"), "{error}");
    assert!(!error.contains(".env"), "{error}");
}
