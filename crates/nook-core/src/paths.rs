//! Locations of nook's files on disk.
//!
//! Nook writes nothing inside a user's repository except what the user
//! commits. Everything else lives under one data directory:
//!
//! ```text
//! ~/.nook/
//! ├── daemon.sock
//! ├── daemon.lock                       # held by the running daemon
//! ├── daemon.log
//! ├── nook.toml                        # the user's settings for every project
//! ├── projects.toml                     # internal project name → repository
//! ├── projects.toml.lock                # held while projects.toml is rewritten
//! ├── accounts.toml                     # the accounts of the agents, without a login
//! ├── accounts/<account-id>/            # the home of an account, where its agent signs in
//! ├── last-project                      # the project whose board was open last
//! ├── last-project@<host>               # the same for the daemon of another machine
//! ├── ssh-<hash>                        # the socket of a login to another machine
//! ├── update-check.json                 # whether there is a newer version of nook
//! ├── replaced-nook                     # the program before the last update
//! ├── projects/<project>/
//! │   ├── nook.db
//! │   ├── git.lock                  # held while worktrees or branches change
//! │   ├── index-<task-id>           # the files of an active task, for git
//! │   ├── changes-<task-id>         # the same during a conversation, with
//! │   ├── changes-<task-id>.objects/ # the files from its start
//! │   ├── during-<task-id>-<n>/     # the diff for the gates that run when the
//! │                                    # agent of the run <n> is about to end
//! │   ├── setup-<task-id>           # the setup has to run again, because Nook
//! │                                    # removed output that it may have made
//! │   ├── trial-left.json           # what the trials of the gates left running
//! │   ├── logs/<task-id>/               # setup, agent, check-1, check-2, …
//! │                                    # each as <name>.stdout, <name>.stderr,
//! │                                    # and check-1.files/ for what it writes;
//! │                                    # a later run has the same in run-<n>/
//! │   └── diffs/<task-id>.diff          # what the task changed
//! ├── tmp/<project>/
//! │   ├── <task-id>/                # the TMPDIR of a task, until its worktree is gone and
//! │   │                                # no process that the task started needs it
//! │   ├── <task-id>.gitconfig       # keeps the Git of its agent from pushing, as long
//! │   │                                # as the directory is there
//! │   ├── <task-id>.kept/<number>   # what Nook moved out of the worktree of the task and
//! │   │                                # never deletes, because somebody may need it
//! │   └── trial/<number>/          # the same for each trial of the gates; all go together
//! ├── trials/<project>/             # while its gates are tried: what a task has
//! │                                    # in projects/ and worktrees/
//! └── worktrees/<project>/<dir-name>/
//! ```
//!
//! `<project>` is the internal name of a project, the key in `projects.toml`.
//! It never changes, so these paths stay where they are when the name that
//! people see is changed.

use std::io;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::account::AccountId;
use crate::branch::BranchName;
use crate::private;
use crate::project::ProjectName;
use crate::task::TaskId;

/// How the name of each directory begins that [`NookDir::during`] returns.
pub(crate) const DURING: &str = "during-";

/// Returns the nook data directory, `~/.nook`, without creating it.
///
/// # Errors
///
/// Fails if the home directory cannot be determined or is not an absolute path. A
/// relative `HOME` would put the data directory under the current directory, possibly
/// inside a repository.
pub fn nook_dir() -> Result<PathBuf, Error> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join(".nook"))
        .ok_or_else(|| {
            Error::other("could not find the home directory; set HOME to an absolute path")
        })
}

/// The nook data directory and the paths inside it.
///
/// Building a path creates nothing on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NookDir {
    root: PathBuf,
}

impl NookDir {
    /// Uses `root` as the data directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Uses `~/.nook` as the data directory.
    ///
    /// # Errors
    ///
    /// Fails if the home directory cannot be determined or is not an absolute path.
    pub fn from_home() -> Result<Self, Error> {
        nook_dir().map(Self::new)
    }

    /// The data directory itself.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Creates the data directory, readable only by its owner, if it does not
    /// exist. The mode of an existing directory is left as it is.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the directory cannot be created.
    pub fn create(&self) -> io::Result<()> {
        private::create_dir(&self.root)
    }

    /// The Unix domain socket the daemon listens on.
    #[must_use]
    pub fn socket(&self) -> PathBuf {
        self.root.join("daemon.sock")
    }

    /// The lock file the running daemon holds, so that only one daemon runs
    /// per data directory.
    #[must_use]
    pub(crate) fn daemon_lock(&self) -> PathBuf {
        self.root.join("daemon.lock")
    }

    /// The daemon's log file.
    #[must_use]
    pub fn daemon_log(&self) -> PathBuf {
        self.root.join("daemon.log")
    }

    /// The settings for every project, which the user writes.
    #[must_use]
    pub(crate) fn config_file(&self) -> PathBuf {
        self.root.join("nook.toml")
    }

    /// The project registry.
    #[must_use]
    pub(crate) fn projects_file(&self) -> PathBuf {
        self.root.join("projects.toml")
    }

    /// The lock file held while the project registry is rewritten.
    #[must_use]
    pub(crate) fn projects_lock(&self) -> PathBuf {
        self.root.join("projects.toml.lock")
    }

    /// The names of the accounts and which ones new agents use.
    pub(crate) fn accounts_file(&self) -> PathBuf {
        self.root.join("accounts.toml")
    }

    /// The home of the account `id`, which never moves.
    pub(crate) fn account_home(&self, id: AccountId) -> PathBuf {
        self.root.join("accounts").join(id.to_string())
    }

