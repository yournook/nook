//! The wire protocol between a client (the CLI, later the TUI) and the daemon.
//!
//! Client and daemon exchange newline-delimited JSON over a Unix domain
//! socket. The client sends one [`Request`] per line, and the daemon answers
//! each with one [`Response`] line. A request is at most [`MAX_LINE_BYTES`]
//! bytes long, not counting its newline. A response has no limit.
//!
//! Every connection starts with a handshake: the client sends
//! `{"type":"hello","protocol":45}` and the daemon answers with `welcome`. Any
//! other command before that gets the `handshake_required` error. An error
//! never closes the connection, except one that ends a subscription.
//!
//! The answer to `wait` and to an accepted `stop_task` comes only when the task
//! has ended, and the daemon reads no other line of that connection until then.
//! A client that wants to interrupt the task meanwhile does so on a second
//! connection.
//!
//! `subscribe` follows the events of one project. A refused one, for a project
//! that does not exist or an `after` that is past the last event, gets an
//! error like any request, and the connection stays usable. An accepted one
//! takes over the connection: the daemon sends messages and reads no further
//! request, and the connection ends when the client closes it or the daemon
//! stops. A client that wants a request answered meanwhile, or another
//! project, uses another connection. The messages come in this order.
//!
//! 1. Without `after`, a `snapshot` with the sequence number of the last event
//!    and every task as of it.
//! 2. Every `event` after that sequence number, or after `after`, in order. Each
//!    carries its own sequence number, so none is missed or repeated.
//! 3. A `slots` message after the snapshot and after each batch of events that
//!    changed the slots. With `after` and no event to catch up on, it comes
//!    first. The `used` of a `slots` message can be ahead of the events that
//!    came before it, and a new `max_parallel` shows with the next event.
//! 4. An `activity` message after these for each task whose agent or check does
//!    something else than the client knows, at most once a second. The snapshot has
//!    the activity too. An event that changes the state of a task or its check ends
//!    what was known. Activities are no events, so they have no sequence number and
//!    are not repeated: a client that resumes gets those of now.
//!
//! The daemon keeps nothing for a client, so a client that reads slowly delays
//! only its own connection. One that lost the connection subscribes again with
//! `after` set to the last sequence number it received and gets exactly the
//! events it missed. If the daemon cannot read the events, it sends one
//! `request_failed` error and closes the connection, and the client resumes
//! the same way.
//!
//! `attach` gives a client the terminal of an interactive agent. A refused one
//! gets an error, and the connection stays usable. While the task is queued, there
//! is no answer. An accepted one takes over the connection.
//!
//! - The daemon sends `session_resized` and `session_output` messages from the
//!   start of the session, in order, and goes on with new ones. The first one
//!   comes when the agent is about to start, and is the size. A client that feeds
//!   all of them to a terminal emulator has the same screen as every other client.
//!   `session_ended` is the last message, and the daemon then closes the
//!   connection. The task has left Running by then. It is the only message if the
//!   agent was never started, for example because setup failed.
//! - The client sends [`SessionInput`] messages, which have no answer. A line that
//!   is not one ends the connection.
//! - Closing the connection detaches the client. The agent goes on.
//!
//! `finish_session` ends a session as if the agent had exited well, and
//! `show_changes` says what the agent has changed so far. Both are requests of their
//! own, for a second connection. A client that shows the changes asks again and
//! again, and the daemon decides how often it looks at the worktree.
//!
//! `watch_usage` takes over the connection as well. The daemon sends a `usage` message
//! with what it knows, and another one each time that this changes. It finds out the
//! usage only while a client watches.
//!
//! The bytes of a terminal need not be UTF-8, so they are sent as Base64.
//!
//! The handshake messages (`hello`, `welcome` and the `version_mismatch`
//! error) must stay readable by every protocol version, because they are what
//! two versions use to find out that they differ. Change them never. Change
//! [`PROTOCOL_VERSION`] for everything else.
//!
//! The wire format is stable: the golden file
//! `tests/golden/protocol.jsonl` fixes the JSON of every message, so changing
//! it fails a test. Change [`PROTOCOL_VERSION`] when the change is not
//! backward compatible.
//!
//! This module has no I/O. [`Session`] turns one line into one [`Reply`], so
//! the protocol is testable without a socket.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::VERSION;
use crate::activity::Activity;
use crate::changes::ChangesSoFar;
use crate::engine::{Command, Engine};
use crate::event::{IssueOpened, PullRequest, RecordedEvent, Verdict};
use crate::fix::{Fault, FixPlan};
use crate::issue::{Issue, NamedIssue, OpenIssues};
use crate::limit::GateLimit;
use crate::note_issue::IssueDraft;
use crate::pattern::PathPattern;
use crate::project::ProjectName;
use crate::pull_request::{MergeMethod, MergePlan, MergeTarget, Plan, Target};
use crate::status::{TaskDetails, TaskReport};
use crate::subscription::{Slots, Subscription, TaskOverview};
use crate::task::{Task, TaskId, TaskTitle};
use crate::terminal::{Attachment, TerminalSize};
use crate::usage::{Usage, Watcher};
use crate::worktree::{Cleaned, DropOutcome, Dropped, Outcome};

/// The version of this protocol. The handshake fails if the two sides differ.
pub const PROTOCOL_VERSION: u32 = 45;

