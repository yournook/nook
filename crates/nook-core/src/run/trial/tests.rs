use std::os::unix::fs::PermissionsExt as _;

use nook_protocol::event::ProcessesLeft;
use nook_test_support::{TempHome, TestRepo};

use super::*;

fn plan_in(home: &TempHome) -> (NookDir, Plan) {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write_nook_toml("[[gate]]\nname = \"test\"\ncommand = \"true\"\n");
    repo.commit("a commit");
    home.register_project("app", repo.path());
    let nook = NookDir::new(home.nook_dir());
    let plan = Plan::read(&nook, repo.path()).unwrap();
    (nook, plan)
}

/// A server of an earlier trial can still use its directory.
#[test]
fn each_trial_gets_an_empty_directory_and_those_of_earlier_ones_stay() {
    let home = TempHome::new();
    let (nook, plan) = plan_in(&home);
    let of_all = nook.trial_tmp(&plan.project.name);
    for number in ["1", "2", "3"] {
        let (_, _, temporary) = prepare(&nook, &plan).unwrap();

        assert_eq!(temporary, of_all.join(number));
        assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
        let mode = fs::metadata(&temporary).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        fs::write(temporary.join("file"), number).unwrap();
        // As if a file in it could not be deleted.
        let stuck = home.path().join("stuck");
        fs::create_dir(&stuck).unwrap();
        let project = &plan.project.name;
        crate::system::task_dir::take_in(&nook, project, Whose::Trial, &stuck).unwrap();
        assert!(of_all.join(format!(".nook-left-{number}")).exists());
    }
    for number in ["1", "2", "3"] {
        let file = of_all.join(number).join("file");
        assert_eq!(fs::read_to_string(file).unwrap(), number);
    }
}

/// Removing the worktree is what makes room on a full disk.
#[test]
fn a_trial_whose_processes_cannot_be_written_down_loses_its_worktree_but_not_their_names() {
    let home = TempHome::new();
    let (nook, plan) = plan_in(&home);
    let (mut store, task, _) = prepare(&nook, &plan).unwrap();
    let server = LeftProcess {
        pid: 4321,
        command: "server".to_owned(),
        started: Some("today".to_owned()),
    };
    let left = ProcessesLeft {
        step: "check-1".to_owned(),
        processes: vec![server.clone()],
    };
    store.record_processes_left(task.id, left).unwrap();
    drop(store);
    // No file can be written here, as on a full disk.
    let names = nook.trial_left(&plan.project.name);
    fs::create_dir_all(&names).unwrap();
    assert!(task.worktree.exists());

    discard(&nook, &plan.project).unwrap_err();
    assert!(!task.worktree.exists());

    fs::remove_dir(&names).unwrap();
    discard(&nook, &plan.project).unwrap();
    assert!(!nook.trial(&plan.project.name).root().exists());
    let kept: serde_json::Value = serde_json::from_slice(&fs::read(&names).unwrap()).unwrap();
    assert_eq!(kept, serde_json::json!({ "processes": [server] }));
}