    /// The file with the internal name of the project whose board was open last in
    /// the terminal UI.
    #[must_use]
    pub fn last_project(&self) -> PathBuf {
        self.root.join("last-project")
    }

    /// The same as [`NookDir::last_project`] for the daemon of another machine.
    #[must_use]
    pub fn last_project_on(&self, host: &str) -> PathBuf {
        let host = host.replace('/', "_");
        self.root.join(format!("last-project@{host}"))
    }

    /// How the sockets begin through which `ssh` shares a login to another machine.
    #[must_use]
    pub fn ssh_control(&self) -> PathBuf {
        self.root.join("ssh-")
    }

    /// The file with the last answer to whether there is a newer version.
    pub(crate) fn update_check(&self) -> PathBuf {
        self.root.join("update-check.json")
    }

    /// The program that the last update or rollback has replaced. `nook self rollback` goes
    /// back to it, and an agent that the replaced one still runs asks through it.
    #[must_use]
    pub fn replaced_program(&self) -> PathBuf {
        self.root.join("replaced-nook")
    }

    /// The directory holding the data of `project`.
    #[must_use]
    pub(crate) fn project_dir(&self, project: &ProjectName) -> PathBuf {
        self.root.join("projects").join(project.as_str())
    }

    /// The SQLite database of `project`.
    #[must_use]
    pub fn database(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("nook.db")
    }

    /// The lock file held while the worktrees or branches of `project` change.
    #[must_use]
    pub fn project_lock(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("git.lock")
    }

    /// The git index that nook uses for task `id` while its agent and its checks
    /// run.
    #[must_use]
    pub fn task_index(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("index-{id}"))
    }

    /// The git index with which nook finds what the agent of task `id` has changed in
    /// a conversation so far.
    #[must_use]
    pub(crate) fn changes_index(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("changes-{id}"))
    }

    /// Where the git that measures the worktree of task `id` would keep an index. It makes none, but
    /// it must not take that of a run away.
    #[must_use]
    pub(crate) fn disk_index(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("disk-{id}"))
    }

    /// The git objects with the files of task `id` from the start of a conversation.
    #[must_use]
    pub(crate) fn changes_objects(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project)
            .join(format!("changes-{id}.objects"))
    }

    /// The directory with the diff for the gates that run when the agent of task `id` is about to
    /// end, and with what Git needs to make it. It is there only while they run. Each `run` has one
    /// of its own, because Git of an earlier one may still use the other.
    #[must_use]
    pub(crate) fn during(&self, project: &ProjectName, id: TaskId, run: u32) -> PathBuf {
        self.project_dir(project)
            .join(format!("{DURING}{id}-{run}"))
    }

    /// The directory holding the log files of task `id` of `project`.
    #[must_use]
    pub fn task_logs(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join("logs").join(id.to_string())
    }

    /// The file holding the diff of task `id` of `project`.
    #[must_use]
    pub fn task_diff(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project)
            .join("diffs")
            .join(format!("{id}.diff"))
    }

    /// The file that says that the setup of task `id` has to run again.
    #[must_use]
    pub(crate) fn setup_again(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("setup-{id}"))
    }

    /// The directory for the temporary files of task `id`. It is short, because programs make
    /// sockets in it, whose path can have 103 bytes on macOS.
    #[must_use]
    pub fn task_tmp(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.tmp().join(project.as_str()).join(id.to_string())
    }

    /// The configuration that the Git of the agent of task `id` reads first. Whatever can still
    /// need [the temporary files](Self::task_tmp) can need it too, so it goes with them. It is
    /// next to them, because an agent may delete everything in its `TMPDIR`.
    #[must_use]
    pub(crate) fn git_config_of_agent(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.task_tmp(project, id).with_added_extension("gitconfig")
    }

    /// The directory that has a directory for the temporary files of each project.
    pub(crate) fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// The data directory of the [trial](crate::trial) of `project`, which is deleted after
    /// it. In it, the trial has the paths that a task has in this one.
    #[must_use]
    pub(crate) fn trial(&self, project: &ProjectName) -> Self {
        Self::new(self.root.join("trials").join(project.as_str()))
    }

    /// The directory that has one for the temporary files of each trial of `project`. It can have
    /// to stay after a trial, as that of a task does.
    pub(crate) fn trial_tmp(&self, project: &ProjectName) -> PathBuf {
        self.tmp().join(project.as_str()).join("trial")
    }

    /// The file that names the processes that a trial of `project` left. The commands of the trial
    /// never write near it.
    pub(crate) fn trial_left(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("trial-left.json")
    }

    /// The directory holding the task worktrees of `project`.
    #[must_use]
    pub fn worktrees(&self, project: &ProjectName) -> PathBuf {
        self.root.join("worktrees").join(project.as_str())
    }

    /// The worktree of the task working on `branch`.
    #[must_use]
    pub fn task_worktree(&self, project: &ProjectName, branch: &BranchName) -> PathBuf {
        self.worktrees(project).join(branch.dir_name())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use nook_test_support::{TempHome, TestRepo};

    use super::NookDir;
    use crate::branch::BranchName;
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
        assert_eq!(nook.worktrees(&project), Path::new("/n/worktrees/app"));
        assert_eq!(nook.trial(&project).root(), Path::new("/n/trials/app"));
        assert_eq!(nook.trial_tmp(&project), Path::new("/n/tmp/app/trial"));
        let left = nook.trial_left(&project);
        assert_eq!(left, Path::new("/n/projects/app/trial-left.json"));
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
}
