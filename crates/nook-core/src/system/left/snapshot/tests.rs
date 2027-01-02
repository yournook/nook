use nook_protocol::event::LeftProcess;

use super::*;
use crate::records::task::TaskId;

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
        let owner = Owner::new(TaskId::new(1), dir, dir, vec![process(pid)]);
        assert_eq!(snapshot.has_any_of(&owner), is_its_own, "{pid}");
    }
}

#[test]
fn only_the_environment_of_a_task_is_kept() {
    let of = |environment: &str| Running {
        process: process(4242),
        environment: environment.to_owned(),
    };
    let task = "HOME=/h\0NOOK_TASK_ID=1\0";
    let mut running = [of(task), of("HOME=/h\0")];
    forget_environments_of_no_task(&mut running);
    assert_eq!(running.map(|it| it.environment), [task, ""]);
}
