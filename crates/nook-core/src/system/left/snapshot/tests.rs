use nook_protocol::event::LeftProcess;

use super::*;
use crate::records::task::TaskId;
use crate::system::task_dir::Whose;

fn process(pid: u32) -> LeftProcess {
    LeftProcess {
        pid,
        command: "server".to_owned(),
        started: Some("then".to_owned()),
    }
}

#[test]
fn an_owner_has_only_its_own_processes() {
    let snapshot = Snapshot {
        running: vec![Running {
            process: process(4242),
            environment: String::new(),
        }],
        dirs: HashMap::new(),
    };
    for (pid, is_its_own) in [(4242, true), (4243, false)] {
        let dir = Path::new("/w");
        let owner = Owner::new(
            Whose::Task(TaskId::new(1).unwrap()),
            dir,
            dir,
            vec![process(pid)],
        );
        assert_eq!(snapshot.has_any_of(&owner), is_its_own, "{pid}");
    }
}

#[test]
fn only_the_environment_of_a_task_is_kept() {
    let of_a_task = "HOME=/h NOOK_TASK_ID=7";
    let mut running = [of_a_task, "HOME=/h"].map(|environment| Running {
        process: process(4242),
        environment: environment.to_owned(),
    });

    forget_environments_of_no_task(&mut running);

    assert_eq!(running.map(|it| it.environment), [of_a_task, ""]);
}
