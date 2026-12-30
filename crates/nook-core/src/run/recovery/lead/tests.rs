use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use nook_protocol::event::ProcessGroupStarted;
use nook_test_support::{TempHome, TestRepo, run_until_stopped};

use crate::run::lead::Record;
use crate::run::recovery::event::Leader;
use crate::run::recovery::recover;
use crate::system::boot::boot_id;
use crate::system::left::group;
use crate::system::paths::NookDir;

/// A process that leads its own group, until the end of the test.
struct Runs(Child);

impl Runs {
    fn new() -> Self {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        command.process_group(0).stdin(Stdio::null());
        Self(crate::system::spawn::spawn_blocking(&mut command).unwrap())
    }

    fn is_there(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn only_what_is_the_program_for_sure_is_stopped() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let repo = TestRepo::init(home.path().join("repo"));
    let boot = boot_id().unwrap();
    let mut processes = [(); 4].map(|()| Runs::new());
    let ids = [0, 1, 2, 3].map(|number: usize| processes[number].0.id());
    let started = group::started(ids[0]).await;
    assert!(started.is_some());
    // The second one got the ID of a program that is gone.
    let earlier = Some("earlier".to_owned());
    for (name, pgid, started, boot) in [
        ("own", ids[0], started, boot.as_str()),
        ("another", ids[1], earlier, &boot),
        ("unknown", ids[2], None, &boot),
        ("of-earlier-boot", ids[3], None, "b007"),
    ] {
        home.register_project(name, repo.path());
        let mark = None;
        let leader = Leader {
            pgid,
            started,
            mark,
        };
        let record = Record {
            session: Some("s".to_owned()),
            process: Some(ProcessGroupStarted::new(leader, boot.to_owned())),
            ..Record::default()
        };
        record
            .write(&nook.lead_record(&name.parse().unwrap()))
            .unwrap();
    }

    recover(&nook).await.unwrap();

    // This process is its parent, so it has to ask for the end.
    processes[0].0.wait().unwrap();
    assert!(processes[1..].iter_mut().all(Runs::is_there));
    // The next talk goes on in the conversation.
    let own = Record::read(&nook.lead_record(&"own".parse().unwrap()));
    assert!(own.unwrap().unwrap().conversation().is_some());
}