/// The longest line, in bytes without the newline, that the daemon reads. A
/// longer line is discarded and answered with [`ErrorCode::LineTooLong`].
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// A message from a client to the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// The handshake. It must be the first message of a connection.
    Hello {
        /// The protocol version the client speaks.
        protocol: u32,
    },
    /// Asks whether the daemon is alive. It answers [`Response::Pong`].
    Ping,
    /// Creates a task. It answers [`Response::Task`] without waiting for it.
    Run {
        /// The project to run the task in.
        project: ProjectName,
        /// The branch to create for the task. If it is missing, the daemon chooses a
        /// free name after the title of the issue, or names the branch after the ID of
        /// the task if there is no issue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// The name of a configured agent, or the default one if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// The files that the task is expected to change. A change of another one
        /// makes its risk high. Nothing is judged if it is missing or empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scope: Vec<PathPattern>,
        /// What the user wrote.
        prompt: String,
        /// The issue that the user started the task from, as they read it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issue: Option<Issue>,
        /// The title of the pull request and the commits, or the first line of the
        /// prompt if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<TaskTitle>,
    },
    /// Creates a task whose agent the user talks to on a terminal. It answers
    /// [`Response::Task`] without waiting for it. [`Request::Attach`] gives access
    /// to the terminal.
    RunInteractive {
        /// The project to run the task in.
        project: ProjectName,
        /// The branch to create for the task. If it is missing, the daemon chooses a
        /// free name after the title of the issue, or names the branch after the ID of
        /// the task if there is no issue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// The name of a configured agent, or the default one if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// The same as for [`Request::Run`].
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        scope: Vec<PathPattern>,
        /// What the user wrote, or nothing if the agent starts without it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// The issue that the user started the task from, as they read it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issue: Option<Issue>,
        /// The title of the pull request and the commits, or the first line of the
        /// prompt if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<TaskTitle>,
    },
    /// Shows the terminal of an interactive agent and takes over the connection.
    /// It answers with the messages described in the module documentation, or with
    /// an error if it is refused.
    Attach {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The size that the terminal gets.
        #[serde(flatten)]
        size: TerminalSize,
    },
    /// Ends the session of an interactive agent that runs. What the agent left is
    /// committed and checked, as after an agent that exited with code 0. It answers
    /// [`Response::FinishRequested`] without waiting for that, and is refused if no
    /// session runs.
    FinishSession {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Asks what an interactive agent has changed since its session started, with and
    /// without a commit. It answers [`Response::Changes`], and is refused if no session
    /// runs and the gates after it do not run either.
    ShowChanges {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The `computation` of the last answer in this session.
        known: Option<u64>,
    },
    /// Waits until a task has ended. It answers [`Response::Task`] then.
    Wait {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Interrupts an active task and cancels a queued one. It answers
    /// [`Response::InterruptRequested`].
    Interrupt {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Stops an active task and waits until it has ended. It answers
    /// [`Response::Task`] then. It is refused if the task is queued or has
    /// ended.
    StopTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Lists the tasks of a project. It answers [`Response::Tasks`].
    ListTasks {
        /// The project of the tasks.
        project: ProjectName,
    },
    /// Asks for the results of a task. It answers [`Response::TaskDetails`].
    ShowTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Removes the worktree of a finished task, and its branch if that is
    /// merged, or cancels a queued task. It answers [`Response::TaskCleaned`].
    CleanTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Gives up a task that is queued or has ended: removes its worktree and keeps
    /// its branch, with what was not committed yet. It answers
    /// [`Response::TaskDropped`].
    DropTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// Why, if the user wrote it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Approves or rejects a task that needs review. It answers
    /// [`Response::Task`] with the task as it is then.
    DecideTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// What the person decided.
        verdict: Verdict,
    },
    /// Runs the checks of a task that has ended again, on the commit that was
    /// checked, and returns at once. It answers [`Response::Task`] with the task
    /// as it is then, which is Verifying. It is refused, and changes nothing, if
    /// the task cannot be rechecked.
    RecheckTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The new limits of the gates that did not finish in the last run, for this
        /// task only. If there are any, only the checks without a result in that run
        /// run again, and the others keep theirs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        more_time: Vec<GateLimit>,
    },
    /// Runs the agent of a task that failed, ended in an error, or was dropped
    /// again, in the worktree of the task, and returns at once. It answers [`Response::Task`]
    /// with the task as it is then, which is Preparing or Queued. It is refused,
    /// and changes nothing, if the task cannot be retried.
    RetryTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// What the user adds. The agent gets it after everything that they asked for
        /// before. If missing, it gets only what they wrote when they created the task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// The name of the agent, or the agent of the last run if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Asks what [`Request::FixTask`] would do for a task. Asks GitHub about its pull
    /// request and starts nothing. It answers [`Response::FixPlan`], or with an error if
    /// nothing is wrong that the agent can fix.
    PlanFix {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Runs the agent of a task again to fix what is wrong with it or with its pull
    /// request, and returns at once. Sent only after the user has confirmed `faults`, and
    /// refused if something else is wrong by now. It answers [`Response::Task`] with the
    /// task as it is then, which is Preparing or Queued.
    FixTask {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// What is wrong, from [`Response::FixPlan`].
        faults: Vec<Fault>,
        /// What the agent is told: the text of the plan, or what the user made of it.
        prompt: String,
        /// The name of the agent, or the agent of the last run if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Asks GitHub for the open issues of the repository. It answers
    /// [`Response::OpenIssues`], or with what is missing.
    ListIssues {
        /// The project of the repository.
        project: ProjectName,
    },
    /// Asks GitHub for one issue of the repository, open or closed, also if it is too old
    /// for [`Request::ListIssues`]. It answers [`Response::Issue`], or with why there is
    /// none.
    ReadIssue {
        /// The project of the repository.
        project: ProjectName,
        /// The number of the issue.
        number: u64,
    },
    /// Starts a conversation with the agent about a task that has stopped, in the
    /// worktree of the task, also if every slot is in use. It answers
    /// [`Response::Task`] with the task, which is then Running, and
    /// [`Request::Attach`] gives access to the terminal. It is refused, and changes
    /// nothing, if the task has not stopped or is cleaned, or if its agent cannot run
    /// interactively.
    StartConversation {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Asks what [`Request::OpenPullRequest`] would do for a task. Asks GitHub and
    /// changes nothing. It answers [`Response::PullRequestPlan`], or with what is
    /// missing.
    PlanPullRequest {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Pushes the checked commit of a Passed task, and opens a pull request unless
    /// the branch has an open one. Sent only after the user has confirmed `target` or
    /// asked for the push with a command that prints it, and refused if the push would
    /// go elsewhere by now. It answers
    /// [`Response::PullRequest`]. After a failure it can be sent again.
    OpenPullRequest {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The target of the [`Plan`] that the user saw.
        target: Target,
        /// The title of a new pull request.
        title: String,
        /// Whether a new pull request is a draft.
        draft: bool,
    },
    /// Asks what [`Request::MergePullRequest`] would do for a task. Asks GitHub and
    /// changes nothing there. It answers [`Response::MergePlan`], or with why the pull
    /// request cannot be merged now.
    PlanMerge {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
    },
    /// Merges the pull request of a Passed task on GitHub. Sent only after the user has
    /// confirmed `target` or asked for the merge with a command that prints it, and
    /// refused if something else would be merged by now. It answers [`Response::Task`],
    /// with the task closed as merged if GitHub said already that it is. After a failure
    /// it can be sent again.
    MergePullRequest {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The target of the [`MergePlan`] that the user saw.
        target: MergeTarget,
        /// One of the methods of the [`MergePlan`].
        method: MergeMethod,
    },
    /// Closes the pull request of a task on GitHub without a merge. The branch and the
    /// task stay. Sent only when the user asks for it, and refused if `number` is not the
    /// pull request of the task. It answers [`Response::Task`]. After a failure it can be
    /// sent again.
    ClosePullRequest {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The number of the pull request that the user saw.
        number: u64,
        /// Why, if the user said so. It becomes a comment on the pull request, which stays
        /// open if that cannot be written.
        reason: Option<String>,
    },
    /// Drafts an issue on GitHub from the note that the agent of a task left. Asks
    /// nobody and changes nothing. It answers [`Response::IssueDraft`], or with what is
    /// missing.
    DraftIssue {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The run whose note it is from, or the last run with a note that has no
        /// issue if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Opens an issue on GitHub from a note. Sent only after the user has seen the
    /// repository, the title, and the whole text, and refused if the note has an
    /// issue or the repository is another one by now. It answers
    /// [`Response::IssueOpened`].
    OpenIssue {
        /// The project of the task.
        project: ProjectName,
        /// The ID of the task.
        task: TaskId,
        /// The [`IssueDraft`] as the user confirmed it. Its title and text are sent
        /// as they are.
        #[serde(flatten)]
        confirmed: IssueDraft,
    },
    /// Follows the events of a project and takes over the connection. It
    /// answers with the messages described in the module documentation, or
    /// with an error if it is refused.
    Subscribe {
        /// The project to follow.
        project: ProjectName,
        /// The sequence number of the last event the client has. The first
        /// message is then the next event, and there is no snapshot. Without
        /// it, the first message is the snapshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u64>,
    },
    /// Follows how much of the plan of Claude Code is used, and takes over the
    /// connection. It answers with [`Response::Usage`], again and again.
    WatchUsage,
    /// Asks Claude Code for the usage now. It answers [`Response::RefreshRequested`]
    /// without waiting for it. Those who watch get what comes of it. Nothing happens if
    /// it is being asked already, or if no client watches.
    RefreshUsage,
    /// Deletes the logs of one closed task, or of all of them. It answers
    /// [`Response::LogsDeleted`].
    DeleteLogs {
        /// The project of the tasks.
        project: ProjectName,
        /// The ID of the task, or every closed task of the project if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
    },
    /// Makes nook forget a project, whose repository and data stay. It is
    /// refused while a task is queued or active. It answers
    /// [`Response::ProjectRemoved`].
    RemoveProject {
        /// The project to remove.
        project: ProjectName,
    },
}

impl Request {
    /// The `type` of every request, so an unknown `type` can be told apart
    /// from a known one with the wrong fields.
    const TYPES: [&'static str; 34] = [
        "hello",
        "ping",
        "run",
        "run_interactive",
        "attach",
        "finish_session",
        "show_changes",
        "wait",
        "interrupt",
        "stop_task",
        "list_tasks",
        "show_task",
        "clean_task",
        "drop_task",
        "decide_task",
        "recheck_task",
        "retry_task",
        "plan_fix",
        "fix_task",
        "list_issues",
        "read_issue",
        "plan_pull_request",
        "open_pull_request",
        "plan_merge",
        "merge_pull_request",
        "close_pull_request",
        "draft_issue",
        "open_issue",
        "start_conversation",
        "subscribe",
        "watch_usage",
        "refresh_usage",
        "delete_logs",
        "remove_project",
    ];
}

/// A message from a client that [`Request::Attach`] attached to a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionInput {
    /// Types on the terminal.
    Input {
        /// What is typed. A message has to fit into [`MAX_LINE_BYTES`].
        #[serde(with = "base64_text")]
        bytes: Vec<u8>,
    },
    /// Gives the terminal another size.
    Resize(TerminalSize),
}

/// Stores bytes as Base64 text.
pub(crate) mod base64_text {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub(crate) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(D::Error::custom)
    }
}

/// A message from the daemon to a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    /// The answer to a successful handshake.
    Welcome {
        /// The protocol version the daemon speaks.
        protocol: u32,
        /// The version of nook the daemon runs.
        version: String,
    },
    /// The answer to [`Request::Ping`].
    Pong,
    /// The task that [`Request::Run`] or [`Request::RunInteractive`] created,
    /// [`Request::Wait`] waited for, [`Request::StopTask`] stopped,
    /// [`Request::DecideTask`] decided about, [`Request::RecheckTask`] or
    /// [`Request::RetryTask`] started again, or whose pull request
    /// [`Request::MergePullRequest`] merged or [`Request::ClosePullRequest`] closed.
    Task(TaskReport),
    /// The answer to [`Request::Interrupt`]. The task may still be stopping, or
    /// may have ended before the request.
    InterruptRequested,
    /// The answer to [`Request::FinishSession`]. The agent may still be stopping.
    FinishRequested,
    /// The answer to [`Request::ShowChanges`].
    Changes {
        /// How often the daemon has computed the changes in this session.
        computation: u64,
        /// The changes, or `None` if they are still those that the client knows.
        changes: Option<ChangesSoFar>,
    },
    /// The answer to [`Request::ListTasks`].
    Tasks {
        /// Every task of the project, ordered by ID.
        tasks: Vec<TaskReport>,
    },
    /// The answer to [`Request::ShowTask`].
    TaskDetails(Box<TaskDetails>),
    /// The answer to [`Request::CleanTask`].
    TaskCleaned {
        /// The task after it became Cleaned.
        task: Box<TaskReport>,
        /// The worktree directory that was recorded for the task.
        worktree: PathBuf,
        /// What happened to the worktree and the branch.
        outcome: Outcome,
    },
    /// The answer to [`Request::ListIssues`].
    OpenIssues(OpenIssues),
    /// The answer to [`Request::ReadIssue`].
    Issue(NamedIssue),
    /// The answer to [`Request::DropTask`].
    TaskDropped {
        /// The task after it became Dropped.
        task: Box<TaskReport>,
        /// The worktree directory that was recorded for the task.
        worktree: PathBuf,
        /// What happened to the worktree.
        outcome: DropOutcome,
    },
    /// The answer to [`Request::PlanFix`].
    FixPlan(Box<FixPlan>),
    /// The answer to [`Request::PlanPullRequest`].
    PullRequestPlan(Box<Plan>),
    /// The answer to [`Request::OpenPullRequest`].
    PullRequest {
        /// The task.
        task: TaskReport,
        /// The pull request that has its changes now.
        pull_request: Box<PullRequest>,
    },
    /// The answer to [`Request::PlanMerge`].
    MergePlan(Box<MergePlan>),
    /// The answer to [`Request::DraftIssue`].
    IssueDraft(Box<IssueDraft>),
    /// The answer to [`Request::OpenIssue`]: the issue, which is recorded with the
    /// task.
    IssueOpened(IssueOpened),
    /// The answer to [`Request::DeleteLogs`].
    LogsDeleted {
        /// The tasks whose logs were deleted, ordered by ID. A task that had no
        /// logs is not among them.
        tasks: Vec<TaskId>,
    },
    /// The answer to [`Request::RemoveProject`].
    ProjectRemoved,
    /// The first message of a subscription that starts without `after`.
    Snapshot {
        /// The sequence number of the last event the tasks are derived from,
        /// or 0 if there is none. The events that follow come after it.
        seq: u64,
        /// Every task of the project, ordered by ID.
        tasks: Vec<TaskOverview>,
    },
    /// An event of a subscription.
    Event(Box<RecordedEvent>),
    /// The slots of the project, in a subscription.
    Slots(Slots),
    /// What the agent or the check of a task does now, in a subscription.
    Activity {
        /// The task.
        task: TaskId,
        /// What it does.
        activity: Activity,
    },
    /// The usage, for a client that sent [`Request::WatchUsage`].
    Usage(Usage),
    /// The answer to [`Request::RefreshUsage`].
    RefreshRequested,
    /// The terminal of a session got this size, after the output before it.
    SessionResized(TerminalSize),
    /// The agent printed something on the terminal of a session.
    SessionOutput {
        /// What it printed. A character or an escape sequence can go on in the next
        /// message.
        #[serde(with = "base64_text")]
        bytes: Vec<u8>,
    },
    /// The session has ended. The last message of a connection that is attached.
    SessionEnded,
    /// The request failed. The connection stays open, unless a subscription
    /// failed.
    Error {
        /// What went wrong. Clients match on this and never on `message`.
        #[serde(flatten)]
        code: ErrorCode,
        /// A sentence for a person. Its wording may change.
        message: String,
    },
}

impl From<Task> for Response {
    fn from(task: Task) -> Self {
        Self::Task(task.into())
    }
}

impl From<Cleaned> for Response {
    fn from(cleaned: Cleaned) -> Self {
        Self::TaskCleaned {
            worktree: cleaned.task.worktree.clone(),
            task: Box::new(cleaned.task.into()),
            outcome: cleaned.outcome,
        }
    }
}

impl From<Dropped> for Response {
    fn from(dropped: Dropped) -> Self {
        Self::TaskDropped {
            worktree: dropped.task.worktree.clone(),
            task: Box::new(dropped.task.into()),
            outcome: dropped.outcome,
        }
    }
}

impl From<Plan> for Response {
    fn from(plan: Plan) -> Self {
        Self::PullRequestPlan(Box::new(plan))
    }
}

impl From<(Task, PullRequest)> for Response {
    fn from((task, pull_request): (Task, PullRequest)) -> Self {
        Self::PullRequest {
            task: task.into(),
            pull_request: Box::new(pull_request),
        }
    }
}

impl Response {
    /// An error response.
    #[must_use]
    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
        }
    }

    /// Whether the daemon stops after it sends this response.
    ///
    /// A daemon with no active task stops after it answers a version
    /// mismatch, so a client of another version can start its own.
    #[must_use]
    pub fn stops_the_daemon(&self) -> bool {
        matches!(
            self,
            Self::Error {
                code: ErrorCode::VersionMismatch {
                    active_tasks: 0,
                    ..
                },
                ..
            }
        )
    }

    /// The answer to a line longer than [`MAX_LINE_BYTES`].
    #[must_use]
    pub fn line_too_long() -> Self {
        Self::error(
            ErrorCode::LineTooLong,
            format!("a line may be at most {MAX_LINE_BYTES} bytes long"),
        )
    }
}

