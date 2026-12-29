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
//! ├── leads/projects/<project>/     # the lead of the project, once a person talks with it
//! ├── leads/groups/<group-id>/      # the same for the lead of a group
//! │   ├── lead.json                 # what the next daemon has to know of it
//! │   ├── copies/<project>/         # the files that the lead reads. The lead of a project works
//! │   │                                # in there, and that of a group in copies/
//! │   ├── git/<project>/            # the Git directory of Nook for the copy
//! │   ├── new/<project>/            # what Nook is making, deleted before each use
//! │   └── conversations/<number>/
//! │       ├── agent.stdout          # what was on the screen, as in the log of a task
//! │       ├── agent.files/          # what Nook adds to its settings
//! │       ├── gitconfig             # keeps its Git from pushing
//! │       ├── plans.json            # the plans of several tasks that the lead drafted
//! │       └── changes/<number>/     # what the lead changed: change.json, and in files/
//! │                                    # everything that was in that copy then
//! └── worktrees/<project>/<dir-name>/
//! ```
//!
//! `<project>` is the internal name of a project, the key in `projects.toml`.
//! It never changes, so these paths stay where they are when the name that
//! people see is changed.

use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::Error;
use crate::account::AccountId;
use crate::branch::BranchName;
use crate::lead::key::LeadKey;
use crate::private;
use crate::project::ProjectName;
use crate::task::TaskId;
use crate::worktree::is_gone;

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

    /// What the user chose for the screen. Only the program in front of them reads it.
    pub(crate) fn ui_file(&self) -> PathBuf {
        self.root.join("ui.toml")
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

    /// The copy of its program that the daemon [keeps](crate::launch::program) on macOS.
    pub(crate) fn daemon_program(&self) -> PathBuf {
        self.root.join("daemon-nook")
    }

    /// The name that the [trace](crate::left) of a step has on macOS until it is open.
    pub(crate) fn trace_pipe(&self) -> PathBuf {
        self.root.join("trace.pipe")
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

    /// Whether `project` has its database. It has none before its first task.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if nobody can tell, and says why and what to do. That is so if
    /// the look fails, if the `nook.db` of the project is a link that leads nowhere, and if its
    /// directory is a link to a place without a `nook.db`: an empty directory is left where a disk
    /// was mounted. A link further up, such as `~/.nook/projects`, is not looked at. Otherwise no
    /// new project could get its first task there.
    pub(crate) fn has_database(&self, project: &ProjectName) -> Result<bool, Error> {
        let unclear = |why: String| Error::EventStore {
            what: format!("nobody can tell whether the project {project} has tasks"),
            source: why.into(),
        };
        if !is_gone(&self.database(project)).map_err(unclear)? {
            return Ok(true);
        }
        let dir = self.project_dir(project);
        let Ok(target) = fs::read_link(&dir) else {
            return Ok(false);
        };
        Err(unclear(format!(
            "the link {} leads to {}, which has no nook.db; bring back the disk that has it, or \
             delete the link if that is gone for good",
            dir.display(),
            target.display()
        )))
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

    /// The directory in which Nook looks for conflicts between the tasks of `project` while their
    /// agents work. It is there only while it does. A daemon that starts deletes one that is left, as
    /// it does with those of [`during`](Self::during).
    #[must_use]
    pub(crate) fn conflicts(&self, project: &ProjectName) -> PathBuf {
        self.project_dir(project).join(format!("{DURING}conflicts"))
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

    /// The directory with that of each lead of a [kind](LeadKey::kind).
    pub(crate) fn leads_of(&self, kind: &str) -> PathBuf {
        self.root.join("leads").join(format!("{kind}s"))
    }

    /// The directory of a lead.
    pub(crate) fn lead(&self, lead: &LeadKey) -> PathBuf {
        self.leads_of(lead.kind()).join(lead.name().as_str())
    }

    /// The [record](crate::lead::record::Record) of a lead.
    pub(crate) fn lead_record(&self, lead: &LeadKey) -> PathBuf {
        self.lead(lead).join("lead.json")
    }

    /// The directory with the private copies of a lead, one for each project that it reads.
    pub(crate) fn lead_copies(&self, lead: &LeadKey) -> PathBuf {
        self.lead(lead).join("copies")
    }

    /// The private copy of the repository of `project`.
    pub(crate) fn lead_copy(&self, lead: &LeadKey, project: &ProjectName) -> PathBuf {
        self.lead_copies(lead).join(project.as_str())
    }

    /// Where the program of a lead runs: in its copy, or for a group above all of them.
    pub(crate) fn lead_runs_in(&self, lead: &LeadKey) -> PathBuf {
        match lead {
            LeadKey::Project(project) => self.lead_copy(lead, project),
            LeadKey::Group(_) => self.lead_copies(lead),
        }
    }

    /// The directory with the Git directory of Nook for each copy.
    pub(crate) fn lead_gits(&self, lead: &LeadKey) -> PathBuf {
        self.lead(lead).join("git")
    }

    /// The Git directory of Nook for the [copy](Self::lead_copy). The lead has another one.
    pub(crate) fn lead_git(&self, lead: &LeadKey, project: &ProjectName) -> PathBuf {
        self.lead_gits(lead).join(project.as_str())
    }

    /// The directory with that for new files of each copy.
    pub(crate) fn lead_scratches(&self, lead: &LeadKey) -> PathBuf {
        self.lead(lead).join("new")
    }

    /// Where Nook makes files for the copy before it moves them to their place.
    pub(crate) fn lead_scratch(&self, lead: &LeadKey, project: &ProjectName) -> PathBuf {
        self.lead_scratches(lead).join(project.as_str())
    }

    /// What Nook keeps of the conversations with a lead, each in a directory with its number.
    pub(crate) fn lead_conversations(&self, lead: &LeadKey) -> PathBuf {
        self.lead(lead).join("conversations")
    }

    /// What Nook keeps of the conversation `number` with a lead: its log, what the program needs,
    /// and the [changes](Self::lead_changes).
    pub(crate) fn lead_conversation(&self, lead: &LeadKey, number: u32) -> PathBuf {
        self.lead_conversations(lead).join(number.to_string())
    }

    /// The file that keeps the Git of the lead from pushing in this conversation.
    pub(crate) fn lead_git_config(&self, lead: &LeadKey, conversation: u32) -> PathBuf {
        self.lead_conversation(lead, conversation).join("gitconfig")
    }

    /// The directory with the changes that the lead made in this conversation, each in a directory
    /// with its number.
    pub(crate) fn lead_changes(&self, lead: &LeadKey, conversation: u32) -> PathBuf {
        self.lead_conversation(lead, conversation).join("changes")
    }

    /// The file with the [plans](crate::lead::plan) that the lead drafted in this conversation.
    pub(crate) fn lead_plans(&self, lead: &LeadKey, conversation: u32) -> PathBuf {
        self.lead_conversation(lead, conversation)
            .join("plans.json")
    }

    /// The file with the [lists of tasks](crate::lead::suggest) that the lead suggested in this
    /// conversation.
    pub(crate) fn lead_suggestions(&self, lead: &LeadKey, conversation: u32) -> PathBuf {
        self.lead_conversation(lead, conversation)
            .join("suggestions.json")
    }

    /// What Nook has [told](crate::lead::wake) the lead by itself in this conversation.
    pub(crate) fn lead_woken(&self, lead: &LeadKey, conversation: u32) -> PathBuf {
        self.lead_conversation(lead, conversation)
            .join("woken.json")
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

/// Whether something is at `path`, or at the place that a link there leads to.
///
/// [`Path::exists`] also says no if nobody can tell, so a test refuses it. A link that leads nowhere
/// counts as missing here. Where it can lead to work on a disk that is away, as in a worktree, ask
/// with [`is_gone`].
///
/// # Errors
///
/// Fails if `path` cannot be looked up, for example because a directory above it cannot be read.
pub(crate) fn is_there(path: &Path) -> Result<bool, Error> {
    match path.try_exists() {
        // A file is above it.
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => Ok(false),
        found => found.map_err(|error| {
            let what = format!("could not find out whether {} is there", path.display());
            Error::failed(what, error)
        }),
    }
}

#[cfg(test)]
mod tests;
