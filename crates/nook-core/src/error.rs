//! Error type shared across nook.

use std::error::Error as _;
use std::num::NonZeroUsize;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use tracing_subscriber::filter::ParseError;

use crate::config::{ConfigFile, ConfigIssue};
use crate::project::Project;
use crate::task::{TaskId, TaskState};
use crate::transition::Trigger;

/// An error that nook reports to the user.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The home directory of the current user could not be determined.
    #[error("could not find the home directory; set HOME to an absolute path")]
    HomeDirNotFound,
    /// The `NOOK_LOG` environment variable could not be read.
    #[error("could not read NOOK_LOG")]
    ReadLogFilter(#[source] std::env::VarError),
    /// The `NOOK_LOG` environment variable holds an invalid filter.
    #[error("invalid NOOK_LOG value {value:?}: {reason}")]
    InvalidLogFilter { value: String, reason: ParseError },
    /// The log file could not be created or opened.
    #[error("could not open the log file {}", path.display())]
    OpenLogFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A global logger was already installed.
    #[error("could not install the logger")]
    InstallLogger(#[source] tracing::subscriber::SetGlobalDefaultError),
    /// Another daemon holds the lock of the data directory.
    #[error("a nook daemon is already running for {}", dir.display())]
    DaemonAlreadyRunning { dir: PathBuf },
    /// The daemon's lock file could not be created or locked.
    #[error("could not lock {}", path.display())]
    DaemonLock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The lock file of a project could not be created or locked.
    #[error("could not lock {}", path.display())]
    ProjectLock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The daemon's socket path is longer than a Unix domain socket allows.
    #[error(
        "the socket path {} is {len} bytes long, but the limit is {limit}; \
         use a shorter home directory (set HOME to a shorter path)",
        path.display()
    )]
    SocketPathTooLong {
        path: PathBuf,
        len: usize,
        limit: usize,
    },
    /// The daemon's socket or its directory could not be set up.
    #[error("could not set up the daemon socket {}", path.display())]
    DaemonSocket {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The daemon is shutting down, so it starts no new process.
    #[error("the daemon is stopping and accepts no new processes")]
    DaemonStopping,
    /// A handler for `SIGTERM` or `SIGINT` could not be installed.
    #[error("could not install a signal handler")]
    InstallSignalHandler(#[source] std::io::Error),
    /// A supervised process could not be started.
    #[error("could not start {program:?}")]
    SpawnProcess {
        program: String,
        #[source]
        source: std::io::Error,
    },
    /// The exit of a supervised process could not be read.
    #[error("could not wait for the process {pgid}")]
    WaitProcess {
        pgid: u32,
        #[source]
        source: std::io::Error,
    },
    /// The processes that an interactive agent may have left could not be found.
    #[error("could not list the processes")]
    ListProcesses(#[source] std::io::Error),
    /// What the terminal of an interactive agent shows could not be stored.
    #[error("could not record the session")]
    RecordSession(#[source] std::io::Error),
    /// An interactive agent printed more than Nook stores.
    #[error("the agent printed more than the {} MiB that Nook records of a session", limit / (1024 * 1024))]
    SessionTooLong { limit: u64 },
    /// Processes were left in these process groups after `SIGKILL`.
    #[error("processes are still alive in the process groups {}", format_pgids(.pgids))]
    ProcessGroupSurvived { pgids: Vec<u32> },
    /// A git command could not be run or exited with an unexpected failure.
    #[error("git {command} failed: {detail}")]
    Git { command: String, detail: String },
    /// A local branch does not exist in the repository.
    #[error(
        "the local branch {branch:?} does not exist in this repository; if it is the \
         worktree.base of nook.toml or ~/.nook/nook.toml, change it there"
    )]
    BranchNotFound { branch: String },
    /// No default branch could be determined for the repository.
    #[error(
        "could not determine the default branch: none of origin/HEAD, \
         init.defaultBranch, main or master exists as a local branch"
    )]
    DefaultBranchNotFound,
    /// `~/.nook/nook.toml` exists but could not be read.
    #[error("could not read {}", path.display())]
    ReadConfig {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// One of the two files is not valid. Holds every problem found in it.
    #[error("{file} is not valid:\n{}", format_issues(.issues))]
    InvalidConfig {
        file: ConfigFile,
        issues: Vec<ConfigIssue>,
    },
    /// Neither file has an agent.
    #[error(
        "no agent is configured; add an [[agent]] to ~/.nook/nook.toml for every project, \
         or to the nook.toml of this repository and commit that to the default branch \
         (nook reads it from there and never from a worktree)"
    )]
    NoAgent,
    /// Neither file has an agent of that name.
    #[error(
        "no agent named {name:?}, only {}, in nook.toml and ~/.nook/nook.toml",
        format_names(.known)
    )]
    AgentNotFound { name: String, known: Vec<String> },
    /// The agent has no arguments for an interactive run.
    #[error(
        "the agent {agent:?} cannot run interactively: add `interactive_args` to its [[agent]] \
         in {file}, such as interactive_args = [\"{{prompt}}\"]{}",
        match .file {
            ConfigFile::Home => "",
            ConfigFile::Project => ", and commit it to the default branch",
        }
    )]
    NoInteractiveArgs { agent: String, file: ConfigFile },
    /// A prompt was given for an interactive run that would not pass it on.
    #[error(
        "the agent {agent:?} does not get a prompt when it runs interactively: start it without \
         one, or add \"{{prompt}}\" to its `interactive_args` in {file}"
    )]
    PromptNotPassed { agent: String, file: ConfigFile },
    /// The template `nook.toml` could not be created.
    #[error("could not create {}", path.display())]
    CreateConfig {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// An internal project name is not valid.
    #[error("invalid project name {name:?}: {reason}")]
    InvalidProjectName { name: String, reason: &'static str },
    /// A name to show for a project is not valid.
    #[error("invalid project name {name:?}: {reason}")]
    InvalidDisplayName { name: String, reason: &'static str },
    /// A title for a task is not valid.
    #[error("invalid task title {title:?}: {reason}")]
    InvalidTaskTitle { title: String, reason: &'static str },
    /// The path does not name a directory.
    #[error("{} is not a directory", path.display())]
    DirectoryNotFound { path: PathBuf },
    /// The directory is not inside a Git repository.
    #[error(
        "{} is not in a Git repository; nook needs Git, so run `git init` there first",
        path.display()
    )]
    NotGitRepository { path: PathBuf },
    /// The repository is bare, so it has no worktree to register.
    #[error("{} is a bare repository; register a repository that has a worktree", path.display())]
    BareRepository { path: PathBuf },
    /// The path cannot be stored because it is not valid UTF-8.
    #[error("the path {} is not valid UTF-8", path.display())]
    NonUtf8Path { path: PathBuf },
    /// No project is registered under the name.
    #[error("no project named \"{name}\" is registered")]
    ProjectNotFound { name: String },
    /// Several projects are shown under the name.
    #[error(
        "{} projects are named {name:?}; use the internal name of one of them: {}",
        .projects.len(),
        format_projects(.projects)
    )]
    AmbiguousProject {
        name: String,
        projects: Vec<Project>,
    },
    /// The project was to be removed, but some of its tasks have not ended or are
    /// being pushed.
    #[error(
        "the project was not removed, because {}; wait until every task has ended and every \
         push is done, stop an active task with `nook task stop <task-id>`, or cancel a \
         queued one with `nook task drop <task-id>`",
        format_busy(.tasks, .pushing)
    )]
    ProjectBusy {
        /// The tasks that are queued or active, by task ID.
        tasks: Vec<(TaskId, TaskState)>,
        /// The tasks that are being pushed to GitHub, by task ID. A finished task
        /// can be among them.
        pushing: Vec<TaskId>,
    },
    /// The project was to be re-pointed to the repository of another one.
    #[error(
        "the repository {} is already registered as the project \"{}\"; to use it for this \
         project, first run `nook project remove {}`",
        repository.display(),
        project.display_name,
        project.name
    )]
    RepositoryInUse {
        repository: PathBuf,
        project: Project,
    },
    /// The repository is not registered as a project.
    #[error(
        "the repository {} is not registered with nook; run `nook init` in it, or \
         `nook project relocate <project>` if it is the repository of a project and was moved",
        repository.display()
    )]
    ProjectNotRegistered { repository: PathBuf },
    /// The project registry could not be read.
    #[error("could not read {}", path.display())]
    ReadRegistry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The project registry is not valid.
    #[error("invalid {}: {reason}", path.display())]
    InvalidRegistry { path: PathBuf, reason: String },
    /// The project registry could not be written.
    #[error("could not write {}", path.display())]
    WriteRegistry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The database file or its directory could not be created.
    #[error("could not create {}", path.display())]
    CreateDatabase {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// SQLite reported an error.
    #[error("could not access the database {}", path.display())]
    Database {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    /// The database was written by a newer nook.
    #[error(
        "the database {} has schema version {version}, but this nook supports up to \
         {supported}; upgrade nook",
        path.display()
    )]
    DatabaseTooNew {
        path: PathBuf,
        version: u32,
        supported: u32,
    },
    /// A stored event could not be read.
    #[error("event {seq} in {} is not valid", path.display())]
    InvalidEvent {
        path: PathBuf,
        seq: u64,
        #[source]
        source: serde_json::Error,
    },
    /// No task has the ID.
    #[error("no task {id}")]
    TaskNotFound { id: TaskId },
    /// A client asked to continue after an event that the project does not
    /// have.
    #[error(
        "cannot continue after event {seq}: the last event of the project is {last}, \
         so the event store is not the one that the client followed"
    )]
    EventNotFound { seq: u64, last: u64 },
    /// The task was recorded without a prompt, so its agent cannot run.
    #[error("task {id} has no recorded prompt")]
    PromptMissing { id: TaskId },
    /// The task is not in the state the change was made from.
    #[error("task {id} is {actual}, not {expected}")]
    TaskStateMismatch {
        id: TaskId,
        expected: TaskState,
        actual: TaskState,
    },
    /// The trigger does not apply to a task in that state.
    #[error("{} cannot take the trigger {trigger}", describe_state(*.from))]
    InvalidTransition {
        from: Option<TaskState>,
        trigger: Trigger,
    },
    /// The task is active or was cleaned before.
    #[error("task {id} is {state}; only a queued, passed, failed, or error task can be cleaned")]
    NotCleanable { id: TaskId, state: TaskState },
    /// The task is active or was closed before.
    #[error(
        "task {id} is {state}; only a task that is queued, needs review, passed, failed, or ended \
         in an error can be dropped"
    )]
    NotDroppable { id: TaskId, state: TaskState },
    /// A dropped task was to run again, but the branch with its work is gone.
    #[error("the branch {branch:?} of the dropped task {id} is gone, so the task cannot run again")]
    DroppedBranchGone { id: TaskId, branch: String },
    /// Files that nook copied into the worktree were edited since. They are not
    /// committed, because they can hold secrets, so removing them would lose that.
    #[error(
        "the worktree {} was not removed, because files that Nook copied into it were edited, and \
         Nook does not commit those; copy what you need and delete them:\n{changes}",
        path.display()
    )]
    CopiesEdited { path: PathBuf, changes: String },
    /// A task that does not need review was to be approved or rejected.
    #[error("task {id} is {state}; only a task that needs review can be approved or rejected")]
    NotInReview { id: TaskId, state: TaskState },
    /// A task that needs review has no commit that a decision could be about.
    #[error("task {id} has no recorded commit")]
    CommitMissing { id: TaskId },
    /// Only the changes of a Passed task are pushed.
    #[error("task {id} is {state}, and only a passed task gets a pull request")]
    NotPassed { id: TaskId, state: TaskState },
    /// There is nothing that a pull request could show.
    #[error("task {id} changed nothing, so there is nothing for a pull request")]
    NothingToPush { id: TaskId },
    /// Everything was pushed already.
    #[error("pull request #{number} already has every commit of task {id}")]
    PullRequestUpToDate { id: TaskId, number: u64 },
    /// The same task is being pushed for another request.
    #[error("task {id} is being pushed")]
    PushInProgress { id: TaskId },
    /// The repository, the base branch, the commit, or the pull request is not the
    /// one that the user confirmed.
    #[error(
        "task {id} would go elsewhere than you confirmed, so nothing was pushed; look at it again"
    )]
    PushTargetChanged { id: TaskId },
    /// The title of a pull request is blank.
    #[error("a pull request needs a title")]
    MissingTitle,
    /// The pull request that new commits were to go to is closed or merged, and only
    /// the user decides about another one.
    #[error("pull request #{number} is not open anymore, so nothing was pushed")]
    PullRequestNotOpen { number: u64 },
    /// The task has no pull request that could be merged or closed.
    #[error("task {id} has no open pull request")]
    NoOpenPullRequest { id: TaskId },
    /// The pull request is open but waits for something, or needs the user.
    #[error("pull request #{number} cannot be merged now: {why}")]
    NotMergeable { number: u64, why: String },
    /// Somebody else pushed to the branch of the pull request, and Nook merges only what its
    /// gates checked.
    #[error("pull request #{number} has commits that no gate checked, so merge it at {url}")]
    OtherCommits { number: u64, url: String },
    /// The base branch, the commit, or the pull request is not the one that the user
    /// confirmed.
    #[error(
        "the pull request of task {id} is not as you confirmed it, so nothing was merged; look at it again"
    )]
    MergeTargetChanged { id: TaskId },
    /// GitHub refused to merge or to close a pull request.
    #[error("pull request #{number} was not {what}: {detail}")]
    PullRequestNotEnded {
        number: u64,
        /// `merged` or `closed`.
        what: &'static str,
        /// What GitHub said.
        detail: String,
    },
    /// The repository has no remote to push to.
    #[error(
        "the repository has no remote \"origin\" to push to; add one with `git remote add origin <url>`"
    )]
    NoRemote,
    /// A push would go to more than one repository.
    #[error("the remote \"origin\" has several push URLs, and Nook pushes to one repository only")]
    SeveralPushUrls,
    /// The remote is not a repository on GitHub.
    #[error("the remote \"origin\" is not on github.com, so there is no pull request: {url}")]
    NotOnGitHub { url: String },
    /// Nook asks GitHub with the GitHub CLI.
    #[error(
        "the GitHub CLI `gh` was not found; install it from https://cli.github.com and run `gh auth login`"
    )]
    GitHubCliMissing,
    /// The GitHub CLI has no login.
    #[error("you are not logged in to GitHub; run `gh auth login`")]
    GitHubLoginMissing,
    /// GitHub does not tell whether the repository is missing or hidden.
    #[error(
        "GitHub has no repository {repository} that your login can see; `gh auth status` shows the login"
    )]
    NoAccessToRepository { repository: String },
    /// GitHub does not tell whether the issue or the whole repository is missing or hidden.
    #[error(
        "GitHub has no issue #{number} in {repository} that your login can see; `gh auth status` shows the login"
    )]
    IssueNotFound { number: u64, repository: String },
    /// The number is one of a pull request.
    #[error("#{number} is a pull request and not an issue")]
    NotAnIssue { number: u64 },
    /// The issue is in another repository by now.
    #[error("issue #{number} was moved to {url}")]
    IssueMoved { number: u64, url: String },
    /// GitHub did not do what it was asked for.
    #[error("GitHub did not answer as expected: {detail}")]
    GitHub { detail: String },
    /// Git could not push, or the other side refused.
    #[error("{branch} was not pushed, and nothing was forced: {detail}")]
    PushFailed { branch: String, detail: String },
    /// The push is done and the rest is not.
    #[error("{branch} was pushed, but no pull request was opened; try again to open it")]
    PullRequestNotOpened { branch: String, source: Box<Error> },
    /// No agent of the task left a note, or not in the run that was asked for.
    #[error("{}", match run {
        Some(run) => format!("the agent of task {id} left no note in run {run}"),
        None => format!("the agent of task {id} left no note"),
    })]
    NoNote { id: TaskId, run: Option<u32> },
    /// An issue was opened from the note already, and one is enough.
    #[error("issue #{number} was opened from this note of task {id} already")]
    IssueOpenedAlready { id: TaskId, number: u64 },
    /// The title of an issue is blank.
    #[error("an issue needs a title")]
    MissingIssueTitle,
    /// The issue would go to another repository than the one that the user saw.
    #[error(
        "the issue would go to {now}, not to {shown} as shown, so nothing was sent; look at it again"
    )]
    IssueRepositoryChanged { shown: String, now: String },
    /// GitHub did not open the issue.
    #[error("no issue was opened in {repository}")]
    IssueNotOpened {
        repository: String,
        source: Box<Error>,
    },
    /// The branch of a task no longer points to the commit that was checked.
    #[error(
        "the branch {branch:?} of task {id} points to {current}, but the commit that was checked is \
         {checked}, so the task was not {action}"
    )]
    BranchMoved {
        id: TaskId,
        branch: String,
        checked: String,
        current: String,
        /// What was refused, in the past tense: `approved`, `rechecked`, or `pushed`.
        action: &'static str,
    },
    /// A task that cannot be checked again was to be rechecked.
    #[error(
        "task {id} is {state}; only a task that needs review, failed, or ended in an error can be \
         rechecked"
    )]
    NotRecheckable { id: TaskId, state: TaskState },
    /// A person rejected the task, so it is not checked again.
    #[error("task {id} was rejected by the user, so it is not rechecked")]
    RejectedTask { id: TaskId },
    /// A recheck was to give a gate more time that it cannot have.
    #[error("the gate {gate:?} of task {id} gets no more time: {why}")]
    NoMoreTime {
        id: TaskId,
        gate: String,
        /// Why not, such as `it did not run out of time in the last run`.
        why: String,
    },
    /// A task whose agent cannot run again was to be retried.
    #[error(
        "task {id} is {state}; only a task that failed, ended in an error, or was dropped can be \
         retried"
    )]
    NotRetryable { id: TaskId, state: TaskState },
    /// Nothing is wrong with the task that its agent could fix, or not anymore.
    #[error("there is nothing left to fix about task {id}, so no agent was started")]
    NothingToFix { id: TaskId },
    /// Something else is wrong with the task than the user confirmed.
    #[error(
        "something else is wrong with task {id} by now, so no agent was started; look at it again"
    )]
    FaultsChanged { id: TaskId },
    /// Nook could not find out what a pull request conflicts with.
    #[error("Nook could not get the last commit of {base} from GitHub; try again in a moment")]
    BaseCommitMissing { base: String },
    /// A conversation was to start about a task that has not stopped, or is closed.
    #[error("task {id} is {state}; {}", describe_no_conversation(*.state))]
    NoConversation { id: TaskId, state: TaskState },
    /// A conversation was to start about a task whose worktree was never ready.
    #[error(
        "the worktree of task {id} was never ready, so there is nothing to talk about yet; retry \
         the task instead"
    )]
    NeverPrepared { id: TaskId },
    /// The worktree of a task that was to run again is gone, or is no longer one of
    /// the repository.
    #[error(
        "the worktree {} of task {id} is gone, or is no longer a worktree of this repository, so \
         the task cannot run again",
        path.display()
    )]
    WorktreeGone { id: TaskId, path: PathBuf },
    /// Every slot of the project is taken, so a task was not rechecked.
    #[error(
        "all {limit} slots of the project are in use, so the task was not rechecked; try again \
         when a task has ended"
    )]
    NoFreeSlot { limit: NonZeroUsize },
    /// A task that is not active was to be stopped.
    #[error("task {id} is {state}; {}", describe_not_stoppable(*.id, *.state))]
    NotStoppable { id: TaskId, state: TaskState },
    /// A client asked for the terminal of an agent that does not run on one.
    #[error("task {id} is not interactive, so there is no session to attach to")]
    NotInteractive { id: TaskId },
    /// A client asked for the terminal of an agent that no longer runs.
    #[error("task {id} is {state}; its session has ended")]
    SessionEnded { id: TaskId, state: TaskState },
    /// A session was to be finished or looked at, but the agent does not run.
    #[error("task {id} is {state}; no session runs")]
    NoSession { id: TaskId, state: TaskState },
    /// The logs of a task that is not closed were to be deleted.
    #[error("task {id} is {state}; only the logs of a cleaned or dropped task can be deleted")]
    NotClosed { id: TaskId, state: TaskState },
    /// A transition was given an empty reason.
    #[error("the trigger {trigger} for {} needs a reason", describe_state(*.from))]
    MissingReason {
        from: Option<TaskState>,
        trigger: Trigger,
    },
    /// The branch belongs to a task that has not been closed.
    #[error("the branch {branch:?} is already used by task {task}")]
    BranchInUse { branch: String, task: TaskId },
    /// The worktree directory belongs to a task that has not been closed.
    #[error("the worktree {} is already used by task {task}", worktree.display())]
    WorktreeInUse { worktree: PathBuf, task: TaskId },
    /// The text is not usable as the name of a task's branch.
    #[error("{branch:?} is not a valid branch name")]
    InvalidBranchName { branch: String },
    /// Something already exists where the task's worktree would be created.
    #[error("{} already exists, so the task was not started", path.display())]
    WorktreeExists { path: PathBuf },
    /// The task's worktree has uncommitted changes, so it was not removed.
    #[error(
        "the worktree {} has uncommitted changes and was not removed:\n{changes}",
        path.display()
    )]
    WorktreeDirty { path: PathBuf, changes: String },
    /// A local branch of the task's name already exists.
    #[error("the branch {branch:?} already exists, so the task was not started")]
    BranchExists { branch: String },
    /// The worktree was left on another branch, or on none.
    #[error(
        "the worktree is on {}, not on the task's branch {branch:?}",
        .head.as_deref().unwrap_or("a detached HEAD")
    )]
    NotOnTaskBranch {
        branch: String,
        head: Option<String>,
    },
    /// The directory that holds the task's worktree could not be created.
    #[error("could not create {}", path.display())]
    CreateWorktreeDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A file listed in `worktree.copy` is not in the original repository.
    #[error(
        "{} is listed in worktree.copy of nook.toml or ~/.nook/nook.toml but is missing \
         from the repository",
        path.display()
    )]
    CopyFileMissing { path: PathBuf },
    /// A directory listed in `worktree.shared` is not in the original
    /// repository.
    #[error(
        "{} is listed in worktree.shared of nook.toml or ~/.nook/nook.toml but is not a \
         directory in the repository",
        path.display()
    )]
    SharedDirMissing { path: PathBuf },
    /// A file could not be copied or a link could not be made in the task's
    /// worktree.
    #[error("could not prepare {} in the worktree", path.display())]
    PrepareWorktree {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A file or link that nook put in the task's worktree could not be
    /// removed, so the worktree was not removed either.
    #[error("could not remove {}, so the worktree was not removed", path.display())]
    RemovePrepared {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A log file or directory of a task could not be created.
    #[error("could not open the task log {}", path.display())]
    OpenTaskLog {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The directory for the files that a check writes could not be created.
    #[error("could not create the empty directory {} for a check", path.display())]
    CheckDirectory {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The file with the diff of a task could not be written.
    #[error("could not write the diff {}", path.display())]
    WriteTaskDiff {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The log of a job on GitHub could not be written.
    #[error("could not write the log {}", path.display())]
    WriteJobLog {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The log directory of a task could not be deleted.
    #[error("could not delete the task logs {}", path.display())]
    DeleteTaskLogs {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The ID of the current boot could not be read, so a process group could
    /// not be recorded for crash recovery.
    #[error("could not read the boot ID")]
    ReadBootId(#[source] std::io::Error),
    /// The user interrupted a step of a task. `step` names it.
    #[error("{step} was interrupted by the user")]
    Interrupted { step: String },
    /// `worktree.setup` exited without success.
    #[error("setup {}", describe_exit(*.status))]
    SetupFailed { status: ExitStatus },
    /// The `worktree.setup` command ran longer than its timeout.
    #[error("setup timed out after {timeout:?}")]
    SetupTimedOut { timeout: Duration },
    /// A file that Nook reads or writes for git could not be used.
    #[error("could not use {}: {detail}", path.display())]
    GitFile { path: PathBuf, detail: String },
    /// What the agent of a conversation changed could not be found out.
    #[error("could not read the changes: {detail}")]
    ReadChanges { detail: String },
    /// The agent or a check changed the git configuration of the worktree.
    #[error("the git configuration of the worktree changed")]
    WorktreeConfigChanged,
    /// The agent left a repository of its own in the worktree.
    #[error(
        "{} is a git repository of its own, so its files would not be in the \
         commit; add a submodule to the base branch first",
        path.display()
    )]
    NestedRepository { path: PathBuf },
    /// The worktree holds something else than the commit to verify.
    #[error(
        "the worktree does not match the commit {commit}, so a result would not \
         belong to it (ignore the files that a check writes):\n{changes}"
    )]
    WorktreeChanged { commit: String, changes: String },
    /// The login shell gave no environment, so the daemon does not start.
    #[error(
        "could not load the environment from the login shell {}: {reason}; \
         fix the shell's profile so `{} -l -c env` succeeds quickly (stderr: {stderr:?})",
        shell.display(),
        shell.display()
    )]
    LoginShell {
        shell: PathBuf,
        reason: String,
        stderr: String,
    },
}

/// Names the state a transition starts from; `None` is a task not yet created.
fn describe_state(state: Option<TaskState>) -> String {
    match state {
        Some(state) => format!("a {state} task"),
        None => "a new task".to_owned(),
    }
}

/// The error and each of its sources, joined with ": ".
pub(crate) fn describe(error: &Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

pub(crate) fn describe_exit(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(signal)) => format!("was killed by signal {signal}"),
        (None, None) => "did not succeed".to_owned(),
    }
}

