use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use nook_test_support::{TempHome, TestRepo};

use super::{NookDir, is_there};
use crate::Error;
use crate::branch::BranchName;
use crate::error::describe;
use crate::lead::key::LeadKey;
use crate::project::ProjectName;
use crate::task::TaskId;

#[test]
fn paths_follow_the_layout() {
    let nook = NookDir::new("/n");
    let project: ProjectName = "app".parse().unwrap();
    assert_eq!(nook.socket(), Path::new("/n/daemon.sock"));
    assert_eq!(nook.daemon_lock(), Path::new("/n/daemon.lock"));
    assert_eq!(nook.daemon_log(), Path::new("/n/daemon.log"));
    assert_eq!(nook.config_file(), Path::new("/n/nook.toml"));
    assert_eq!(nook.projects_file(), Path::new("/n/projects.toml"));
    assert_eq!(
        nook.database(&project),
        Path::new("/n/projects/app/nook.db")
    );
    let id = TaskId::new(7).unwrap();
    let disk_index = nook.disk_index(&project, id);
    assert_eq!(disk_index, Path::new("/n/projects/app/disk-7"));
    // Measuring must not take the index of a run away.
    let of_runs = [
        nook.task_index(&project, id),
        nook.changes_index(&project, id),
    ];
    assert!(!of_runs.contains(&disk_index));
    assert_eq!(
        nook.task_logs(&project, TaskId::new(7).unwrap()),
        Path::new("/n/projects/app/logs/7")
    );
    assert_eq!(
        nook.task_diff(&project, TaskId::new(7).unwrap()),
        Path::new("/n/projects/app/diffs/7.diff")
    );
    assert_eq!(
        nook.task_tmp(&project, TaskId::new(7).unwrap()),
        Path::new("/n/tmp/app/7")
    );
    assert_eq!(
        nook.setup_again(&project, TaskId::new(7).unwrap()),
        Path::new("/n/projects/app/setup-7")
    );
    assert_eq!(
        nook.git_config_of_agent(&project, TaskId::new(7).unwrap()),
        Path::new("/n/tmp/app/7.gitconfig")
    );
    assert_eq!(
        nook.during(&project, TaskId::new(7).unwrap(), 2),
        Path::new("/n/projects/app/during-7-2")
    );
    assert_eq!(
        nook.project_lock(&project),
        Path::new("/n/projects/app/git.lock")
    );
    assert_eq!(nook.projects_lock(), Path::new("/n/projects.toml.lock"));
    assert_eq!(nook.last_project(), Path::new("/n/last-project"));
    let on_build = nook.last_project_on("ssh://build/");
    assert_eq!(on_build, Path::new("/n/last-project@ssh:__build_"));
    assert_eq!(nook.ssh_control(), Path::new("/n/ssh-"));
    assert_eq!(nook.update_check(), Path::new("/n/update-check.json"));
    assert_eq!(nook.replaced_program(), Path::new("/n/replaced-nook"));
    assert_eq!(nook.daemon_program(), Path::new("/n/daemon-nook"));
    assert_eq!(nook.trace_pipe(), Path::new("/n/trace.pipe"));
    assert_eq!(nook.worktrees(&project), Path::new("/n/worktrees/app"));
    assert_eq!(nook.trial(&project).root(), Path::new("/n/trials/app"));
    assert_eq!(nook.trial_tmp(&project), Path::new("/n/tmp/app/trial"));
    let left = nook.trial_left(&project);
    assert_eq!(left, Path::new("/n/projects/app/trial-left.json"));
    // A project and a group with the same name share nothing.
    for (lead, at) in [
        (LeadKey::Project(project.clone()), "/n/leads/projects/app"),
        (
            LeadKey::Group(project.clone().into()),
            "/n/leads/groups/app",
        ),
    ] {
        for (path, expected) in [
            (nook.lead_record(&lead), "lead.json"),
            (nook.lead_copy(&lead, &project), "copies/app"),
            (nook.lead_git(&lead, &project), "git/app"),
            (nook.lead_scratch(&lead, &project), "new/app"),
            (nook.lead_changes(&lead, 3), "conversations/3/changes"),
            (nook.lead_git_config(&lead, 3), "conversations/3/gitconfig"),
        ] {
            assert_eq!(path, Path::new(at).join(expected));
        }
    }
    let of_project = LeadKey::Project(project.clone());
    let runs_in = nook.lead_runs_in(&of_project);
    assert_eq!(runs_in, nook.lead_copy(&of_project, &project));
    // Above all its copies, so that no project counts more than the others.
    let of_group = LeadKey::Group(project.clone().into());
    assert_eq!(nook.lead_runs_in(&of_group), nook.lead_copies(&of_group));
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let branch = BranchName::parse(repo.path(), "feature/login").unwrap();
    assert_eq!(
        nook.task_worktree(&project, &branch),
        Path::new("/n/worktrees/app/feature-login")
    );
}

