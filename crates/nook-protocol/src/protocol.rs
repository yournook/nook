//! The wire protocol between a client, such as the CLI and the terminal UI, and the daemon:
//! newline-delimited JSON over a Unix domain socket. The client sends one [`Request`] per line, and
//! the daemon answers each with one [`Response`] line, except for those below. An error never
//! closes the connection.
//!
//! Every connection starts with a handshake: the client sends `{"type":"hello","protocol":N}`,
//! where N is its [`PROTOCOL_VERSION`], and the daemon answers with `welcome`. These messages and
//! the `version_mismatch` error must stay readable by every protocol version, because two versions
//! find out with them that they differ. Change them never.
//!
//! The answer to `wait` and to an accepted `stop_task` comes only when the task has ended, and the
//! daemon reads no other line of that connection until then.
//!
//! The answer to `read_text` is one or more `task_text` messages, each with the next piece of the
//! text. The last one says that it is that. An error can come instead of any of them, and ends the
//! text.
//!
//! `subscribe` takes over the connection. From then on the client sends only `subscribe` and
//! `unsubscribe`, and none of them has an answer. A line that is something else ends the
//! connection. The daemon sends a `followed` message for everything that is new in one of the
//! projects. The news of each project come in this order.
//!
//! 1. Without `after`, a `snapshot` with the sequence number of the last event and every task as of
//!    it.
//! 2. Every `event` after that sequence number, or after `after`, in order.
//! 3. An `activity` message for each task whose agent or check does something else than the client
//!    knows, at most once a second. An event that changes the state of a task or its check ends
//!    what was known. Activities have no sequence number and are not repeated: a client that
//!    resumes gets those of now.
//! 4. A `slots` message after the snapshot and after events that changed the slots. Its `used` can
//!    be ahead of the events that came before it.
//! 5. A `project_stop` message after the first of these, and whenever the project is stopped or
//!    started again. It has the stop, or `null` if the project is not stopped.
//!
//! After an `unsubscribe`, a last message about the project can still come. An `error` is the last
//! of the news of a project, and the others go on. A client that lost the connection subscribes
//! again with `after` set to the last sequence number that it received of each project, and gets
//! exactly the events it missed.
//!
//! An accepted `attach` takes over the connection. While the task is waiting or queued, there is no
//! answer.
//!
//! - The daemon sends `session_resized` and `session_output` messages from the start of the
//!   session, in order, so every client has the same screen. `session_caught_up` comes once, after
//!   all of them that were there before the client. `session_ended` is the last message, and the
//!   only one if the agent was never started.
//! - The client sends [`SessionInput`] messages. Only a `submit` has an answer, `session_submitted`,
//!   which comes between the others. A line that is not one ends the connection.
//! - Closing the connection detaches the client. The agent goes on.
//!
//! `watch_usage` and `watch_projects` take over the connection as well. The daemon sends a `usage`
//! or `projects` message now and each time that something changes. It finds out the usage only
//! while a client watches.
//!
//! An accepted `add_account` takes over the connection too, with the same messages as after
//! `attach`. Only the last one is `account_added`, or an `error` if there is no account. A client
//! cancels the sign-in by closing the connection.
//!
//! The bytes of a terminal need not be UTF-8, so they are sent as Base64.
//!
//! The golden files in `tests/golden/protocol/` fix the JSON of every message.

use std::fmt;
use std::path::PathBuf;

use nook_agent::Kind;
use serde::de::DeserializeOwned;
use serde::de::value::MapDeserializer;
use serde::{Deserialize, Serialize};

use crate::account::{AccountKey, AccountList, AccountName, AccountReport};
use crate::changes::ChangesSoFar;
use crate::chat::{AgentOf, AnswerOutcome, ChatNow, Entry, Reply, TextOutcome};
use crate::commits::TaskCommit;
use crate::event::{IssueOpened, PullRequest, RecordedEvent, Verdict};
use crate::fix::{Fault, FixPlan};
use crate::init::Draft;
use crate::issue::agreement::AgreementPlan;
use crate::issue::known::IssueSync;
use crate::issue::{Issue, NamedIssue, OpenIssues};
use crate::lead::LeadOf;
use crate::limit::GateLimit;
use crate::note_issue::IssueDraft;
use crate::operation::{Answered, Message};
pub use crate::project::protocol::*;
use crate::project::{DisplayName, ProjectName};
use crate::prompt::NewPrompt;
use crate::pull_request::{MergeMethod, MergePlan, MergeTarget, Plan, Target};
use crate::queue::{Next, Reschedule};
use crate::scheduler::{NewTask, Work};
use crate::status::{TaskDetails, TaskReport};
use crate::stop::Stop;
use crate::subscription::Slots;
pub use crate::subscription::protocol::*;
use crate::task::{Task, TaskId};
use crate::task_text::{TaskText, TextPiece};
use crate::terminal::TerminalSize;
pub use crate::terminal::protocol::*;
use crate::timeline::Timeline;
use crate::usage::Usage;
pub use crate::worktree::protocol::*;
use crate::worktree::{DropOutcome, Outcome};