/// How a check ended that has this recorded exit code.
pub(crate) fn describe_exit_code(code: Option<i32>) -> String {
    code.map_or_else(
        || "was killed".to_owned(),
        |code| format!("exited with code {code}"),
    )
}

fn format_pgids(pgids: &[u32]) -> String {
    pgids
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_names(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("{name:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_projects(projects: &[Project]) -> String {
    projects
        .iter()
        .map(|project| format!("{} ({})", project.name, project.git_dir.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn describe_not_stoppable(id: TaskId, state: TaskState) -> String {
    if state == TaskState::Queued {
        format!("it has not started, so cancel it with `nook task drop {id}`")
    } else {
        "only a preparing, running, or verifying task can be stopped".to_owned()
    }
}

fn describe_no_conversation(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "its agent has not started yet",
        TaskState::Cleaned | TaskState::Merged => "its worktree is gone",
        TaskState::Dropped => "its worktree is gone, so retry the task instead",
        _ => "a conversation starts only about a task that has stopped",
    }
}

fn format_busy(tasks: &[(TaskId, TaskState)], pushing: &[TaskId]) -> String {
    tasks
        .iter()
        .map(|(id, state)| format!("task {id} is {state}"))
        .chain(
            pushing
                .iter()
                .map(|id| format!("task {id} is being pushed")),
        )
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_issues(issues: &[ConfigIssue]) -> String {
    issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}