#[test]
fn create_makes_a_private_directory() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    nook.create().unwrap();
    nook.create().unwrap();
    let mode = std::fs::metadata(nook.root()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
}

#[test]
fn only_what_is_proved_to_be_missing_is_not_there() {
    let home = TempHome::new();
    let at = |name: &str| home.path().join(name);
    std::fs::write(at("file"), "x").unwrap();
    symlink("file", at("link")).unwrap();
    symlink("nowhere", at("dangling")).unwrap();
    // Also root cannot follow it.
    symlink("loop", at("loop")).unwrap();

    for (name, expected) in [
        ("file", true),
        ("link", true),
        ("none", false),
        ("none/below", false),
        ("file/below", false),
        ("dangling", false),
    ] {
        assert_eq!(is_there(&at(name)).unwrap(), expected, "{name}");
    }
    for name in ["loop", "loop/below"] {
        let error = is_there(&at(name)).unwrap_err().to_string();
        let says = format!("could not find out whether {} is there", at(name).display());
        assert!(error.starts_with(&says), "{error}");
    }
}

#[test]
fn a_project_has_no_database_only_if_that_is_certain() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let project: ProjectName = "app".parse().unwrap();
    let (directory, database) = (nook.project_dir(&project), nook.database(&project));
    assert!(!nook.has_database(&project).unwrap());

    std::fs::create_dir_all(&directory).unwrap();
    assert!(!nook.has_database(&project).unwrap());
    std::fs::write(&database, "").unwrap();
    assert!(nook.has_database(&project).unwrap());

    // The link has to be named with what to do, as nobody else knows of it.
    let is_unclear = |link: &Path| {
        let error = nook.has_database(&project).unwrap_err();
        assert!(matches!(error, Error::EventStore { .. }), "{error:?}");
        let error = describe(&error);
        let says = "nobody can tell whether the project app has tasks: the link ";
        assert!(error.starts_with(says), "{error}");
        assert!(error.contains(link.to_str().unwrap()), "{error}");
        assert!(error.contains("or delete the link"), "{error}");
    };
    // To itself, to a disk whose place is gone, and to one of which only the place is left.
    let disk = home.path().join("disk");
    std::fs::create_dir(&disk).unwrap();
    for target in [&database, Path::new("/nowhere/nook.db"), &disk.join("db")] {
        std::fs::remove_file(&database).unwrap();
        symlink(target, &database).unwrap();
        is_unclear(&database);
    }
    std::fs::write(disk.join("db"), "").unwrap();
    assert!(nook.has_database(&project).unwrap());

    std::fs::remove_dir_all(&directory).unwrap();
    for target in [Path::new("/nowhere/app"), &disk.join("app"), &disk] {
        symlink(target, &directory).unwrap();
        is_unclear(&directory);
        std::fs::remove_file(&directory).unwrap();
    }
    symlink(&disk, &directory).unwrap();
    std::fs::write(&database, "").unwrap();
    assert!(nook.has_database(&project).unwrap());
}