/// Why a request failed. The codes are part of the wire format and never
/// change. On the wire the variant is the `code` field, and its data sits
/// next to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ErrorCode {
    /// The line is not valid JSON.
    InvalidJson,
    /// The line is JSON, but not a valid request: it has no `type`, or a
    /// field is missing or has the wrong type.
    InvalidRequest,
    /// The `type` names no command.
    UnknownCommand,
    /// A command other than `hello` came before the handshake.
    HandshakeRequired,
    /// The line is longer than [`MAX_LINE_BYTES`].
    LineTooLong,
    /// The request is valid, but the daemon could not do what it asks.
    RequestFailed,
    /// The client speaks another protocol version than the daemon.
    VersionMismatch {
        /// The version the daemon speaks.
        daemon_protocol: u32,
        /// The version the client sent.
        client_protocol: u32,
        /// The number of active tasks (Preparing, Running, or Verifying).
        /// With none, the daemon stops after it sends this error.
        active_tasks: u32,
    },
}

/// Parses one line, without its newline, into a request. The error is the
/// response to send back.
fn parse_request(line: &[u8]) -> Result<Request, Response> {
    let value: Value = serde_json::from_slice(line)
        .map_err(|error| Response::error(ErrorCode::InvalidJson, error.to_string()))?;
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return Err(Response::error(
            ErrorCode::InvalidRequest,
            "a request is a JSON object with a string \"type\"",
        ));
    };
    if !Request::TYPES.contains(&kind) {
        return Err(Response::error(
            ErrorCode::UnknownCommand,
            format!("unknown command {kind:?}"),
        ));
    }
    let kind = kind.to_owned();
    serde_json::from_value(value).map_err(|error| {
        Response::error(
            ErrorCode::InvalidRequest,
            format!("invalid {kind:?} request: {error}"),
        )
    })
}

/// What to do about one line of a connection.
#[derive(Debug)]
pub enum Reply {
    /// Write this response and read the next line.
    One(Response),
    /// Send the messages of this subscription from now on, and read no more
    /// requests.
    Subscription(Subscription),
    /// Send the usage from now on, and read no more requests.
    Usage(Watcher),
    /// Connect the client with this session from now on.
    Session(Attachment),
}

/// The state of one connection: whether its handshake is done.
///
/// A session holds no I/O. Feed it the lines of a connection in order and
/// act on the replies.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Waiting for `hello`. Every other command is refused.
    #[default]
    AwaitingHello,
    /// The handshake succeeded; commands go to the [`Engine`].
    Ready,
}

