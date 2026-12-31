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
//! ├── ui.toml                          # what the user chose for the screen
//! ├── projects.toml                     # internal project name → repository
//! ├── projects.toml.lock                # held while projects.toml is rewritten
//! ├── accounts.toml                     # the accounts of the agents, without a login
//! ├── accounts/<account-id>/            # the home of an account, where its agent signs in
//! ├── last-project                      # the project whose board was open last
//! ├── last-project@<host>               # the same for the daemon of another machine
//! ├── ssh-<hash>                        # the socket of a login to another machine
//! ├── update-check.json                 # whether there is a newer version of nook
//! ├── replaced-nook                     # the program before the last update
//! ├── daemon-nook                       # a copy of that of the daemon, on macOS
//! ├── trace.pipe                        # there for a moment when a step starts, on macOS
//! ├── projects/<project>/
//! │   ├── nook.db
//! │   ├── git.lock                  # held while worktrees or branches change
//! │   ├── create.lock               # held as well while a worktree is created
//! │   ├── index-<task-id>           # the files of an active task, for git
//! │   ├── changes-<task-id>         # the same during a conversation, with
//! │   ├── changes-<task-id>.objects/ # the files from its start
//! │   ├── merge-<task-id>-<n>/      # what Git needs to merge something into the
//! │                                    # branch of the task in the run <n>
//! │   ├── setup-<task-id>           # the setup has to run again, because Nook
//! │                                    # removed output that it may have made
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
//! │   └── <task-id>.kept/<number>   # what Nook moved out of the worktree of the task and
//! │                                    # never deletes, because somebody may need it
//! ├── leads/<project>/              # the lead of the project, once a person talks with it
//! │   ├── lead.json                 # what the next daemon has to know of it
//! │   ├── agent.stdout              # what was on the screen, as in the log of a task
//! │   └── agent.files/              # what Nook adds to its settings
//! └── worktrees/<project>/<dir-name>/
//! ```
//!
//! `<project>` is the internal name of a project, the key in `projects.toml`.
//! It never changes, so these paths stay where they are when the name that
//! people see is changed.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::account::AccountId;
use crate::branch::BranchName;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The directories of [`NookDir::merge_dir`] begin so.
pub const MERGE: &str = "merge-";

/// A relative `HOME` would put the data directory under the current directory, possibly inside a
/// repository.
pub fn nook_dir() -> Result<PathBuf, Error> {
    std::env::home_dir()
        .filter(|home| home.is_absolute())
        .map(|home| home.join(".nook"))
        .ok_or_else(|| {
            Error::other("could not find the home directory; set HOME to an absolute path")
        })
}

/// Building a path creates nothing on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NookDir {
    pub root: PathBuf,
}

impl NookDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_home() -> Result<Self, Error> {
        nook_dir().map(Self::new)
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    #[must_use]
    pub fn socket(&self) -> PathBuf {
        self.root.join("daemon.sock")
    }

    /// The running daemon holds it, so that only one runs per data directory.
    #[must_use]
    pub fn daemon_lock(&self) -> PathBuf {
        self.root.join("daemon.lock")
    }

    #[must_use]
    pub fn daemon_log(&self) -> PathBuf {
        self.root.join("daemon.log")
    }

    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.root.join("nook.toml")
    }

    /// Only the program in front of the user reads it.
    #[must_use]
    pub fn ui_file(&self) -> PathBuf {
        self.root.join("ui.toml")
    }

    #[must_use]
    pub fn projects_file(&self) -> PathBuf {
        self.root.join("projects.toml")
    }

    #[must_use]
    pub fn projects_lock(&self) -> PathBuf {
        self.root.join("projects.toml.lock")
    }

    #[must_use]
    pub fn accounts_file(&self) -> PathBuf {
        self.root.join("accounts.toml")
    }

    /// It never moves.
    #[must_use]
    pub fn account_home(&self, id: AccountId) -> PathBuf {
        self.root.join("accounts").join(id.to_string())
    }

    #[must_use]
    pub fn last_project(&self) -> PathBuf {
        self.root.join("last-project")
    }

    /// For the daemon of another machine.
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

    #[must_use]
    pub fn update_check(&self) -> PathBuf {
        self.root.join("update-check.json")
    }

    /// The command `nook self rollback` goes back to it, and an agent that the replaced one still
    /// runs asks through it.
    #[must_use]
    pub fn replaced_program(&self) -> PathBuf {
        self.root.join("replaced-nook")
    }

    #[must_use]
    pub fn daemon_program(&self) -> PathBuf {
        self.root.join("daemon-nook")
    }

    /// The [trace](crate::left) of a step has this name on macOS until it is open.
    #[must_use]
    pub fn trace_pipe(&self) -> PathBuf {
        self.root.join("trace.pipe")
    }

    #[must_use]
    pub fn project_dir(&self, project: &ProjectName) -> PathBuf {
        self.root.join("projects").join(project.as_str())
    }

    #[must_use]
    pub fn database(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("nook.db")
    }

    #[must_use]
    pub fn project_lock(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("git.lock")
    }

    /// Nook uses it while the agent and the checks of the task run.
    #[must_use]
    pub fn task_index(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("index-{id}"))
    }

    /// With this, nook finds what the agent has changed in a conversation so far.
    #[must_use]
    pub fn changes_index(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("changes-{id}"))
    }

    /// They have the files from the start of a conversation.
    #[must_use]
    pub fn changes_objects(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project)
            .join(format!("changes-{id}.objects"))
    }

    /// It is there only while Git merges something into the branch of the task. Each `run` has one
    /// of its own, because Git of an earlier one may still use the other.
    #[must_use]
    pub fn merge_dir(&self, project: &ProjectName, id: TaskId, run: u32) -> PathBuf {
        self.project_dir(project).join(format!("{MERGE}{id}-{run}"))
    }

    #[must_use]
    pub fn task_logs(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join("logs").join(id.to_string())
    }

    #[must_use]
    pub fn task_diff(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project)
            .join("diffs")
            .join(format!("{id}.diff"))
    }

    /// It says that the setup of the task has to run again.
    #[must_use]
    pub fn setup_again(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("setup-{id}"))
    }

    /// It is short, because programs make sockets in it, whose path can have 103 bytes on macOS.
    #[must_use]
    pub fn task_tmp(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.tmp().join(project.as_str()).join(id.to_string())
    }

    /// The Git of the agent reads this first. Whatever can still need [the temporary
    /// files](Self::task_tmp) can need it too, so it goes with them. It is next to them, because an
    /// agent may delete everything in its `TMPDIR`.
    #[must_use]
    pub fn git_config_of_agent(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.task_tmp(project, id).with_added_extension("gitconfig")
    }

    #[must_use]
    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    #[must_use]
    pub fn lead(&self, project: &ProjectName) -> PathBuf {
        self.root.join("leads").join(project.as_str())
    }

    #[must_use]
    pub fn lead_record(&self, project: &ProjectName) -> PathBuf {
        self.lead(project).join("lead.json")
    }

    #[must_use]
    pub fn worktrees(&self, project: &ProjectName) -> PathBuf {
        self.root.join("worktrees").join(project.as_str())
    }

    #[must_use]
    pub fn task_worktree(&self, project: &ProjectName, branch: &BranchName) -> PathBuf {
        self.worktrees(project).join(branch.dir_name())
    }
}

#[cfg(test)]
mod tests;
