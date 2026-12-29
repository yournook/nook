use std::fs;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use nook_test_support::{TempHome, run_until_stopped};
use rustix::process::{Pid, test_kill_process};

use super::*;
use crate::event::ProcessGroupStarted;
use crate::lead::record::Talk;
use crate::left::group;
use crate::recovery::event::Leader;
use crate::recovery::{boot_id, recover};

/// A process that leads its own group, until the end of the test.
struct Runs(Child);

impl Runs {
    fn new() -> Self {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        command.process_group(0).stdin(Stdio::null());
        Self(crate::spawn::spawn_blocking(&mut command).unwrap())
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

/// Records that the program of the lead of `project` ran in the group that `leader` leads.
fn ran(nook: &NookDir, project: &str, leader: Leader, boot: &str, transcript: Option<&str>) {
    let talk = Talk {
        transcript: transcript.map(Into::into),
        process: Some(ProcessGroupStarted::new(leader, boot.to_owned(), None)),
        ..Talk::new(1)
    };
    let mut record = Record::default();
    (record.last, record.talk) = (1, Some(talk));
    record.write(&nook.lead_record(&lead(project))).unwrap();
}

fn lead(project: &str) -> LeadKey {
    LeadKey::Project(project.parse().unwrap())
}

/// Codex runs only the hooks that the person trusts, and that can be all but the one for messages.
#[tokio::test]
async fn a_hook_that_may_not_tell_of_messages_can_have_missed_one() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let leader = Leader {
        pgid: 7,
        started: None,
        mark: None,
    };
    ran(&nook, "app", leader, "b007", Some("/a.jsonl"));
    let file = nook.lead_record(&lead("app"));
    let mut record = Record::read(&file).unwrap();
    record.talk.as_mut().unwrap().may_miss = true;
    record.write(&file).unwrap();
    recover(&nook).await.unwrap();
    assert!(Record::read(&file).unwrap().talk.unwrap().has_message);
}

/// The projects are not registered, as after they were removed and before the daemon could end that.
#[tokio::test]
async fn only_what_is_the_program_for_sure_is_stopped() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let boot = boot_id().unwrap();
    let mut processes = [(); 4].map(|()| Runs::new());
    let ids = [0, 1, 2, 3].map(|number: usize| processes[number].0.id());
    let started = group::started(ids[0]).await;
    assert!(started.is_some());
    let leader = |number: usize, started: Option<String>| Leader {
        pgid: ids[number],
        started,
        mark: None,
    };
    ran(&nook, "own", leader(0, started), &boot, Some("/a.jsonl"));
    // It got the ID of a program that is gone.
    let earlier = Some("earlier".to_owned());
    ran(&nook, "another", leader(1, earlier), &boot, None);
    ran(&nook, "unknown", leader(2, None), &boot, None);
    ran(&nook, "of-earlier-boot", leader(3, None), "b007", None);
    let broken = nook.lead_record(&lead("broken"));
    fs::create_dir_all(broken.parent().unwrap()).unwrap();
    fs::write(&broken, "{").unwrap();
    fs::write(nook.leads_of("project").join("No project"), "").unwrap();

    recover(&nook).await.unwrap();

    let pid = Pid::from_raw(ids[0].cast_signed()).unwrap();
    // This process is its parent, so it has to ask for the end.
    processes[0].0.wait().unwrap();
    assert!(test_kill_process(pid).is_err());
    assert!(processes[1..].iter_mut().all(Runs::is_there));
    let ended = "The daemon of Nook ended unexpectedly, and the program of the lead with it.";
    let may_run = "The daemon of Nook ended unexpectedly while the program of the lead ran.";
    for (project, says, has_message) in [
        // Its hook has said nothing of a message.
        ("own", ended, false),
        // Its hook has said nothing at all.
        ("another", ended, true),
        ("unknown", may_run, true),
        ("of-earlier-boot", ended, true),
    ] {
        let mut record = Record::read(&nook.lead_record(&lead(project))).unwrap();
        assert_eq!(record.said, [says], "{project}");
        // A person is told by a talk.
        record.said.clear();
        record.write(&nook.lead_record(&lead(project))).unwrap();
        let talk = record.talk.unwrap();
        assert_eq!(talk.has_message, has_message, "{project}");
        // Nobody has looked at the copy yet.
        assert!(talk.process.is_some(), "{project}");
    }
    assert_eq!(fs::read_to_string(&broken).unwrap(), "{");

    // The program stays recorded, but its end is no news for the next daemon.
    recover(&nook).await.unwrap();
    let said = |project: &str| {
        Record::read(&nook.lead_record(&lead(project)))
            .unwrap()
            .said
    };
    for project in ["own", "another", "unknown", "of-earlier-boot"] {
        assert_eq!(said(project), Vec::<String>::new(), "{project}");
    }
}