impl Session {
    /// A session for a new connection.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Handles one line, without its newline, and returns the reply.
    ///
    /// A failed request changes nothing: the session stays as it was and
    /// accepts the next line.
    #[expect(clippy::too_many_lines, reason = "it has one arm for each request")]
    pub async fn handle_line(&mut self, engine: &Engine, line: &[u8]) -> Reply {
        let request = match parse_request(line) {
            Ok(request) => request,
            Err(response) => return Reply::One(response),
        };
        let command = match request {
            Request::Hello { protocol } => return Reply::One(self.hello(engine, protocol)),
            Request::Subscribe { project, after } => {
                return self.subscribe(engine, project, after).await;
            }
            Request::Attach {
                project,
                task,
                size,
            } => return self.attach(engine, project, task, size).await,
            Request::WatchUsage => {
                return match self {
                    Self::Ready => Reply::Usage(engine.watch_usage()),
                    Self::AwaitingHello => Reply::One(handshake_required()),
                };
            }
            Request::RefreshUsage => Command::RefreshUsage,
            Request::Ping => Command::Ping,
            Request::Run {
                project,
                branch,
                agent,
                scope,
                prompt,
                issue,
                title,
            } => Command::Run {
                project,
                branch,
                agent,
                scope,
                prompt,
                issue,
                title,
            },
            Request::RunInteractive {
                project,
                branch,
                agent,
                scope,
                prompt,
                issue,
                title,
            } => Command::RunInteractive {
                project,
                branch,
                agent,
                scope,
                prompt,
                issue,
                title,
            },
            Request::Wait { project, task } => Command::Wait { project, task },
            Request::FinishSession { project, task } => Command::FinishSession { project, task },
            Request::ShowChanges {
                project,
                task,
                known,
            } => Command::ShowChanges {
                project,
                task,
                known,
            },
            Request::Interrupt { project, task } => Command::Interrupt { project, task },
            Request::StopTask { project, task } => Command::StopTask { project, task },
            Request::ListTasks { project } => Command::ListTasks { project },
            Request::ShowTask { project, task } => Command::ShowTask { project, task },
            Request::CleanTask { project, task } => Command::CleanTask { project, task },
            Request::DropTask {
                project,
                task,
                note,
            } => Command::DropTask {
                project,
                task,
                note,
            },
            Request::DecideTask {
                project,
                task,
                verdict,
            } => Command::DecideTask {
                project,
                task,
                verdict,
            },
            Request::RecheckTask {
                project,
                task,
                more_time,
            } => Command::RecheckTask {
                project,
                task,
                more_time,
            },
            Request::RetryTask {
                project,
                task,
                prompt,
                agent,
            } => Command::RetryTask {
                project,
                task,
                prompt,
                agent,
            },
            Request::PlanFix { project, task } => Command::PlanFix { project, task },
            Request::FixTask {
                project,
                task,
                faults,
                prompt,
                agent,
            } => Command::FixTask {
                project,
                task,
                faults,
                prompt,
                agent,
            },
            Request::ListIssues { project } => Command::ListIssues { project },
            Request::ReadIssue { project, number } => Command::ReadIssue { project, number },
            Request::PlanPullRequest { project, task } => {
                Command::PlanPullRequest { project, task }
            }
            Request::OpenPullRequest {
                project,
                task,
                target,
                title,
                draft,
            } => Command::OpenPullRequest {
                project,
                task,
                target,
                title,
                draft,
            },
            Request::PlanMerge { project, task } => Command::PlanMerge { project, task },
            Request::MergePullRequest {
                project,
                task,
                target,
                method,
            } => Command::MergePullRequest {
                project,
                task,
                target,
                method,
            },
            Request::ClosePullRequest {
                project,
                task,
                number,
                reason,
            } => Command::ClosePullRequest {
                project,
                task,
                number,
                reason,
            },
            Request::DraftIssue { project, task, run } => {
                Command::DraftIssue { project, task, run }
            }
            Request::OpenIssue {
                project,
                task,
                confirmed,
            } => Command::OpenIssue {
                project,
                task,
                confirmed,
            },
            Request::StartConversation { project, task } => {
                Command::StartConversation { project, task }
            }
            Request::DeleteLogs { project, task } => Command::DeleteLogs { project, task },
            Request::RemoveProject { project } => Command::RemoveProject { project },
        };
        Reply::One(self.command(engine, command).await)
    }

    /// Handles `hello`. A client that repeats it after a successful handshake
    /// gets `welcome` again.
    fn hello(&mut self, engine: &Engine, client_protocol: u32) -> Response {
        if client_protocol != PROTOCOL_VERSION {
            return Response::error(
                ErrorCode::VersionMismatch {
                    daemon_protocol: PROTOCOL_VERSION,
                    client_protocol,
                    active_tasks: engine.active_tasks(),
                },
                format!(
                    "the daemon speaks protocol {PROTOCOL_VERSION}, \
                     but the client speaks protocol {client_protocol}"
                ),
            );
        }
        *self = Self::Ready;
        Response::Welcome {
            protocol: PROTOCOL_VERSION,
            version: VERSION.to_owned(),
        }
    }

    /// Runs `command` on the engine, once the handshake is done.
    async fn command(self, engine: &Engine, command: Command) -> Response {
        match self {
            Self::Ready => engine.handle(command).await,
            Self::AwaitingHello => handshake_required(),
        }
    }

    /// Starts a subscription, once the handshake is done.
    async fn subscribe(self, engine: &Engine, project: ProjectName, after: Option<u64>) -> Reply {
        match self {
            Self::Ready => match engine.subscribe(project, after).await {
                Ok(subscription) => Reply::Subscription(subscription),
                Err(response) => Reply::One(response),
            },
            Self::AwaitingHello => Reply::One(handshake_required()),
        }
    }

    /// Attaches the client to a session, once the handshake is done.
    async fn attach(
        self,
        engine: &Engine,
        project: ProjectName,
        task: TaskId,
        size: TerminalSize,
    ) -> Reply {
        match self {
            Self::Ready => match engine.attach(project, task, size).await {
                Ok(attachment) => Reply::Session(attachment),
                Err(response) => Reply::One(response),
            },
            Self::AwaitingHello => Reply::One(handshake_required()),
        }
    }
}

