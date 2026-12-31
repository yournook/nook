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