#[cfg(any(test, feature = "samples"))]
pub mod samples;
mod told;

/// The handshake fails if the two sides differ. Only a release raises it, once for everything that
/// changed since the last one, see `docs/releases.md`.
pub const PROTOCOL_VERSION: u32 = 82;

/// In bytes without the newline. A longer line is discarded and answered with
/// [`ErrorCode::LineTooLong`].
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// A message from a client to the daemon. Its `type` is the variant in snake case.
///
/// # The run of a task
///
/// A request that acts on a task has the `run` that the client showed when the person decided, as
/// in [`Task::runs`]. If the task is at another run by then, the daemon does nothing and answers
/// [`ErrorCode::TaskRanAgain`]. So a client that sends a request again, because it got no answer,
/// sends the same `run`. Without a `run`, the request means the task as it is now.
///
/// [`Request::StopTask`] and [`Request::Interrupt`] also end a later run if nook began every run
/// since by itself, see [`Seen::ensure_same_work`](crate::task::Seen::ensure_same_work). A push and
/// a merge have the commit in their `target` instead, and no other commit is pushed or merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// It must be the first message of a connection.
    Hello {
        protocol: u32,
    },
    /// Asks whether the daemon is alive. It answers [`Response::Pong`].
    Ping,
    /// Creates a task. It answers [`Response::Task`] without waiting for it.
    Run(NewTask),
    /// Shows the terminal of an interactive agent and takes over the connection, see
    /// [`crate::protocol`].
    Attach {
        project: ProjectName,
        task: TaskId,
        #[serde(flatten)]
        size: TerminalSize,
        /// For a client that wants to come back without all of the output again. The first message
        /// is then [`Response::SessionFound`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<SessionPlace>,
    },
    /// Ends the session of an interactive agent. What it left is committed and checked, as after an
    /// exit with code 0. It answers [`Response::FinishRequested`] without waiting for that, and is
    /// refused if no session runs.
    FinishSession {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Asks what an interactive agent has changed since its session started, with and without a
    /// commit. It answers [`Response::Changes`], and is refused if neither the session nor the
    /// gates after it run.
    ShowChanges {
        project: ProjectName,
        task: TaskId,
        /// The `computation` of the last answer in this session.
        known: Option<u64>,
    },
    /// Waits until a task has ended. It answers [`Response::Task`] then.
    Wait {
        project: ProjectName,
        task: TaskId,
    },
    /// Interrupts an active task and cancels a waiting or queued one. It answers
    /// [`Response::InterruptRequested`], and the task may still be stopping then.
    Interrupt {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Stops an active task. It answers [`Response::Task`] when the task has ended.
    StopTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Lists the tasks of a project. It answers [`Response::Tasks`].
    ListTasks {
        project: ProjectName,
    },
    /// Asks for the results of a task. It answers [`Response::TaskDetails`].
    ShowTask {
        project: ProjectName,
        task: TaskId,
        /// Without what is in the worktree now, and without a look for new commits on the branch.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        only_recorded: bool,
    },
    /// Reads a long text of a task. It answers with [`Response::TaskText`] messages, see
    /// [`crate::protocol`].
    ReadText {
        project: ProjectName,
        task: TaskId,
        #[serde(flatten)]
        text: TaskText,
    },
    /// Counts the operations of a run. It answers [`Response::OperationsCounted`].
    CountOperations {
        project: ProjectName,
        task: TaskId,
        run: u32,
    },
    /// Lists the commits of a task. It answers [`Response::Commits`].
    ListCommits {
        project: ProjectName,
        task: TaskId,
    },
    /// Asks when and why a task stopped and started. It answers [`Response::TaskHistory`].
    ShowHistory {
        project: ProjectName,
        task: TaskId,
    },
    /// Changes a task that is waiting or queued. It answers [`Response::Task`] with the task as it
    /// is then, which has started if nothing holds it back anymore and a slot is free. A refusal
    /// changes nothing.
    ChangeTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        #[serde(flatten)]
        change: Reschedule,
    },
    /// Changes what a task is asked that has not started, or adds to what the next run is told that
    /// Nook starts by itself. It answers [`Response::Task`]. A refusal changes nothing.
    EditPrompt {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        #[serde(flatten)]
        new: NewPrompt,
    },
    /// Keeps Nook from resuming a task by itself once the limit of the plan is over. It answers
    /// [`Response::Task`] with the task, which waits for a person then.
    DeclineResume {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Removes the worktree of a finished task, and its branch if that is merged, or cancels one
    /// that did not start. It answers [`Response::TaskCleaned`].
    CleanTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Removes the worktree of a task that is not active and keeps its branch, with what was not
    /// committed yet. It answers [`Response::TaskDropped`].
    DropTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Approves or rejects a task that needs review. It answers
    /// [`Response::TaskDecided`].
    DecideTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        verdict: Verdict,
    },
    /// Runs the checks of a task that has ended again, on the commit that was checked. It answers
    /// [`Response::Task`] at once. A refusal changes nothing.
    RecheckTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        /// The new limits of the gates that did not finish in the last run, for this task only. If
        /// there are any, only the checks without a result run again.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        more_time: Vec<GateLimit>,
        /// The commit of the branch that the client showed, if it is not the recorded one. The
        /// checks then run on that. The recheck is refused if the branch is somewhere else.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<String>,
    },
    /// Brings the last changes of the earlier tasks into the branch of a task and runs its checks
    /// again. It answers [`Response::Task`] at once, and is refused also because of a conflict.
    UpdateTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Runs the agent of a task that failed, ended in an error, or was dropped again, in the same
    /// worktree. It answers [`Response::Task`] at once. A refusal changes nothing.
    RetryTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        /// What the user adds to everything that they asked for before. If missing, the agent gets
        /// only what they wrote when they created the task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Lets the agent of a task that has stopped go on in the conversation that it had. It answers
    /// [`Response::Task`] at once. A refusal changes nothing and says what else the user can do.
    ResumeTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        /// If missing, the agent is told to go on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// Whether to retry the task as [`Request::RetryTask`] does if it cannot be resumed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        or_retry: bool,
    },
    /// Asks GitHub what [`Request::FixTask`] would do, and starts nothing. It answers
    /// [`Response::FixPlan`], or with an error if nothing is wrong that the agent can fix.
    PlanFix {
        project: ProjectName,
        task: TaskId,
        /// How many bytes the user is about to add. Logs and comments leave that much room for
        /// them.
        #[serde(default)]
        adds: usize,
    },
    /// Runs the agent again to fix what is wrong with a task or its pull request. Sent only after
    /// the user has confirmed `faults`, and refused if something else is wrong by now. It answers
    /// [`Response::Task`] at once.
    FixTask {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        /// From [`Response::FixPlan`].
        faults: Vec<Fault>,
        /// The text of the plan, or what the user made of it.
        prompt: String,
        /// The one of the plan that `prompt` is from. What the user wrote since is added to it. If
        /// this is missing, so is everything that no agent got yet: twice does less harm than
        /// never.
        #[serde(default)]
        as_of: u64,
        /// The agent of the last run if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Asks GitHub for the open issues. It answers [`Response::OpenIssues`], or with what is
    /// missing.
    ListIssues {
        project: ProjectName,
    },
    /// Asks GitHub for one issue, open or closed, also if it is too old for
    /// [`Request::ListIssues`]. It answers [`Response::Issue`], or with why there is none.
    ReadIssue {
        project: ProjectName,
        number: u64,
    },
    /// Makes, changes, and drops tasks as the issues with the label say, also if the settings do
    /// not turn that on. It answers [`Response::IssuesSynced`].
    SyncIssues {
        project: ProjectName,
    },
    /// Asks GitHub for an open issue that a person may agree to. It answers
    /// [`Response::AgreementPlan`].
    PlanAgreement {
        project: ProjectName,
        number: u64,
    },
    /// Agrees that an agent gets the text of an issue that somebody else wrote. The label then
    /// makes a task while GitHub has this text, and no other one. It answers
    /// [`Response::AgreementRecorded`].
    AgreeToIssue {
        project: ProjectName,
        /// What the person has read, as [`Response::AgreementPlan`] had it.
        issue: Issue,
    },
    /// Starts a conversation about a task that has stopped, in its worktree, also if every slot is
    /// in use. It answers [`Response::Task`], and [`Request::Attach`] then gives access to the
    /// terminal.
    StartConversation {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Asks GitHub what [`Request::OpenPullRequest`] would do, and changes nothing. It answers
    /// [`Response::PullRequestPlan`], or with what is missing.
    PlanPullRequest {
        project: ProjectName,
        task: TaskId,
    },
    /// Pushes the checked commit of a Passed task, and opens a pull request unless the branch has
    /// an open one. Sent only after the user has confirmed `target` or asked for the push with a
    /// command that prints it, and refused if the push would go elsewhere now. It answers
    /// [`Response::PullRequest`]. After a failure it can be sent again.
    OpenPullRequest {
        project: ProjectName,
        task: TaskId,
        /// The target of the [`Plan`] that the user saw.
        target: Target,
        title: String,
        draft: bool,
    },
    /// Asks GitHub what [`Request::MergePullRequest`] would do, and changes nothing there. It
    /// answers [`Response::MergePlan`], or with why the pull request cannot be merged now.
    PlanMerge {
        project: ProjectName,
        task: TaskId,
    },
    /// Merges the pull request of a Passed task. Sent only after the user has confirmed `target` or
    /// asked for the merge with a command that prints it, and refused if something else would be
    /// merged by now. It answers [`Response::Task`], still open if the pull request went into a
    /// merge queue. After a failure it can be sent again.
    MergePullRequest {
        project: ProjectName,
        task: TaskId,
        /// The target of the [`MergePlan`] that the user saw.
        target: MergeTarget,
        /// `None` if the [`MergePlan`] has no method.
        method: Option<MergeMethod>,
    },
    /// Keeps Nook from merging the task by itself, or lets it from now on. Only a person may let
    /// it, whoever held the task back. It changes nothing if the settings do not ask for the merge.
    /// To hold the task back is about every run of it, so the `run` counts only if `held` is false.
    /// If Nook has asked GitHub for the merge already, the merge can still come, see
    /// [`Task::is_held_too_late`](crate::task::Task::is_held_too_late). It answers
    /// [`Response::Task`].
    HoldMerge {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        held: bool,
        /// For the end of a hold: the [numbers](crate::pull_request::FromOthers::number) of the
        /// reasons that the person was shown. Every other one stays. See
        /// [`release_merge`](Self::release_merge).
        shown: Vec<u64>,
    },
    /// Closes the pull request of a task without a merge. The branch and the task stay. Sent only
    /// when the user asks for it. It answers [`Response::Task`]. After a failure it can be sent
    /// again.
    ClosePullRequest {
        project: ProjectName,
        task: TaskId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        /// The number of the pull request that the user saw.
        number: u64,
        /// It becomes a comment on the pull request, which stays open if that cannot be written.
        reason: Option<String>,
    },
    /// Drafts an issue from the note that the agent of a task left, and changes nothing. It answers
    /// [`Response::IssueDraft`], or with what is missing.
    DraftIssue {
        project: ProjectName,
        task: TaskId,
        /// If missing, the last run with a note that has no issue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Opens an issue on GitHub from a note. Sent only after the user has seen the repository, the
    /// title, and the whole text, and refused if the note has an issue or the repository is another
    /// one by now. It answers [`Response::IssueOpened`].
    OpenIssue {
        project: ProjectName,
        task: TaskId,
        /// As the user confirmed it. Its title and text are sent as they are.
        #[serde(flatten)]
        confirmed: IssueDraft,
    },
    /// Follows the events of a project and takes over the connection, see [`crate::protocol`]. Each
    /// message comes in a [`Response::Followed`].
    Subscribe {
        project: ProjectName,
        /// The sequence number of the last event the client has. The first message is then the next
        /// event, and otherwise the snapshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u64>,
    },
    Unsubscribe {
        project: ProjectName,
    },
    WatchUsage,
    RefreshUsage,
    /// Lists the accounts of the agents. It answers [`Response::Accounts`].
    ListAccounts,
    /// Makes a new account and lets a person sign in to it. It takes over the connection, see
    /// [`crate::protocol`].
    AddAccount {
        kind: Kind,
        name: AccountName,
        #[serde(flatten)]
        size: TerminalSize,
    },
    /// Every agent of the kind that starts from now on uses this account. It answers
    /// [`Response::Accounts`].
    UseAccount(AccountKey),
    /// Gives an account another name. It answers [`Response::Accounts`].
    RenameAccount {
        #[serde(flatten)]
        account: AccountKey,
        name: AccountName,
    },
    /// Signs out of an account and deletes its home. Sent only after the user agreed, and refused
    /// if an agent works with it. It answers [`Response::Accounts`].
    RemoveAccount {
        #[serde(flatten)]
        account: AccountKey,
        /// Deletes the home although the login may stay valid, for one that cannot sign out.
        #[serde(default)]
        without_sign_out: bool,
    },
    /// Deletes the logs of closed tasks. It answers [`Response::LogsDeleted`].
    DeleteLogs {
        project: ProjectName,
        /// Every closed task of the project if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
    },
    /// Lists the registered projects. It answers [`Response::Projects`].
    ListProjects {
        /// The client wants to know what this directory is to nook.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<PathBuf>,
    },
    /// Looks for one project. It answers [`Response::Project`], or with why there is none.
    FindProject {
        #[serde(flatten)]
        key: ProjectKey,
    },
    /// Changes the name that is shown. It answers [`Response::Project`].
    RenameProject {
        project: ProjectName,
        name: DisplayName,
    },
    /// Changes the name, the group, or both in one step. What is missing stays as it is. It answers
    /// [`Response::ProjectArranged`].
    ArrangeProject {
        project: ProjectName,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<DisplayName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<ToGroup>,
    },
    /// The projects leave the groups that they were in. It answers [`Response::GroupChanged`].
    AddGroup {
        name: GroupName,
        /// At least one.
        projects: Vec<ProjectName>,
    },
    RenameGroup {
        group: GroupKey,
        name: GroupName,
    },
    /// Removes a group, and none of its projects. It answers [`Response::GroupChanged`].
    RemoveGroup {
        group: GroupKey,
    },
    /// The daemon sends [`Response::Projects`] now and each time that a client changed them, and
    /// reads no further request.
    WatchProjects,
    /// A command has changed the registry itself, so the clients that follow the projects get them
    /// again. It answers [`Response::RefreshRequested`]. It needs no handshake, because that would
    /// stop an older daemon that is idle.
    RefreshProjects,
    /// Lists the agents that the settings of a project have. It answers [`Response::Agents`].
    ListAgents {
        project: ProjectName,
    },
    /// Looks for repositories to add. It answers [`Response::Repositories`].
    FindRepositories {
        /// A folder that comes first, unless its repository is registered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first: Option<PathBuf>,
    },
    /// Asks which `nook.toml` a repository would get, before [`Request::AddProject`]. It answers
    /// [`Response::ProjectProposed`].
    ProposeProject {
        /// A directory of the repository.
        dir: PathBuf,
        /// The kinds of project that the file is for, or those that Nook finds if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presets: Option<Vec<String>>,
    },
    /// Registers a repository as a project. It answers [`Response::ProjectAdded`].
    AddProject {
        dir: PathBuf,
        /// The file that the user agreed to. An existing one is never changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nook_toml: Option<Draft>,
    },
    /// Makes nook forget a project, whose repository and data stay. It is refused while a task is
    /// waiting, queued, or active. It answers [`Response::ProjectRemoved`].
    RemoveProject {
        project: ProjectName,
    },
    /// No agent and no gate starts in the project until [`Request::StartProject`], also after a
    /// restart of the daemon. It answers [`Response::ProjectStop`], with an earlier stop if that
    /// was by Nook.
    StopProject {
        project: ProjectName,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// Whether to interrupt the running tasks too. The answer comes when they have ended.
        #[serde(default)]
        now: bool,
    },
    /// It answers [`Response::ProjectStop`] without a stop, also if the project was not stopped.
    StartProject {
        project: ProjectName,
    },
    /// Starts the program of the lead unless it runs, in the last conversation if it can. It
    /// answers [`Response::LeadStarted`] once a client can attach.
    StartLead {
        #[serde(flatten)]
        of: LeadOf,
    },
    /// Like [`Request::Attach`], for a lead. It is refused if the program does not run.
    AttachLead {
        #[serde(flatten)]
        of: LeadOf,
        #[serde(flatten)]
        size: TerminalSize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<SessionPlace>,
    },
    /// Ends the conversation with the lead, also if it works. The next talk begins a new one. It
    /// answers [`Response::LeadCleared`].
    ClearLead {
        #[serde(flatten)]
        of: LeadOf,
    },
    /// The conversation as a chat, until the client leaves or the program ends. It answers
    /// [`Response::ChatEntries`] and [`Response::ChatNow`], whenever one of them changes, and
    /// [`Response::SessionEnded`] at the end. It is an error if the program does not run, and one
    /// with [`ErrorCode::NoChat`] if nook has no chat with an agent of this kind.
    FollowChat {
        #[serde(flatten)]
        of: AgentOf,
        /// How many of the newest entries to send.
        last: usize,
    },
    /// The answer of a person to the question with this ID, and never to another one. It answers
    /// [`Response::AgentAnswered`].
    AnswerAgent {
        #[serde(flatten)]
        of: AgentOf,
        question: String,
        reply: Reply,
    },
    /// Types this text into the field of the agent and sends it. It answers
    /// [`Response::AgentTold`].
    SayToAgent {
        #[serde(flatten)]
        of: AgentOf,
        /// That of [`ChatNow`](crate::chat::ChatNow). Another program of the agent refuses the text.
        recording: String,
        /// The client makes it up. The same text with the same ID again is not typed twice and gets
        /// the same answer, so a client whose connection broke can ask again.
        id: String,
        text: String,
        /// Whether to erase what somebody typed in the terminal and did not send.
        #[serde(default)]
        erase: bool,
    },
    /// Stops what the agent does, as esc in its terminal does. It answers
    /// [`Response::AgentBrokenOff`].
    BreakOffAgent {
        #[serde(flatten)]
        of: AgentOf,
        /// As in [`Request::SayToAgent`]. What another program does goes on.
        recording: String,
    },
    /// What an agent says about itself or its operations. It answers
    /// [`Response::OperationAnswered`]. An operation that the agent asks about must not happen
    /// after an error or any answer other than [`Answer::Allow`](crate::operation::Answer::Allow),
    /// which a message that asks nothing gets too. What it asks its person is answered with
    /// [`Response::PersonAnswered`], maybe after days.
    HearAgent {
        /// The secret of the run, see [`crate::operation`].
        secret: String,
        message: Message,
    },
    /// Starts the daemon again, with the program that is now where its own was, as soon as no task
    /// is active. It answers [`Response::RestartPlanned`].
    RestartDaemon,
}

impl Request {
    /// Tells an unknown `type` apart from a known one with the wrong fields.
    #[must_use]
    pub fn types() -> &'static [&'static str] {
        names_of_variants::<Self>("type")
    }

    /// Lets Nook merge the `task` as the person was shown it, with [what is in
    /// it](Task::others_in_it).
    #[must_use]
    pub fn release_merge(project: ProjectName, task: &Task) -> Self {
        let shown = task.others_in_it().iter().map(|it| it.number);
        Self::HoldMerge {
            project,
            task: task.id,
            run: Some(task.runs),
            held: false,
            shown: shown.collect(),
        }
    }

    /// Which processes of agents may send this. A person may send everything.
    ///
    /// The agent of a task may read, and say what it does. A plan of a change is refused at once
    /// instead of after GitHub was asked. `FindRepositories` is refused because it reads up to
    /// thousands of folders of the home directory. A lead may do what the person may who talks with
    /// it. What decides about the work of an agent, or lets a text of a stranger reach one, needs
    /// their yes. But no agent ever speaks for the person in a conversation: it could allow itself
    /// or another one what only a person may allow. A client that is attached can type, so that is
    /// the same.
    ///
    /// One that only reads is for every agent, also if none has a use for it: before a refusal the
    /// daemon lists all processes of the machine, which is too much for what a client asks for
    /// several times a second.
    #[must_use]
    pub fn allowed(&self) -> Allowed {
        let yes = Allowed::WithYes;
        match self {
            Self::Hello { .. }
            | Self::Ping
            | Self::ShowChanges { .. }
            | Self::Wait { .. }
            | Self::ListTasks { .. }
            | Self::ShowTask { .. }
            | Self::ReadText { .. }
            | Self::CountOperations { .. }
            | Self::ListCommits { .. }
            | Self::ShowHistory { .. }
            | Self::ListProjects { .. }
            | Self::FindProject { .. }
            | Self::ListAgents { .. }
            | Self::ListIssues { .. }
            | Self::ReadIssue { .. }
            | Self::Subscribe { .. }
            | Self::Unsubscribe { .. }
            | Self::WatchUsage
            | Self::WatchProjects
            | Self::RefreshProjects
            | Self::RefreshUsage
            | Self::ListAccounts
            | Self::FollowChat { .. }
            | Self::HearAgent { .. } => Allowed::ToAgents,
            Self::Run(NewTask {
                work: Work::Conversation(_),
                ..
            })
            | Self::StartConversation { .. } => Allowed::ToPersons {
                instead: "without `--interactive`, `nook run` starts an agent that works on its own",
            },
            Self::StartLead { .. } => Allowed::ToPersons {
                instead: "to get work done in another project, run `nook run` there",
            },
            Self::Attach { .. }
            | Self::AttachLead { .. }
            | Self::AnswerAgent { .. }
            | Self::SayToAgent { .. }
            | Self::BreakOffAgent { .. } => Allowed::ToPersons {
                instead: "they can do it in nook",
            },
            Self::DecideTask { task, verdict, .. } => yes(match verdict {
                Verdict::Approved { .. } => format!("nook task approve {task}"),
                Verdict::Rejected { .. } => {
                    format!("nook task reject {task} --reason \"<reason>\"")
                }
            }),
            Self::MergePullRequest { task, target, .. } => {
                yes(format!("nook task merge {task} --pr {}", target.number))
            }
            Self::HoldMerge {
                task, held: false, ..
            } => yes(format!("nook task hold-merge {task} --release")),
            Self::ClosePullRequest { task, .. } => yes(format!("nook task close-pr {task}")),
            Self::DropTask { task, .. } => yes(format!("nook task drop {task}")),
            Self::AgreeToIssue { issue, .. } => yes(format!("nook issue agree {}", issue.number)),
            Self::Run(_)
            | Self::FinishSession { .. }
            | Self::Interrupt { .. }
            | Self::StopTask { .. }
            | Self::ChangeTask { .. }
            | Self::EditPrompt { .. }
            | Self::DeclineResume { .. }
            | Self::CleanTask { .. }
            | Self::RecheckTask { .. }
            | Self::UpdateTask { .. }
            | Self::RetryTask { .. }
            | Self::ResumeTask { .. }
            | Self::PlanFix { .. }
            | Self::FixTask { .. }
            | Self::SyncIssues { .. }
            | Self::PlanAgreement { .. }
            | Self::PlanPullRequest { .. }
            | Self::OpenPullRequest { .. }
            | Self::PlanMerge { .. }
            | Self::HoldMerge { held: true, .. }
            | Self::DraftIssue { .. }
            | Self::OpenIssue { .. }
            | Self::AddAccount { .. }
            | Self::UseAccount(_)
            | Self::RenameAccount { .. }
            | Self::RemoveAccount { .. }
            | Self::DeleteLogs { .. }
            | Self::RenameProject { .. }
            | Self::ArrangeProject { .. }
            | Self::AddGroup { .. }
            | Self::RenameGroup { .. }
            | Self::RemoveGroup { .. }
            | Self::FindRepositories { .. }
            | Self::ProposeProject { .. }
            | Self::AddProject { .. }
            | Self::RemoveProject { .. }
            | Self::StopProject { .. }
            | Self::StartProject { .. }
            | Self::ClearLead { .. }
            | Self::RestartDaemon => Allowed::ToLeads,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Allowed {
    ToAgents,
    ToLeads,
    /// Those of a lead whose program asks the person before it runs this command.
    WithYes(String),
    /// Not to a lead, which gets to know what to do `instead`.
    ToPersons {
        instead: &'static str,
    },
}

/// Serde gives the names to the error about an unknown one, so nobody has to write them down again.
#[must_use]
pub fn names_of_variants<T: DeserializeOwned>(tag: &str) -> &'static [&'static str] {
    let unknown = MapDeserializer::<_, Names>::new(std::iter::once((tag, "")));
    T::deserialize(unknown).map_or_else(|Names(names)| names, |_| &[])
}

#[derive(Debug)]
pub struct Names(&'static [&'static str]);

impl fmt::Display for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected one of {:?}", self.0)
    }
}