fn handshake_required() -> Response {
    Response::error(
        ErrorCode::HandshakeRequired,
        "send {\"type\":\"hello\",\"protocol\":N} before any other command",
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::{NonZeroU16, NonZeroUsize};
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::assert_golden;

    use super::{
        ErrorCode, PROTOCOL_VERSION, Reply, Request, Response, Session, SessionInput, TaskDetails,
        TaskId, TaskReport, TerminalSize, VERSION, parse_request,
    };
    use crate::activity::Activity;
    use crate::changes::{Change, ChangesSoFar, Content, FileSoFar};
    use crate::config::{Agent, ConfigFile, Gate, OnFail, Protect, RiskLevel, RiskRule, Worktree};
    use crate::engine::Engine;
    use crate::event::{
        AgentNote, AgentPrompted, CheckOutcome, CheckResult, CheckStarted, CheckWaiting,
        ChecksPlanned, CommitRecorded, ConfigRecorded, CopiedFile, Decider, Decision, DiffSummary,
        Event, FileChange, IssueOpened, MatchedRiskRule, NoteIssue, OtherTask, PlannedCheck,
        ProcessGroupStarted, PullRequest, PushFailed, RecordedEvent, RefChange, RefsChanged, Retry,
        Risk, SharedLink, Signal, SignalKind, SignalsFound, StateChanged, Subject, TaskCreated,
        Verdict, WorktreeCreated, WorktreePrepared,
    };
    use crate::fix::{Fault, FaultReport, FixPlan};
    use crate::issue::{Issue, NamedIssue, OpenIssue, OpenIssues};
    use crate::limit::GateLimit;
    use crate::note::LastMessage;
    use crate::note_issue::IssueDraft;
    use crate::pull_request::{
        Comment, Conflict, MergeMethod, MergePlan, MergeTarget, Mergeability, Plan,
        PullRequestCheck, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
        PullRequestUnreachable, Review, ReviewVerdict, Rules, Target,
    };
    use crate::status::{AgentReport, CheckReport, StepLog, UnfinishedCheck, UnfinishedState};
    use crate::subscription::{Slots, TaskOverview};
    use crate::task::TaskState;
    use crate::usage::{Answer, Finding, Limit, LimitKind, Report, Usage};
    use crate::worktree::{DropOutcome, KeptBecause, Outcome};

    fn sample_retry(prompt: Option<&str>, agent: Option<&str>) -> Request {
        Request::RetryTask {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            prompt: prompt.map(str::to_owned),
            agent: agent.map(str::to_owned),
        }
    }

    /// One of every request. Add a sample when a variant is added.
    fn sample_requests() -> Vec<Request> {
        vec![
            Request::Hello {
                protocol: PROTOCOL_VERSION,
            },
            Request::Ping,
            Request::Run {
                project: "app".parse().unwrap(),
                branch: Some("feature/x".to_owned()),
                agent: Some("plain".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                prompt: "fix \"it\"\nnow".to_owned(),
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
            },
            Request::RunInteractive {
                project: "app".parse().unwrap(),
                branch: Some("feature/x".to_owned()),
                agent: Some("plain".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                prompt: Some("fix it".to_owned()),
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
            },
            Request::RunInteractive {
                project: "app".parse().unwrap(),
                branch: None,
                agent: None,
                scope: Vec::new(),
                prompt: None,
                issue: None,
                title: None,
            },
            Request::Attach {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                size: sample_size(),
            },
            Request::Wait {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::FinishSession {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::ShowChanges {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                known: Some(4),
            },
            Request::Interrupt {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::StopTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::ListTasks {
                project: "app".parse().unwrap(),
            },
            Request::ShowTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::CleanTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::DropTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                note: None,
            },
            Request::DropTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                note: Some("superseded by task 9".to_owned()),
            },
            Request::DecideTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                verdict: Verdict::Approved { reason: None },
            },
            Request::DecideTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                verdict: Verdict::Approved {
                    reason: Some("the empty change is intended".to_owned()),
                },
            },
            Request::DecideTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                verdict: Verdict::Rejected {
                    reason: "the change is wrong".to_owned(),
                },
            },
            Request::RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                more_time: Vec::new(),
            },
            Request::RecheckTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                more_time: vec![GateLimit {
                    name: "mutants".to_owned(),
                    timeout: Duration::from_mins(90),
                }],
            },
            sample_retry(None, None),
            sample_retry(Some("fix the lint"), Some("plain")),
            Request::PlanFix {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::FixTask {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                faults: sample_faults(),
                prompt: "Fix it.".to_owned(),
                agent: None,
            },
            Request::ListIssues {
                project: "app".parse().unwrap(),
            },
            Request::ReadIssue {
                project: "app".parse().unwrap(),
                number: 52,
            },
            Request::PlanPullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::OpenPullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                target: sample_target(None),
                title: "Fix it".to_owned(),
                draft: true,
            },
            Request::PlanMerge {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::MergePullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                target: sample_merge_target(),
                method: MergeMethod::Squash,
            },
            Request::ClosePullRequest {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                number: 40,
                reason: Some("Another way is better".to_owned()),
            },
            Request::DraftIssue {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: None,
            },
            Request::DraftIssue {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                run: Some(2),
            },
            Request::OpenIssue {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
                confirmed: sample_draft(),
            },
            Request::StartConversation {
                project: "app".parse().unwrap(),
                task: TaskId::new(7).unwrap(),
            },
            Request::Subscribe {
                project: "app".parse().unwrap(),
                after: None,
            },
            Request::Subscribe {
                project: "app".parse().unwrap(),
                after: Some(41),
            },
            Request::WatchUsage,
            Request::RefreshUsage,
            Request::DeleteLogs {
                project: "app".parse().unwrap(),
                task: Some(TaskId::new(7).unwrap()),
            },
            Request::DeleteLogs {
                project: "app".parse().unwrap(),
                task: None,
            },
            Request::RemoveProject {
                project: "app".parse().unwrap(),
            },
        ]
    }

    fn sample_usage(finding: Finding) -> Response {
        Response::Usage(Usage {
            asking: false,
            answer: Some(Answer {
                at: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
                finding,
            }),
        })
    }

    fn sample_size() -> TerminalSize {
        TerminalSize {
            rows: NonZeroU16::new(24).unwrap(),
            cols: NonZeroU16::new(80).unwrap(),
        }
    }

    /// One of every message of a client that is attached to a session.
    fn sample_session_inputs() -> Vec<SessionInput> {
        vec![
            SessionInput::Input {
                bytes: b"\xff\x00\r".to_vec(),
            },
            SessionInput::Resize(sample_size()),
        ]
    }

    fn sample_task() -> TaskReport {
        TaskReport {
            id: TaskId::new(7).unwrap(),
            branch: "nook/7".to_owned(),
            state: TaskState::Failed,
            reason: "checks failed: \"test\" exited with code 1".to_owned(),
            waiting_check: None,
            activity: None,
        }
    }

    fn sample_activity() -> Activity {
        Activity {
            last_output: Some(UNIX_EPOCH + Duration::from_millis(1_700_000_000_789)),
            waits_for_user: true,
        }
    }

    fn sample_waiting(project: Option<&str>) -> CheckWaiting {
        CheckWaiting {
            name: "mutants".to_owned(),
            number: 2,
            total: 3,
            waits_for: OtherTask {
                project: project.map(|name| name.parse().unwrap()),
                task: TaskId::new(19).unwrap(),
            },
        }
    }

    fn sample_cleaned(outcome: Outcome) -> Response {
        Response::TaskCleaned {
            task: Box::new(TaskReport {
                state: TaskState::Cleaned,
                reason: outcome.to_string(),
                ..sample_task()
            }),
            worktree: "/n/worktrees/app/nook-7".into(),
            outcome,
        }
    }

    fn sample_dropped(outcome: DropOutcome) -> Response {
        Response::TaskDropped {
            task: Box::new(TaskReport {
                state: TaskState::Dropped,
                reason: "superseded by task 9".to_owned(),
                ..sample_task()
            }),
            worktree: "/n/worktrees/app/nook-7".into(),
            outcome,
        }
    }

    /// One signal without a subject and one with each subject.
    fn sample_signals() -> Vec<Signal> {
        let subjects = [
            None,
            Some(Subject::File {
                path: "src/lib.rs".to_owned(),
                line: Some(12),
            }),
            Some(Subject::File {
                path: "src/lib.rs".to_owned(),
                line: None,
            }),
            Some(Subject::Check {
                name: "test".to_owned(),
            }),
            Some(Subject::Ref {
                name: "refs/heads/main".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            }),
            Some(Subject::Note { run: 2 }),
        ];
        subjects
            .map(|subject| Signal {
                kind: SignalKind::NothingChanged,
                subject,
                detail: "nothing changed compared to the base commit ba5e".to_owned(),
            })
            .to_vec()
    }

    fn sample_risk() -> Risk {
        Risk {
            level: RiskLevel::High,
            rules: vec![MatchedRiskRule {
                level: RiskLevel::High,
                reason: "dependency change".to_owned(),
                files: vec!["Cargo.lock".to_owned()],
            }],
        }
    }

    /// One of every fault.
    fn sample_faults() -> Vec<Fault> {
        vec![
            Fault::GateNotPassed {
                name: "lint".to_owned(),
            },
            Fault::Conflict {
                base: "main".to_owned(),
            },
            Fault::ChangesRequested {
                by: vec!["mika".to_owned()],
            },
            Fault::CheckFailed {
                name: "test".to_owned(),
            },
            Fault::Closed,
        ]
    }

    fn sample_note() -> AgentNote {
        AgentNote {
            text: "the docs\nare wrong".to_owned(),
            is_cut: false,
            is_complete: true,
        }
    }

    fn sample_issue_opened() -> IssueOpened {
        IssueOpened {
            run: 1,
            issue: NoteIssue {
                number: 61,
                url: "https://github.com/yournook/app/issues/61".to_owned(),
            },
        }
    }

    fn sample_draft() -> IssueDraft {
        IssueDraft {
            run: 1,
            repository: "yournook/app".to_owned(),
            title: "the docs".to_owned(),
            body: "the docs\nare wrong\n\n---\nFrom a note.\n".to_owned(),
        }
    }

    fn sample_details() -> TaskDetails {
        TaskDetails {
            task: sample_task(),
            worktree: "/n/worktrees/app/nook-7".into(),
            agent: Some("plain".to_owned()),
            scope: vec!["src/**".parse().unwrap()],
            interactive: true,
            prompt: Some("fix it".to_owned()),
            agent_prompt: Some("/skill fix it".to_owned()),
            agent_runs: vec![AgentReport {
                run: 1,
                agent: Some("plain".to_owned()),
                prompt: Some("fix it".to_owned()),
                agent_prompt: Some("/skill fix it".to_owned()),
                fix: sample_faults(),
                last_message: Some(LastMessage {
                    text: "done".to_owned(),
                    is_cut: true,
                }),
                note: Some(sample_note()),
                issue: Some(sample_issue_opened().issue),
            }],
            commit: Some("c0ffee".to_owned()),
            runs: 2,
            back_in_run: Some(1),
            checks: vec![
                CheckReport {
                    step: "check-1".to_owned(),
                    run: 1,
                    result: sample_result(),
                },
                CheckReport {
                    step: "run-2/check-1".to_owned(),
                    run: 2,
                    result: sample_result(),
                },
            ],
            unfinished_checks: sample_unfinished(),
            limits: vec![GateLimit {
                name: "mutants".to_owned(),
                timeout: Duration::from_mins(90),
            }],
            risk: Some(sample_risk()),
            signals: sample_signals(),
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict: Verdict::Rejected {
                    reason: "the change is wrong".to_owned(),
                },
            }),
            diff: Some(DiffSummary {
                base_commit: "ba5e".to_owned(),
                files: vec![FileChange {
                    path: "src/lib.rs".to_owned(),
                    added: Some(10),
                    deleted: Some(2),
                }],
            }),
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(sample_status()),
            pull_request_unreachable: Some(sample_unreachable()),
            push_failed: Some(sample_push_failed()),
            issue: Some(sample_issue()),
            logs: vec![
                StepLog {
                    step: "check-1".to_owned(),
                    run: 1,
                    name: "test".to_owned(),
                    ended: true,
                    stdout: "/n/projects/app/logs/7/check-1.stdout".into(),
                    stderr: "/n/projects/app/logs/7/check-1.stderr".into(),
                },
                StepLog {
                    step: "run-2/check-1".to_owned(),
                    run: 2,
                    name: "test".to_owned(),
                    ended: true,
                    stdout: "/n/projects/app/logs/7/run-2/check-1.stdout".into(),
                    stderr: "/n/projects/app/logs/7/run-2/check-1.stderr".into(),
                },
            ],
        }
    }

    /// One check in every state.
    fn sample_unfinished() -> Vec<UnfinishedCheck> {
        let states = [
            UnfinishedState::Running,
            UnfinishedState::Stopped,
            UnfinishedState::Waiting,
            UnfinishedState::ToCome,
            UnfinishedState::DidNotRun,
        ];
        let checks = states.into_iter().zip(2..);
        checks
            .map(|(state, number)| UnfinishedCheck {
                step: format!("run-2/check-{number}"),
                run: 2,
                name: format!("gate {number}"),
                state,
            })
            .collect()
    }

    fn sample_result() -> CheckResult {
        CheckResult {
            name: "test".to_owned(),
            on_fail: OnFail::Fail,
            outcome: CheckOutcome::Failed,
            exit_code: Some(1),
            duration: Duration::from_millis(1234),
            commit: "c0ffee".to_owned(),
            config_commit: "c0f1".to_owned(),
            env_hash: "e1".to_owned(),
            timeout: Some(Duration::from_secs(60)),
            taken_from: Some(1),
        }
    }

    fn sample_config() -> ConfigRecorded {
        ConfigRecorded {
            config_commit: "c0f1".to_owned(),
            max_parallel: NonZeroUsize::MIN,
            agents: vec![Agent {
                name: "plain".to_owned(),
                command: "claude".to_owned(),
                args: vec!["{prompt}".to_owned()],
                interactive_args: Some(vec!["{prompt}".to_owned()]),
                prompt: "/skill {task}".to_owned(),
                timeout: Duration::from_secs(60),
                file: ConfigFile::Home,
            }],
            gates: vec![Gate {
                name: "test".to_owned(),
                command: "cargo test".to_owned(),
                timeout: Duration::from_secs(30),
                on_fail: OnFail::Review,
                exclusive: true,
                file: ConfigFile::Project,
            }],
            protect: vec![Protect {
                paths: vec!["docs/spec/**".parse().unwrap()],
                reason: "people approve the specs".to_owned(),
                file: ConfigFile::Project,
            }],
            risk: vec![RiskRule {
                paths: vec!["Cargo.lock".parse().unwrap()],
                level: RiskLevel::High,
                reason: "dependency change".to_owned(),
                file: ConfigFile::Home,
            }],
            auto_pull_request: true,
            worktree: Worktree {
                base: Some("main".to_owned()),
                setup: None,
                setup_timeout: Duration::from_secs(10),
                copy: vec![".env".into()],
                shared: vec!["target".into()],
            },
            env: vec!["API_KEY".to_owned()],
        }
    }

    fn sample_recorded(seq: u64, event: Event) -> Response {
        Response::Event(Box::new(RecordedEvent {
            seq,
            task: TaskId::new(7).unwrap(),
            recorded_at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_000 + seq),
            event,
        }))
    }

    /// One of every kind of event. Add a sample when a kind is added.
    fn sample_events() -> Vec<Response> {
        let events = [
            Event::TaskCreated(TaskCreated {
                branch: "nook/7".to_owned(),
                worktree: "/n/worktrees/app/nook-7".into(),
                state: TaskState::Queued,
                reason: "waiting for one of 1 slots".to_owned(),
                agent: Some("plain".to_owned()),
                prompt: Some("fix \"it\"".to_owned()),
                scope: vec!["src/**".parse().unwrap()],
                interactive: true,
                issue: Some(sample_issue()),
                title: Some("Fix \"it\"".parse().unwrap()),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::Queued,
                to: TaskState::Preparing,
                reason: "a slot became free".to_owned(),
                decision: None,
                retry: None,
                interrupted: false,
                back_from: None,
                more_time: Vec::new(),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::NeedsReview,
                to: TaskState::Verifying,
                reason: "the user gave more time: \"mutants\" 90m".to_owned(),
                decision: None,
                retry: None,
                interrupted: false,
                back_from: None,
                more_time: vec![GateLimit {
                    name: "mutants".to_owned(),
                    timeout: Duration::from_mins(90),
                }],
            }),
            Event::CheckStarted(CheckStarted {
                name: "test".to_owned(),
                number: 1,
                total: 2,
            }),
            Event::ChecksPlanned(ChecksPlanned {
                checks: vec![
                    PlannedCheck {
                        name: "test".to_owned(),
                        on_fail: OnFail::Fail,
                    },
                    PlannedCheck {
                        name: "mutants".to_owned(),
                        on_fail: OnFail::Review,
                    },
                ],
            }),
            Event::CheckWaiting(sample_waiting(None)),
            Event::CheckWaiting(sample_waiting(Some("web"))),
            Event::CheckResult(sample_details().checks.remove(0).result),
            Event::CommitRecorded(CommitRecorded {
                commit: "c0ffee".to_owned(),
                created: true,
            }),
            Event::DiffSummaryRecorded(sample_details().diff.unwrap()),
            Event::ProcessGroupStarted(ProcessGroupStarted {
                pgid: 4242,
                boot_id: "b007".to_owned(),
            }),
            Event::WorktreePrepared(WorktreePrepared {
                copied: vec![CopiedFile {
                    path: ".env".into(),
                    sha256: "5ec2e7".to_owned(),
                }],
                shared: vec![SharedLink {
                    path: "target".into(),
                    target: "/repo/target".into(),
                }],
            }),
            Event::RefsChanged(RefsChanged {
                changes: vec![RefChange {
                    name: "refs/heads/main".to_owned(),
                    old: Some("ba5e".to_owned()),
                    new: None,
                }],
            }),
            Event::AgentPrompted(AgentPrompted {
                agent: "plain".to_owned(),
                prompt: "/skill fix \"it\"".to_owned(),
            }),
            Event::NoteLeft(sample_note()),
            Event::SignalsFound(SignalsFound {
                signals: sample_signals(),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::NeedsReview,
                to: TaskState::Passed,
                reason: "the empty change is intended".to_owned(),
                decision: Some(Decision {
                    by: Decider::User,
                    commit: "c0ffee".to_owned(),
                    verdict: Verdict::Approved {
                        reason: Some("the empty change is intended".to_owned()),
                    },
                }),
                retry: None,
                interrupted: false,
                back_from: None,
                more_time: Vec::new(),
            }),
            Event::ConfigRecorded(sample_config()),
            Event::RiskJudged(sample_risk()),
            Event::WorktreeCreated(WorktreeCreated {
                base_commit: "ba5e".to_owned(),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::Failed,
                to: TaskState::Preparing,
                reason: "the user asked for a retry".to_owned(),
                decision: None,
                retry: Some(Retry {
                    prompt: Some("fix the lint".to_owned()),
                    agent: "plain".to_owned(),
                    interactive: None,
                    fix: Vec::new(),
                }),
                interrupted: false,
                back_from: None,
                more_time: Vec::new(),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::Passed,
                to: TaskState::Running,
                reason: "the user started a conversation".to_owned(),
                decision: None,
                retry: Some(Retry {
                    prompt: None,
                    agent: "plain".to_owned(),
                    interactive: Some(true),
                    fix: sample_faults(),
                }),
                interrupted: false,
                back_from: None,
                more_time: Vec::new(),
            }),
            Event::PullRequestRecorded(sample_pull_request()),
            Event::PullRequestObserved(Box::new(sample_status())),
            Event::PullRequestUnreachable(sample_unreachable()),
            Event::PushFailed(sample_push_failed()),
            Event::StateChanged(StateChanged {
                from: TaskState::Passed,
                to: TaskState::Merged,
                reason: "PR #40".to_owned(),
                decision: None,
                retry: None,
                interrupted: false,
                back_from: None,
                more_time: Vec::new(),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::Running,
                to: TaskState::Error,
                reason: "the agent was interrupted by the user".to_owned(),
                decision: None,
                retry: None,
                interrupted: true,
                back_from: None,
                more_time: Vec::new(),
            }),
            Event::StateChanged(StateChanged {
                from: TaskState::Running,
                to: TaskState::Failed,
                reason: "\"test\" exited with code 1".to_owned(),
                decision: None,
                retry: None,
                interrupted: false,
                back_from: Some(TaskState::Verifying),
                more_time: Vec::new(),
            }),
            Event::IssueOpened(sample_issue_opened()),
        ];
        (1..)
            .zip(events)
            .map(|(seq, event)| sample_recorded(seq, event))
            .collect()
    }

    fn sample_overview(running_check: Option<CheckStarted>) -> TaskOverview {
        TaskOverview {
            task: sample_task(),
            prompt: Some("fix \"it\"\nnow".to_owned()),
            interactive: true,
            state_since: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
            runs: 2,
            previous_state: Some(TaskState::Running),
            running_check,
            commit: Some("c0ffee".to_owned()),
            pull_request: Some(sample_pull_request()),
            pull_request_status: Some(sample_status()),
            pull_request_unreachable: Some(sample_unreachable()),
            push_failed: Some(sample_push_failed()),
            issue: Some(sample_issue()),
            note: Some("the docs".to_owned()),
        }
    }

    fn sample_issue() -> Issue {
        Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: "Fix it".to_owned(),
            body: "Now.".to_owned(),
        }
    }

    fn sample_pull_request() -> PullRequest {
        PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix it".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    fn sample_status() -> PullRequestStatus {
        let check = |name: &str, outcome, job: Option<u64>| PullRequestCheck {
            name: name.to_owned(),
            outcome,
            url: Some("https://github.com/yournook/app/actions/runs/1/job/2".to_owned()),
            job,
            log: job.map(|job| format!("/n/projects/app/logs/7/pull-request/{job}.log").into()),
        };
        PullRequestStatus {
            state: PullRequestState::Open,
            commit: "c0ffee".to_owned(),
            base: "main".to_owned(),
            base_commit: Some("ba5e2".to_owned()),
            mergeability: Mergeability::Conflict(Conflict {
                base_commit: "ba5e2".to_owned(),
                files: Some(vec!["src/lib.rs".to_owned()]),
            }),
            checks: vec![
                check("build", PullRequestCheckOutcome::Passed, None),
                check("test", PullRequestCheckOutcome::Failed, Some(2)),
                check("lint", PullRequestCheckOutcome::Running, None),
                check("docs", PullRequestCheckOutcome::RunningAgain, None),
            ],
            reviews: vec![
                Review {
                    id: "PRR_1".to_owned(),
                    author: "mika".to_owned(),
                    verdict: ReviewVerdict::ChangesRequested,
                    is_answered: false,
                },
                Review {
                    id: "PRR_2".to_owned(),
                    author: "noor".to_owned(),
                    verdict: ReviewVerdict::Approved,
                    is_answered: true,
                },
            ],
            comments: vec![
                Comment {
                    author: "mika".to_owned(),
                    path: Some("src/lib.rs".to_owned()),
                    line: Some(12),
                    body: "Why 3?".to_owned(),
                    by_member: true,
                },
                Comment {
                    author: "noor".to_owned(),
                    path: None,
                    line: None,
                    body: "Nice.".to_owned(),
                    by_member: false,
                },
            ],
            has_more: false,
            is_draft: true,
            rules: Rules::NeedsApproval,
            checks_registered: true,
        }
    }

    fn sample_unreachable() -> PullRequestUnreachable {
        PullRequestUnreachable {
            last_answer: UNIX_EPOCH + Duration::from_millis(1_700_000_000_456),
            detail: "no answer after 60 seconds".to_owned(),
        }
    }

    fn sample_push_failed() -> PushFailed {
        PushFailed {
            commit: "c0ffee".to_owned(),
            detail: "the repository has no remote".to_owned(),
        }
    }

    fn sample_target(pull_request: Option<u64>) -> Target {
        Target {
            repository: "yournook/app".to_owned(),
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
            pull_request,
        }
    }

    fn sample_merge_target() -> MergeTarget {
        MergeTarget {
            repository: "yournook/app".to_owned(),
            number: 40,
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
        }
    }

    fn sample_open_issues() -> OpenIssues {
        OpenIssues {
            issues: vec![OpenIssue {
                issue: sample_issue(),
                labels: vec!["bug".to_owned()],
            }],
            has_more: true,
        }
    }

    /// One file of every kind.
    fn sample_changes() -> ChangesSoFar {
        let file = |path: &str, change, content| FileSoFar {
            path: path.to_owned(),
            change,
            content,
        };
        let lines = Content::Lines {
            added: 1,
            deleted: 0,
            patch: b"@@ -0,0 +1 @@\n+hello\n".to_vec(),
        };
        ChangesSoFar {
            files: vec![
                file("a.txt", Change::Added, lines),
                file("b.png", Change::Deleted, Content::Binary),
                file(
                    "big",
                    Change::Modified,
                    Content::TooLarge { bytes: 1 << 30 },
                ),
                file("other/", Change::Added, Content::Repository),
                file("secret", Change::Added, Content::Unreadable),
            ],
            total: 6,
        }
    }

    /// One of every response, with every outcome of a cleaning and every error
    /// code. Add a sample when a variant is added.
    #[expect(clippy::too_many_lines, reason = "it is a list of samples")]
    fn sample_responses() -> Vec<Response> {
        let mut responses = vec![
            Response::Welcome {
                protocol: PROTOCOL_VERSION,
                version: "0.1.0".to_owned(),
            },
            Response::Pong,
            Response::Task(sample_task()),
            Response::InterruptRequested,
            Response::FinishRequested,
            Response::Changes {
                computation: 4,
                changes: None,
            },
            Response::Changes {
                computation: 5,
                changes: Some(sample_changes()),
            },
            Response::Tasks {
                tasks: vec![sample_task()],
            },
            Response::TaskDetails(Box::new(sample_details())),
            sample_cleaned(Outcome::Cancelled),
            sample_cleaned(Outcome::BranchDeleted),
            sample_cleaned(Outcome::BranchKept(KeptBecause::Unmerged {
                base: "main".to_owned(),
            })),
            sample_cleaned(Outcome::BranchKept(KeptBecause::WorktreeNotFound)),
            sample_cleaned(Outcome::NothingFound),
            sample_dropped(DropOutcome::Cancelled),
            sample_dropped(DropOutcome::WorktreeRemoved { saved: None }),
            sample_dropped(DropOutcome::WorktreeRemoved {
                saved: Some("1f3c".to_owned()),
            }),
            sample_dropped(DropOutcome::NoWorktree),
            Response::Snapshot {
                seq: 41,
                tasks: vec![
                    TaskOverview {
                        task: TaskReport {
                            state: TaskState::Verifying,
                            reason: "the agent exited".to_owned(),
                            ..sample_task()
                        },
                        ..sample_overview(Some(CheckStarted {
                            name: "test".to_owned(),
                            number: 2,
                            total: 3,
                        }))
                    },
                    TaskOverview {
                        task: TaskReport {
                            state: TaskState::Verifying,
                            reason: "the agent exited".to_owned(),
                            waiting_check: Some(Box::new(sample_waiting(Some("web")))),
                            activity: Some(Activity {
                                last_output: None,
                                waits_for_user: false,
                            }),
                            ..sample_task()
                        },
                        prompt: None,
                        ..sample_overview(None)
                    },
                ],
            },
            Response::Snapshot {
                seq: 0,
                tasks: Vec::new(),
            },
            Response::Slots(Slots {
                max_parallel: NonZeroUsize::new(3),
                used: 1,
            }),
            Response::Slots(Slots {
                max_parallel: None,
                used: 0,
            }),
            Response::Activity {
                task: TaskId::new(7).unwrap(),
                activity: sample_activity(),
            },
            Response::LogsDeleted {
                tasks: vec![TaskId::new(7).unwrap()],
            },
            Response::OpenIssues(sample_open_issues()),
            Response::Issue(NamedIssue {
                issue: sample_issue(),
                is_closed: true,
            }),
            Response::FixPlan(Box::new(FixPlan {
                faults: vec![FaultReport {
                    fault: Fault::CheckFailed {
                        name: "test".to_owned(),
                    },
                    details: vec!["test a ... FAILED".to_owned()],
                }],
                pull_request: Some(40),
                prompt: "Fix it.".to_owned(),
                ignored_comments: 2,
            })),
            Response::PullRequestPlan(Box::new(Plan {
                target: sample_target(Some(40)),
                branch: "nook/7".to_owned(),
                commits: 3,
                from_base: 1,
                title: "Fix it".to_owned(),
                body: "fix it\n".to_owned(),
            })),
            Response::PullRequest {
                task: sample_task(),
                pull_request: Box::new(sample_pull_request()),
            },
            Response::MergePlan(Box::new(MergePlan {
                target: sample_merge_target(),
                title: "Fix it".to_owned(),
                checks: 3,
                reviews: vec![Review {
                    id: "1".to_owned(),
                    author: "mika".to_owned(),
                    verdict: ReviewVerdict::Approved,
                    is_answered: false,
                }],
                methods: vec![MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase],
            })),
            Response::IssueDraft(Box::new(sample_draft())),
            Response::IssueOpened(sample_issue_opened()),
            Response::ProjectRemoved,
            Response::Usage(Usage {
                asking: true,
                answer: None,
            }),
            sample_usage(Finding::Reported(Report {
                limits: vec![
                    Limit {
                        kind: LimitKind::FiveHours,
                        name: "5 hours".to_owned(),
                        percent: 85,
                        resets_at: Some(UNIX_EPOCH + Duration::from_hours(472_225)),
                        is_active: true,
                        is_near: true,
                    },
                    Limit {
                        kind: LimitKind::Other,
                        name: "week (Fable)".to_owned(),
                        percent: 0,
                        resets_at: None,
                        is_active: false,
                        is_near: false,
                    },
                ],
                credits: Some(false),
            })),
            sample_usage(Finding::Unavailable {
                reason: "Claude Code exited with code 1.".to_owned(),
                earlier: None,
            }),
            sample_usage(Finding::NotUsed),
            Response::RefreshRequested,
            Response::SessionResized(sample_size()),
            Response::SessionOutput {
                bytes: b"\xff\x00\x1b[m".to_vec(),
            },
            Response::SessionEnded,
            Response::error(ErrorCode::RequestFailed, "no task 7"),
            Response::error(ErrorCode::InvalidJson, "expected value at line 1 column 1"),
            Response::error(ErrorCode::InvalidRequest, "a request has a \"type\""),
            Response::error(ErrorCode::UnknownCommand, "unknown command \"nope\""),
            Response::error(ErrorCode::HandshakeRequired, "send hello first"),
            Response::error(ErrorCode::LineTooLong, "the line is too long"),
            Response::error(
                ErrorCode::VersionMismatch {
                    daemon_protocol: 1,
                    client_protocol: 2,
                    active_tasks: 0,
                },
                "the daemon speaks protocol 1, but the client speaks protocol 2",
            ),
        ];
        responses.extend(sample_events());
        responses
    }

    fn to_lines<T: serde::Serialize>(messages: &[T]) -> String {
        messages
            .iter()
            .map(|message| serde_json::to_string(message).unwrap() + "\n")
            .collect()
    }

    #[test]
    fn the_wire_format_of_every_message_is_fixed() {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/protocol.jsonl");
        let actual = format!(
            "# requests\n{}# input of an attached client\n{}# responses\n{}",
            to_lines(&sample_requests()),
            to_lines(&sample_session_inputs()),
            to_lines(&sample_responses())
        );
        assert_golden(golden, &actual);
    }

    #[test]
    fn every_sample_survives_a_round_trip() {
        for request in sample_requests() {
            let line = serde_json::to_vec(&request).unwrap();
            assert_eq!(parse_request(&line), Ok(request));
        }
        for input in sample_session_inputs() {
            let line = serde_json::to_vec(&input).unwrap();
            assert_eq!(
                serde_json::from_slice::<SessionInput>(&line).unwrap(),
                input
            );
        }
        for response in sample_responses() {
            let line = serde_json::to_vec(&response).unwrap();
            assert_eq!(serde_json::from_slice::<Response>(&line).unwrap(), response);
        }
    }

    #[test]
    fn every_request_type_is_known() {
        let sampled: BTreeSet<String> = sample_requests()
            .iter()
            .map(|request| serde_json::to_value(request).unwrap()["type"].to_string())
            .collect();
        let known = Request::TYPES.map(|kind| format!("{kind:?}"));
        assert_eq!(sampled, BTreeSet::from(known));
    }

    fn handle(session: &mut Session, line: &str) -> Response {
        handle_bytes(session, line.as_bytes())
    }

    fn handle_bytes(session: &mut Session, line: &[u8]) -> Response {
        let reply = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(session.handle_line(&Engine::idle(), line));
        match reply {
            Reply::One(response) => response,
            other => panic!("expected a response, got {other:?}"),
        }
    }

    fn error_code(response: &Response) -> &ErrorCode {
        match response {
            Response::Error { code, .. } => code,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    fn hello_line(protocol: u32) -> String {
        format!(r#"{{"type":"hello","protocol":{protocol}}}"#)
    }

    #[test]
    fn a_handshake_with_the_right_version_makes_the_session_ready() {
        let mut session = Session::new();

        let response = handle(&mut session, &hello_line(PROTOCOL_VERSION));

        assert_eq!(
            response,
            Response::Welcome {
                protocol: PROTOCOL_VERSION,
                version: VERSION.to_owned(),
            }
        );
        assert_eq!(session, Session::Ready);
        assert_eq!(handle(&mut session, r#"{"type":"ping"}"#), Response::Pong);
    }

    #[test]
    fn a_command_before_the_handshake_is_refused_and_the_session_keeps_waiting() {
        let mut session = Session::new();

        let response = handle(&mut session, r#"{"type":"ping"}"#);

        assert_eq!(error_code(&response), &ErrorCode::HandshakeRequired);
        assert_eq!(session, Session::AwaitingHello);
    }

    #[test]
    fn a_handshake_with_another_version_reports_both_versions() {
        let mut session = Session::new();
        let client = PROTOCOL_VERSION + 1;

        let response = handle(&mut session, &hello_line(client));

        assert_eq!(
            error_code(&response),
            &ErrorCode::VersionMismatch {
                daemon_protocol: PROTOCOL_VERSION,
                client_protocol: client,
                active_tasks: 0,
            }
        );
        let Response::Error { message, .. } = response else {
            unreachable!()
        };
        assert!(message.contains(&PROTOCOL_VERSION.to_string()), "{message}");
        assert!(message.contains(&client.to_string()), "{message}");
        assert_eq!(session, Session::AwaitingHello);
    }

    #[test]
    fn only_a_version_mismatch_with_no_active_task_stops_the_daemon() {
        let mismatch = |active_tasks| {
            Response::error(
                ErrorCode::VersionMismatch {
                    daemon_protocol: 1,
                    client_protocol: 2,
                    active_tasks,
                },
                "versions differ",
            )
        };

        assert!(mismatch(0).stops_the_daemon());
        assert!(!mismatch(1).stops_the_daemon());
        let stopping = sample_responses()
            .into_iter()
            .filter(Response::stops_the_daemon)
            .count();
        assert_eq!(stopping, 1, "only the sample idle mismatch stops it");
    }

    #[test]
    fn a_bad_line_gets_its_error_code_and_the_session_stays_usable() {
        let cases: [(&str, ErrorCode); 10] = [
            ("not json", ErrorCode::InvalidJson),
            ("", ErrorCode::InvalidJson),
            (r#"{"type":"nope"}"#, ErrorCode::UnknownCommand),
            ("[1, 2]", ErrorCode::InvalidRequest),
            (r#"{"protocol":1}"#, ErrorCode::InvalidRequest),
            (r#"{"type":7}"#, ErrorCode::InvalidRequest),
            (r#"{"type":"hello"}"#, ErrorCode::InvalidRequest),
            (
                r#"{"type":"hello","protocol":"one"}"#,
                ErrorCode::InvalidRequest,
            ),
            (
                r#"{"type":"run","project":"../x","prompt":"p"}"#,
                ErrorCode::InvalidRequest,
            ),
            (
                r#"{"type":"wait","project":"app","task":0}"#,
                ErrorCode::InvalidRequest,
            ),
        ];
        let mut session = Session::new();
        for (line, code) in cases {
            let response = handle(&mut session, line);
            assert_eq!(error_code(&response), &code, "line {line:?}");
        }

        let response = handle(&mut session, &hello_line(PROTOCOL_VERSION));

        assert!(matches!(response, Response::Welcome { .. }));
    }

    #[test]
    fn a_line_that_is_not_utf8_is_invalid_json() {
        let response = handle_bytes(&mut Session::new(), &[b'{', 0xff, 0xfe]);

        assert_eq!(error_code(&response), &ErrorCode::InvalidJson);
    }

    #[test]
    fn a_failed_handshake_after_a_good_one_keeps_the_session_ready() {
        let mut session = Session::new();
        handle(&mut session, &hello_line(PROTOCOL_VERSION));

        let response = handle(&mut session, &hello_line(PROTOCOL_VERSION + 1));

        assert!(matches!(
            error_code(&response),
            ErrorCode::VersionMismatch { .. }
        ));
        assert_eq!(session, Session::Ready);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        assert_eq!(
            parse_request(br#"{"type":"ping","extra":[1]}"#),
            Ok(Request::Ping)
        );
    }
}
