//! Locations of nook's files on disk.
//!
//! Nook writes nothing inside a user's repository except what the user
//! commits. Everything else lives under one data directory, which is `~/.nook` unless
//! [`DATA_DIR`] names another one:
//!
//! ```text
//! ~/.nook/
//! ├── daemon.sock
//! ├── daemon.lock                       # held by the running daemon
//! ├── daemon.log
//! ├── nook.toml                        # the user's settings for every project
//! ├── ui.toml                          # what the user chose for the screen
//! ├── ui.toml.lock                      # held while a screen writes ui.toml
//! ├── projects.toml                     # internal project name → repository
//! ├── projects.toml.lock                # held while projects.toml is rewritten
//! ├── accounts.toml                     # the accounts of the agents, without a login
//! ├── accounts/<account-id>/            # the home of an account, where its agent signs in
//! ├── last-project                      # the project whose board was open last
//! ├── last-project@<host>               # the same for the daemon of another machine
//! ├── ssh-<hash>                        # the socket of a login to another machine
//! ├── update-check.json                 # whether there is a newer version of nook
//! ├── update.lock                       # held while the program is replaced
//! ├── replaced-app/                     # the app for the Mac before the last update
//! ├── replaced-nook                     # the program before the last update
//! ├── daemon-nook                       # a copy of that of the daemon, on macOS
//! ├── trace.pipe                        # there for a moment when a step starts, on macOS
//! ├── projects/<project>/
//! │   ├── nook.db
//! │   ├── nook-before-update.db     # a copy from before the last update that changed it
//! │   ├── git.lock                  # held while worktrees or branches change
//! │   ├── create.lock               # held as well while a worktree is created
//! │   ├── github-base.json         # what GitHub named as its base branch
//! │   ├── update-base/             # what an update of the base branch changes, as it
//! │                                    # was before, until nothing is left of it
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
//! ├── group-leads/<group>/          # the same for the lead of a group
//! ├── groups/<group>/               # where the lead of the group runs, with what it put there
//! │   └── CLAUDE.md, AGENTS.md      # what Nook tells it, written again at each start
//! ├── terminals/<group>.json        # by which the next daemon finds what runs in an open terminal
//! └── worktrees/<project>/<dir-name>/
//! ```
//!
//! `<project>` is the internal name of a project, and `<group>` the ID of a
//! group. Both are keys in `projects.toml`. They never change, so these paths stay where they are when the name that
//! people see is changed.

use std::path::{Path, PathBuf};

use crate::account::AccountId;
use crate::branch::BranchName;
use crate::lead::LeadOf;
use crate::project::ProjectName;
use crate::project::group::GroupId;
use crate::task::TaskId;

/// The environment variable with the absolute path of the data directory, if it is not `~/.nook`.
pub use nook_agent::DATA_DIR;

/// The directories of [`NookDir::merge_dir`] begin so.
pub const MERGE: &str = "merge-";

/// Building a path creates nothing on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NookDir {
    pub root: PathBuf,
}

impl NookDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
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
    pub fn ui_lock(&self) -> PathBuf {
        self.root.join("ui.toml.lock")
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

    #[must_use]
    pub fn update_lock(&self) -> PathBuf {
        self.root.join("update.lock")
    }

    /// The command `nook self rollback` goes back to it, and an agent that the replaced one still
    /// runs asks through it.
    #[must_use]
    pub fn replaced_program(&self) -> PathBuf {
        self.root.join("replaced-nook")
    }

    /// The app for the Mac from before the last update. Its name does not end with `.app`, so that
    /// macOS does not take it for the installed one.
    #[must_use]
    pub fn replaced_app(&self) -> PathBuf {
        self.root.join("replaced-app")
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

    /// What GitHub named as the last commits of the base branch.
    #[must_use]
    pub fn github_base(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("github-base.json")
    }

    /// For the files of an update of the base branch. It is there only while that runs.
    #[must_use]
    pub fn base_update(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join("update-base")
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

    /// With this, and with the objects next to it, nook finds out whether somebody else has changed
    /// the files of the task.
    #[must_use]
    pub fn files_index(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("files-{id}"))
    }

    /// Like [`files_index`](Self::files_index), for when a person releases the task.
    #[must_use]
    pub fn files_index_of_release(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("release-{id}"))
    }

    /// What the files of the task were after its last step. It goes with the worktree.
    #[must_use]
    pub fn files_left(&self, project: &ProjectName, id: TaskId) -> PathBuf {
        self.project_dir(project).join(format!("files-{id}.left"))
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
    pub fn lead(&self, of: &LeadOf) -> PathBuf {
        match of {
            LeadOf::Project(name) => self.root.join("leads").join(name.as_str()),
            LeadOf::Group(id) => self.group_leads().join(id.as_str()),
        }
    }

    /// Not in `leads/`, because a project can be named like the ID of a group.
    #[must_use]
    pub fn group_leads(&self) -> PathBuf {
        self.root.join("group-leads")
    }

    #[must_use]
    pub fn terminals(&self) -> PathBuf {
        self.root.join("terminals")
    }

    /// Of the terminal whose shell leads this process group.
    #[must_use]
    pub fn terminal_record(&self, pgid: u32) -> PathBuf {
        self.terminals().join(format!("{pgid}.json"))
    }

    /// Where the lead of the group runs.
    #[must_use]
    pub fn group_dir(&self, group: &GroupId) -> PathBuf {
        self.root.join("groups").join(group.as_str())
    }

    #[must_use]
    pub fn lead_record(&self, of: &LeadOf) -> PathBuf {
        self.lead(of).join("lead.json")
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