impl std::error::Error for Names {}

impl serde::de::Error for Names {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Self(&[])
    }

    fn unknown_variant(_: &str, expected: &'static [&'static str]) -> Self {
        Self(expected)
    }
}

#[allow(clippy::missing_errors_doc, reason = "serde calls these")]
pub mod base64_text {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Welcome {
        protocol: u32,
        version: String,
    },
    Pong,
    /// The task as it is after the request.
    Task(TaskReport),
    InterruptRequested,
    FinishRequested,
    Changes {
        /// How often the daemon has computed the changes in this session.
        computation: u64,
        /// `None` if they are still those that the client knows.
        changes: Option<ChangesSoFar>,
    },
    Tasks {
        /// Ordered by ID.
        tasks: Vec<TaskReport>,
        /// The task that starts next, or `None` if none starts by itself.
        next: Option<Next>,
        /// `None` if Nook does not read the issues of the project.
        issues: Option<Box<IssueSync>>,
        stop: Option<Box<Stop>>,
        /// See [`Config::kind_hints`](crate::config::Config::kind_hints). It is empty if the
        /// settings cannot be read.
        hints: Vec<String>,
    },
    TaskDetails(Box<TaskDetails>),
    TaskText(TextPiece),
    OperationsCounted {
        total: usize,
        /// Whether there were more than the list holds.
        is_cut: bool,
    },
    Commits {
        /// The oldest first. Empty if the task has no commit to check yet.
        commits: Vec<TaskCommit>,
    },
    TaskHistory(Timeline),
    TaskCleaned(Ended<Outcome>),
    OpenIssues(OpenIssues),
    Issue(NamedIssue),
    IssuesSynced {
        issues: IssueSync,
        /// Those that were made, changed, or dropped, as they are then.
        tasks: Vec<TaskReport>,
    },
    /// A message of a subscription.
    IssueSync {
        /// `None` if Nook does not read them.
        issues: Option<IssueSync>,
    },
    AgreementPlan(Box<AgreementPlan>),
    AgreementRecorded,
    TaskDecided {
        task: Box<TaskReport>,
        /// Whether Nook now pushes the task to a pull request without being asked.
        is_pushed: bool,
    },
    TaskDropped(Ended<DropOutcome>),
    FixPlan(Box<FixPlan>),
    PullRequestPlan(Box<Plan>),
    PullRequest {
        task: Box<TaskReport>,
        pull_request: Box<PullRequest>,
    },
    MergePlan(Box<MergePlan>),
    IssueDraft(Box<IssueDraft>),
    IssueOpened(IssueOpened),
    LogsDeleted {
        /// Ordered by ID. A task that had no logs is not among them.
        tasks: Vec<TaskId>,
    },
    Projects(ProjectList),
    Project(ListedProject),
    Agents {
        /// The first one is the default.
        agents: Vec<String>,
    },
    Repositories {
        folders: Vec<PathBuf>,
    },
    ProjectProposed {
        /// `None` if the repository needs no file.
        file: Option<ProposedFile>,
    },
    ProjectAdded(AddedProject),
    ProjectRemoved {
        /// It is gone too, because this was its last project.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        removed_group: Option<GroupName>,
    },
    ProjectArranged(ArrangedProject),
    GroupChanged(ChangedGroup),
    /// Also a message of a subscription.
    ProjectStop {
        stop: Option<Stop>,
    },
    LeadStarted {
        /// Those of the group that the running program was told of when it started. A project that
        /// came or went since then counts from the next start. Empty for the lead of a project.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        projects: Vec<ProjectName>,
    },
    LeadCleared {
        was_there: bool,
    },
    ChatEntries {
        /// These and no others follow the entry before this number, also if the client had some
        /// there. With 0 the conversation is another one.
        from: u64,
        entries: Vec<Entry>,
        /// Whether there are older ones than the client was sent.
        has_earlier: bool,
    },
    ChatNow(ChatNow),
    AgentAnswered {
        outcome: AnswerOutcome,
    },
    AgentTold {
        outcome: TextOutcome,
    },
    AgentBrokenOff {
        was_working: bool,
    },
    OperationAnswered(Answered),
    /// To a question of an agent for its person.
    PersonAnswered {
        /// `None` if it is not open anymore, so the agent needs no answer from nook.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<Reply>,
    },
    RestartPlanned {
        /// The active tasks and the leads that work, whose end the daemon waits for.
        active_tasks: u32,
    },
    Followed {
        project: ProjectName,
        /// One of the messages of a subscription, or the error that ends this one.
        news: Box<Response>,
    },
    Snapshot(Snapshot),
    Event(Box<RecordedEvent>),
    Slots(Slots),
    Activity(TaskActivity),
    /// Whether the queued tasks of a project wait for room, in a subscription.
    NoRoom {
        /// `None` if they do not.
        no_room: Option<NoRoom>,
    },
    /// The merged tasks that Nook could not close. It tries again.
    TasksNotClosed {
        /// Ordered by ID.
        tasks: Vec<TaskNotClosed>,
    },
    /// The tasks that Nook could not merge by itself yet. It tries again.
    TasksNotMerged {
        /// Ordered by ID.
        tasks: Vec<TaskNotMerged>,
    },
    Usage {
        /// One for each account that can tell its usage, always in the same order.
        usages: Vec<Usage>,
        accounts: AccountList,
    },
    RefreshRequested,
    Accounts(AccountList),
    AccountAdded(AccountReport),
    /// What comes next is at this place. At 0, it is for an empty terminal, and otherwise for the one
    /// that the client has from before.
    SessionFound {
        #[serde(flatten)]
        place: SessionPlace,
        /// Whether [`Request::FollowChat`] can show it too.
        has_chat: bool,
    },
    SessionResized(TerminalSize),
    SessionOutput(SessionOutput),
    /// The client has what was printed before it came, so its screen is the one of now.
    SessionCaughtUp,
    /// The answer to a [`SessionInput::Submit`], in their order. `false` if the program did not read
    /// the text in time, or if a person wanted to stop it before.
    SessionSubmitted {
        is_entered: bool,
    },
    SessionEnded,
    /// The connection stays open.
    Error {
        /// Clients match on this and never on `message`.
        #[serde(flatten)]
        code: ErrorCode,
        /// For a person. Its wording may change.
        message: String,
    },
}

