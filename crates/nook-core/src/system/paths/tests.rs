use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use nook_protocol::lead::LeadOf;
use nook_test_support::{TempHome, TestRepo};

use super::{NookDir, is_there};
use crate::Error;
use crate::records::task::TaskId;
use crate::repository::branch;
use crate::repository::project::ProjectName;
use crate::repository::project::group::GroupId;
use crate::system::error::describe;
use crate::system::paths;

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
    assert_eq!(
        nook.task_logs(&project, TaskId::new(7).unwrap()),
        Path::new("/n/projects/app/logs/7")
    );
    assert_eq!(
        nook.task_diff(&project, TaskId::new(7).unwrap()),
        Path::new("/n/projects/app/diffs/7.diff")
    );
    assert_eq!(
        nook.project_lock(&project),
        Path::new("/n/projects/app/git.lock")
    );
    assert_eq!(nook.projects_lock(), Path::new("/n/projects.toml.lock"));
    assert_eq!(nook.last_project(), Path::new("/n/last-project"));
    let on_build = nook.last_project_on("ssh://build/");
    assert_eq!(on_build, Path::new("/n/last-project@ssh:__build_"));
    assert_eq!(nook.worktrees(&project), Path::new("/n/worktrees/app"));
    let of = LeadOf::Project(project.clone());
    assert_eq!(nook.lead(&of), Path::new("/n/leads/app"));
    let record = nook.lead_record(&of);
    assert_eq!(record, Path::new("/n/leads/app/lead.json"));
    let group: GroupId = "app".parse().unwrap();
    assert_eq!(nook.group_dir(&group), Path::new("/n/groups/app"));
    let of = LeadOf::Group(group);
    assert_eq!(nook.lead(&of), Path::new("/n/group-leads/app"));
    assert_eq!(nook.terminal_record(7), Path::new("/n/terminals/7.json"));
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let branch = branch::parse(repo.path(), "feature/login").unwrap();
    assert_eq!(
        nook.task_worktree(&project, &branch),
        Path::new("/n/worktrees/app/feature-login")
    );
}

#[test]
fn create_makes_a_private_directory() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    paths::create(&nook).unwrap();
    paths::create(&nook).unwrap();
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
    assert!(!paths::has_database(&nook, &project).unwrap());

    std::fs::create_dir_all(&directory).unwrap();
    assert!(!paths::has_database(&nook, &project).unwrap());
    std::fs::write(&database, "").unwrap();
    assert!(paths::has_database(&nook, &project).unwrap());

    // The error has to name the link, as nobody else knows of it.
    let is_unclear = |link: &Path| {
        let error = paths::has_database(&nook, &project).unwrap_err();
        assert!(matches!(error, Error::EventStore { .. }), "{error:?}");
        let error = describe(&error);
        let says = "nobody can tell whether the project app has tasks: the link ";
        assert!(error.starts_with(says), "{error}");
        assert!(error.contains(link.to_str().unwrap()), "{error}");
        assert!(error.contains("or delete the link"), "{error}");
    };
    let disk = home.path().join("disk");
    std::fs::create_dir(&disk).unwrap();
    for target in [&database, Path::new("/nowhere/nook.db"), &disk.join("db")] {
        std::fs::remove_file(&database).unwrap();
        symlink(target, &database).unwrap();
        is_unclear(&database);
    }
    std::fs::write(disk.join("db"), "").unwrap();
    assert!(paths::has_database(&nook, &project).unwrap());

    std::fs::remove_dir_all(&directory).unwrap();
    for target in [Path::new("/nowhere/app"), &disk.join("app"), &disk] {
        symlink(target, &directory).unwrap();
        is_unclear(&directory);
        std::fs::remove_file(&directory).unwrap();
    }
    symlink(&disk, &directory).unwrap();
    std::fs::write(&database, "").unwrap();
    assert!(paths::has_database(&nook, &project).unwrap());
}
