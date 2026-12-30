//! Tests of what a person is told if the Git of the machine is too old for Nook.

mod common;

use std::fs;
use std::process::{Command, Output};

use common::{StopDaemon, fail, pid_in_lock, project, repo, succeed};
use nook_client::Attempt;
use nook_core::records::store::EventStore;
use nook_core::service::protocol::Request;
use nook_core::system::paths::NookDir;
use nook_test_support::{TempHome, TestRepo, write_executable};

const TOO_OLD: &str = "Git 2.42.4 is too old for Nook, which needs 2.43 or later; install a newer \
                       one, and if `git --version` shows that already, run `nook daemon stop` once \
                       no task is active, because the daemon keeps the PATH that it started with";

/// A machine whose Git calls itself 2.42.4 until [`Machine::update_git`].
struct Machine {
    home: TempHome,
    repo: TestRepo,
}

impl Machine {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = repo(&home, "repo");
        repo.set_user();
        let bin = home.path().join("bin");
        fs::create_dir(&bin).expect("the directory should be created");
        let git = "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\n\
                   case \" $* \" in *\" version \"*) [ -e \"$0.old\" ] && \
                   exec echo 'git version 2.42.4' ;; esac\nexec git \"$@\"\n";
        write_executable(&bin.join("git"), git);
        fs::write(bin.join("git.old"), "").expect("the file should be written");
        // The tasks have a Git of their own, which is new enough. So only the one of the daemon
        // can be the old one.
        let shell = "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\nexec /bin/sh \"$@\"\n";
        write_executable(&home.path().join("shell"), shell);
        Self { home, repo }
    }

    fn update_git(&self) {
        let old = self.home.path().join("bin/git.old");
        fs::remove_file(old).expect("the file should be removed");
    }

    /// `nook` with `args`, in the repository.
    fn nook(&self, args: &[&str]) -> Output {
        let bin = self.home.path().join("bin").display().to_string();
        let mut nook: Command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        nook.env("PATH", format!("{bin}:/usr/bin:/bin"))
            .env("SHELL", self.home.path().join("shell"))
            .args(args)
            .current_dir(self.repo.path());
        nook.output().expect("nook should run")
    }
}

#[test]
fn init_refuses_an_old_git_and_changes_nothing() {
    let machine = Machine::new();

    let stderr = fail(&machine.nook(&["init"]));

    assert!(stderr.contains(TOO_OLD), "{stderr}");
    assert!(!machine.repo.path().join("nook.toml").exists());
    assert!(!machine.home.nook_dir().join("projects.toml").exists());

    machine.update_git();
    succeed(&machine.nook(&["init"]));
    assert!(machine.repo.path().join("nook.toml").is_file());
}

#[test]
fn a_daemon_with_an_old_git_refuses_a_task_and_goes_on() {
    let machine = Machine::new();
    let _stop = StopDaemon(&machine.home);
    let config = "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
                  [[gate]]\nname = \"test\"\ncommand = \"true\"\n";
    machine.repo.write_nook_toml(config).commit("configure");
    machine
        .home
        .register_project(project().as_str(), machine.repo.path());

    let stderr = fail(&machine.nook(&["run", "a prompt"]));

    assert!(stderr.contains(TOO_OLD), "{stderr}");
    let daemon = pid_in_lock(&machine.home);
    assert!(daemon.is_some());
    let status = succeed(&machine.nook(&["status"]));
    assert!(!status.contains("a prompt"), "{status}");
    // The terminal UI asks for this before it adds a project.
    let propose = Request::ProposeProject {
        dir: machine.repo.path().to_owned(),
        presets: None,
    };
    let connection = nook_client::attempt(NookDir::new(machine.home.nook_dir()));
    let Ok(Attempt::Ready(mut connection)) = connection else {
        panic!("the daemon should answer");
    };
    let refused = format!("{:?}", connection.request(&propose));
    assert!(refused.contains(TOO_OLD), "{refused}");

    machine.update_git();
    succeed(&machine.nook(&["run", "a prompt"]));
    assert_eq!(pid_in_lock(&machine.home), daemon);
    let store = EventStore::open(&NookDir::new(machine.home.nook_dir()), &project());
    let tasks = store.expect("the store should open").tasks();
    assert_eq!(tasks.expect("the tasks should be read").len(), 1);
}