impl From<Task> for Response {
    fn from(task: Task) -> Self {
        Self::Task(task.into())
    }
}

impl Response {
    #[must_use]
    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
        }
    }

    /// A daemon with no active task stops after it answers a client of a newer version, so that the
    /// client can start its own. An older client, such as a screen that was open during an update
    /// of nook, does not stop it.
    #[must_use]
    pub fn stops_the_daemon(&self) -> bool {
        matches!(
            self,
            Self::Error {
                code: ErrorCode::VersionMismatch {
                    daemon_protocol,
                    client_protocol,
                    active_tasks: 0,
                },
                ..
            } if client_protocol > daemon_protocol
        )
    }

    #[must_use]
    pub fn line_too_long() -> Self {
        Self::error(
            ErrorCode::LineTooLong,
            format!("a line may be at most {MAX_LINE_BYTES} bytes long"),
        )
    }
}

/// The codes are part of the wire format and never change. The variant is the `code` field, and its
/// data sits next to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidJson,
    /// The line is JSON, but has no `type`, or a field is missing or has the wrong type.
    InvalidRequest,
    UnknownCommand,
    HandshakeRequired,
    LineTooLong,
    /// The request is valid, but the daemon could not do it.
    RequestFailed,
    /// Nook cannot show a conversation with this agent as a chat, only in its terminal.
    NoChat,
    /// The request was decided about an earlier run of the task, so nothing was done. The person has
    /// to look at the task and decide again.
    TaskRanAgain {
        /// The run that the task is at, as in [`Task::runs`].
        last: u32,
    },
    /// The agent ended a sign-in by itself without a login, and its terminal says why.
    SignInFailed,
    VersionMismatch {
        daemon_protocol: u32,
        client_protocol: u32,
        /// The active tasks and the leads that work. With none, the daemon stops after it sends
        /// this error to a newer client.
        active_tasks: u32,
    },
}

#[cfg(test)]
mod tests;
