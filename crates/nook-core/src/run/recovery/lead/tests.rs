use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, Stdio};

use nook_protocol::event::ProcessGroupStarted;
use nook_protocol::lead::LeadOf;
use nook_test_support::{TempHome, TestRepo, run_until_stopped};

use crate::repository::project::group;
use crate::run::lead::Record;
use crate::run::recovery::event::Leader;
use crate::run::recovery::{recover, recover_without_an_answer};
use crate::system::boot::boot_id;
use crate::system::left;
use crate::system::paths::NookDir;

pub(crate) struct Runs(Child);

impl Runs {
    pub(crate) fn new() -> Self {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        command.process_group(0).stdin(Stdio::null());
        Self(crate::system::spawn::spawn_blocking(&mut command).unwrap())
    }

    pub(crate) fn id(&self) -> u32 {
        self.0.id()
    }

    pub(crate) fn until_ended(&mut self) {
        self.0.wait().unwrap();
    }

    pub(crate) fn is_there(&mut self) -> bool {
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
    let ids = [0, 1, 2, 3].map(|number: usize| processes[number].id());
    let started = left::group::started(ids[0]).await;
    assert!(started.is_some());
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
            .write(&nook.lead_record(&LeadOf::Project(name.parse().unwrap())))
            .unwrap();
    }

    recover(&nook).await.unwrap();

    processes[0].until_ended();
    assert!(processes[1..].iter_mut().all(Runs::is_there));
    let own = Record::read(&nook.lead_record(&LeadOf::Project("own".parse().unwrap())));
    assert!(own.unwrap().unwrap().conversation().is_some());
}

#[tokio::test]
async fn what_nobody_could_say_anything_of_at_the_start_is_looked_at_again() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let repo = TestRepo::init(home.path().join("repo"));
    home.register_project("app", repo.path());
    let projects = ["app".parse().unwrap()];
    let made = group::add(&nook, "shop".parse().unwrap(), &projects, &mut |_| Ok(()));
    let group = LeadOf::Group(made.unwrap().0.id);
    let project = LeadOf::Project(projects[0].clone());
    let mut processes = [(); 2].map(|()| Runs::new());
    for (of, process) in [&project, &group].into_iter().zip(&processes) {
        let pgid = process.id();
        let started = left::group::started(pgid).await;
        assert!(started.is_some());
        let leader = Leader {
            pgid,
            started,
            mark: None,
        };
        let record = Record {
            process: Some(ProcessGroupStarted::new(leader, boot_id().unwrap())),
            ..Record::default()
        };
        record.write(&nook.lead_record(of)).unwrap();
    }

    let unsaid = recover_without_an_answer(&nook).await.unsaid;
    assert!(processes.iter_mut().all(Runs::is_there));

    unsaid.look_again(|_, _| false, |_| ()).await;
    for process in &mut processes {
        process.until_ended();
    }
}

/// As after a kill of the daemon between the two steps.
#[tokio::test]
async fn the_lead_of_a_group_that_is_gone_is_stopped_and_forgotten() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let repo = TestRepo::init(home.path().join("repo"));
    home.register_project("app", repo.path());
    let projects = ["app".parse().unwrap()];
    let made = group::add(&nook, "shop".parse().unwrap(), &projects, &mut |_| Ok(()));
    let there = LeadOf::Group(made.unwrap().0.id);
    let [gone, unproven] = ["group-gone", "group-unproven"];
    let [gone, unproven] = [gone, unproven].map(|id| LeadOf::Group(id.parse().unwrap()));
    let mut processes = [(); 3].map(|()| Runs::new());
    for (of, process) in [&there, &gone, &unproven].into_iter().zip(&processes) {
        let pgid = process.id();
        let started = left::group::started(pgid).await;
        let leader = Leader {
            pgid,
            started: started.filter(|_| *of != unproven),
            mark: None,
        };
        let record = Record {
            process: Some(ProcessGroupStarted::new(leader, boot_id().unwrap())),
            ..Record::default()
        };
        record.write(&nook.lead_record(of)).unwrap();
    }

    recover(&nook).await.unwrap();

    processes[0].until_ended();
    processes[1].until_ended();
    assert!(nook.lead(&there).exists());
    assert!(!nook.lead(&gone).exists());
    assert!(processes[2].is_there());
    assert!(nook.lead(&unproven).exists(), "the next start tries again");
}
