//! The wire protocol between a client (the CLI, later the TUI) and the daemon.
//!
//! Client and daemon exchange newline-delimited JSON over a Unix domain
//! socket. The client sends one [`Request`] per line, and the daemon answers
//! each with one [`Response`] line, except for those below. A request is at most
//! [`MAX_LINE_BYTES`] bytes long, not counting its newline. A response has no limit.
//!
//! Every connection starts with a handshake: the client sends
//! `{"type":"hello","protocol":N}`, where N is its [`PROTOCOL_VERSION`], and
//! the daemon answers with `welcome`. Any other command before that gets the
//! `handshake_required` error, except for `refresh_projects`. An error never closes the
//! connection, except one that ends a subscription.
//!
//! The answer to `wait` and to an accepted `stop_task` comes only when the task
//! has ended, and the daemon reads no other line of that connection until then.
//! A client that wants to interrupt the task meanwhile does so on a second
//! connection.
//!
//! The answer to `read_text` is one or more `task_text` messages, each with the next piece of
//! the text. The last one says that it is that. An error can come instead of any of them, and
//! ends the text. After either, the daemon reads the next request. It reads the text only as
//! fast as the client takes it, and a client that wants no more of it closes the connection.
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
//! 4. A `project_stop` message after the first `slots`, and whenever the project is stopped
//!    or started again. It has the stop, or `null` if the project is not stopped.
//! 5. An `activity` message after these for each task whose agent or check does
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
//! gets an error, and the connection stays usable. While the task is waiting or
//! queued, there is no answer. An accepted one takes over the connection.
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
//! with what it knows of each account of each kind of agent and with the accounts, and another
//! one each time that this changes. It finds out the usage only while a client watches.
//! `watch_projects` does the same with a `projects` message for the projects and their groups,
//! which any client can change.
//!
//! `add_account` runs the sign-in of an agent in a new account, on a terminal like that of a
//! session. An accepted one takes over the connection, and both sides send the same messages as
//! after `attach`. Only the last one is `account_added`, or an `error` if there is no account. A
//! client cancels the sign-in by closing the connection.
//!
//! `try_gates` takes over the connection too. The daemon sends a `trial` message for each
//! thing that happens. The last one is `over`, or an `error` if the trial could not go on,
//! and the daemon then closes the connection. A client stops the trial by closing the
//! connection. If it closes only its sending side, it still gets the last messages, and knows
//! that the processes and the worktree are gone.
//!
//! The bytes of a terminal need not be UTF-8, so they are sent as Base64.
//!
//! The handshake messages (`hello`, `welcome` and the `version_mismatch`
//! error) must stay readable by every protocol version, because they are what
//! two versions use to find out that they differ. Change them never. For
//! everything else, the next release raises [`PROTOCOL_VERSION`].
//!
//! [`Request`] and [`Response`] have the fields of every message, and
//! [`Engine::handle`] says what the daemon does for each request. A type of its own is in
//! a `protocol.rs` next to the code of its feature.
//!
//! The wire format is stable: the golden files in
//! `tests/golden/protocol/` fix the JSON of every message, so changing
//! it fails a test. The next release raises [`PROTOCOL_VERSION`] if the change
//! is not backward compatible.
//!
//! This module has no I/O. [`Session`] turns one line into one [`Reply`], so
//! the protocol is testable without a socket.

use std::fmt;
use std::path::PathBuf;

use nook_agent::Kind;
use serde::de::DeserializeOwned;
use serde::de::value::MapDeserializer;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::VERSION;
use crate::account::sign_in::SigningIn;
use crate::account::{AccountKey, AccountList, AccountName, AccountReport};
use crate::behind::{Behind, Way};
use crate::changes::ChangesSoFar;
use crate::commits::TaskCommit;
use crate::disk_use::{ProjectDiskUse, WorktreesDisk};
use crate::engine::Engine;
use crate::event::{IssueOpened, PullRequest, RecordedEvent, Verdict};
use crate::file_plan::{GivenFile, Step};
use crate::fix::{Fault, FixPlan};
use crate::init::Draft;
use crate::issue::agreement::AgreementPlan;
use crate::issue::known::IssueSync;
use crate::issue::plan::PlannedIssue;
use crate::issue::{Issue, NamedIssue, OpenIssues};
use crate::limit::GateLimit;
use crate::note_issue::IssueDraft;
use crate::operation::{Answer, Message};
use crate::peer::Peer;
pub use crate::project::protocol::*;
use crate::project::{DisplayName, ProjectName};
use crate::prompt::NewPrompt;
use crate::pull_request::{MergeMethod, MergePlan, MergeTarget, Plan, RerunAnswer, Target};
use crate::queue::{Next, Reschedule};
use crate::scheduler::{Mistake, NewTask, PlannedTask, ProjectsWatcher, RequestedTask};
use crate::status::{TaskDetails, TaskReport};
use crate::stop::Stop;
pub use crate::subscription::protocol::*;
use crate::subscription::{Slots, Subscription};
use crate::task::{Task, TaskId};
use crate::task_text::{TaskText, Text, TextPiece};
pub use crate::terminal::protocol::*;
use crate::terminal::{Attachment, TerminalSize};
use crate::trial::Watched;
pub use crate::trial::protocol::*;
use crate::usage::{Usage, Watcher};
pub use crate::worktree::protocol::*;
use crate::worktree::{DropOutcome, Outcome};

#[cfg(test)]
pub(crate) mod samples;

/// The version of this protocol. The handshake fails if the two sides differ. Only a release
/// raises it, once for everything that changed since the last one, see `docs/releases.md`.
pub const PROTOCOL_VERSION: u32 = 79;

/// The longest line, in bytes without the newline, that the daemon reads. A
/// longer line is discarded and answered with [`ErrorCode::LineTooLong`].
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// A message from a client to the daemon. Its `type` is the variant in snake case. In
/// those about a task, `project` is the project of the task and `task` its ID.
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
    Run(NewTask),
    /// Creates several tasks that can need each other, all of them or none, and none starts
    /// before all are there. It answers [`Response::TasksRequested`] without waiting for them,
    /// or [`Response::TasksRefused`] with every mistake in them.
    ///
    /// If they are from a file that was given before, it changes the tasks from it instead, also
    /// all of them or none, and only if the client has shown what is different. It then answers
    /// [`Response::FileDiffers`], [`Response::FileApplied`], or [`Response::FileRefused`].
    RunAll {
        project: ProjectName,
        tasks: Vec<PlannedTask>,
        /// Records nothing, and answers what it would do.
        #[serde(default)]
        only_check: bool,
        /// The file that describes them, if it is in the repository. Without it, Nook does not
        /// know the tasks again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<GivenFile>,
    },
    /// Shows the terminal of an interactive agent and takes over the connection.
    /// It answers with the messages described in the documentation of
    /// [`crate::protocol`], or with an error if it is refused.
    Attach {
        project: ProjectName,
        task: TaskId,
        /// The size that the terminal gets.
        #[serde(flatten)]
        size: TerminalSize,
    },
    /// Ends the session of an interactive agent that runs. What the agent left is
    /// committed and checked, as after an agent that exited with code 0. It answers
    /// [`Response::FinishRequested`] without waiting for that, so the agent may still be
    /// stopping then, and is refused if no session runs.
    FinishSession {
        project: ProjectName,
        task: TaskId,
    },
    /// Asks what an interactive agent has changed since its session started, with and
    /// without a commit. It answers [`Response::Changes`], and is refused if no session
    /// runs and the gates after it do not run either.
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
    /// [`Response::InterruptRequested`]. The task may still be stopping then, or
    /// may have ended before the request.
    Interrupt {
        project: ProjectName,
        task: TaskId,
    },
    /// Stops an active task and waits until it has ended. It answers
    /// [`Response::Task`] then. It is refused if the task is waiting or
    /// queued, or has ended.
    StopTask {
        project: ProjectName,
        task: TaskId,
    },
    /// Lists the tasks of a project. It answers [`Response::Tasks`].
    ListTasks {
        /// The project of the tasks.
        project: ProjectName,
    },
    /// Asks for the results of a task. It answers [`Response::TaskDetails`].
    ShowTask {
        project: ProjectName,
        task: TaskId,
    },
    /// Reads a long text of a task. It answers with [`Response::TaskText`] messages, as the
    /// documentation of [`crate::protocol`] describes.
    ReadText {
        project: ProjectName,
        task: TaskId,
        #[serde(flatten)]
        text: TaskText,
    },
    /// Counts the operations of the agent of a run. It answers
    /// [`Response::OperationsCounted`].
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
    /// Changes the priority of a task that is waiting or queued, what it waits for, or its
    /// agent. It answers [`Response::Task`] with the task as it is then, which has started if
    /// nothing holds it back anymore and a slot is free. It is refused, and changes nothing,
    /// if the task is in another state, if tasks would wait for each other, or if the agent
    /// cannot run the task.
    ChangeTask {
        project: ProjectName,
        task: TaskId,
        #[serde(flatten)]
        change: Reschedule,
    },
    /// Changes what a task is asked that has not started, or adds to what the next run of a task
    /// is told that Nook starts by itself. It answers [`Response::Task`] with the task as it is
    /// then, whose state and place in the queue are as before. It is refused, and changes nothing,
    /// if the task has started, if no such run of it is planned, if it is not as `expects` says,
    /// and if the text is empty or too long.
    EditPrompt {
        project: ProjectName,
        task: TaskId,
        #[serde(flatten)]
        new: NewPrompt,
    },
    /// Keeps Nook from resuming a task by itself once the limit of the plan is over at which its
    /// agent stopped. It answers [`Response::Task`] with the task as it is then, which waits for a
    /// person. It is refused, and changes nothing, if the task does not wait for the end of a
    /// limit.
    DeclineResume {
        project: ProjectName,
        task: TaskId,
    },
    /// Asks for the tasks that wait for one that was dropped or cleaned, or takes a way for all
    /// of them in one step. It answers [`Response::Behind`] if nothing was changed, and
    /// [`Response::BehindChanged`] if the way was taken.
    PlanBehind {
        project: ProjectName,
        /// The task that they wait for.
        task: TaskId,
        /// The way to take. Without one, the tasks are only shown.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        way: Option<Way>,
        /// The tasks that the client showed. Nothing is changed if others wait now. `None` if
        /// the client only asks whether the way can be taken.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<Behind>,
    },
    /// Removes the worktree of a finished task, and its branch if that is
    /// merged, or cancels a waiting or queued task. It answers
    /// [`Response::TaskCleaned`].
    CleanTask {
        project: ProjectName,
        task: TaskId,
    },
    /// Gives up a task that is waiting, queued, or has ended: removes its worktree and keeps
    /// its branch, with what was not committed yet. It answers
    /// [`Response::TaskDropped`].
    DropTask {
        project: ProjectName,
        task: TaskId,
        /// Why, if the user wrote it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Approves or rejects a task that needs review. It answers
    /// [`Response::TaskDecided`].
    DecideTask {
        project: ProjectName,
        task: TaskId,
        /// The run whose results the client showed. The decision is refused if the task ran
        /// again since. `None` if the client showed nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
        /// What the person decided.
        verdict: Verdict,
    },
    /// Runs the checks of a task that has ended again, on the commit that was
    /// checked, and returns at once. It answers [`Response::Task`] with the task
    /// as it is then, which is Verifying. It is refused, and changes nothing, if
    /// the task cannot be rechecked.
    RecheckTask {
        project: ProjectName,
        task: TaskId,
        /// The new limits of the gates that did not finish in the last run, for this
        /// task only. If there are any, only the checks without a result in that run
        /// run again, and the others keep theirs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        more_time: Vec<GateLimit>,
    },
    /// Brings the last changes of the earlier tasks into the branch of a task that started
    /// from them, runs its checks again, and returns at once. It answers
    /// [`Response::Task`] with the task as it is then, which is Verifying. It is refused if
    /// the task cannot be updated, also because of a conflict.
    UpdateTask {
        project: ProjectName,
        task: TaskId,
    },
    /// Runs the agent of a task that failed, ended in an error, or was dropped
    /// again, in the worktree of the task, and returns at once. It answers [`Response::Task`]
    /// with the task as it is then, which is Preparing or Queued. It is refused,
    /// and changes nothing, if the task cannot be retried.
    RetryTask {
        project: ProjectName,
        task: TaskId,
        /// What the user adds. The agent gets it after everything that they asked for
        /// before. If missing, it gets only what they wrote when they created the task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// The name of the agent, or the agent of the last run if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    /// Lets the agent of a task that has stopped go on in the conversation that it had, in the
    /// worktree of the task, and returns at once. It answers [`Response::Task`] with the task as
    /// it is then, which is Preparing, Queued, or Waiting. It is refused, and changes nothing, if
    /// the task cannot be resumed. The error then says why and what else the user can do.
    ResumeTask {
        project: ProjectName,
        task: TaskId,
        /// What the user adds. If missing, the agent is told to go on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// Whether to retry the task as [`Request::RetryTask`] does if it cannot be resumed. The
        /// reason of the task, and its last run in the details, say which of them it was.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        or_retry: bool,
    },
    /// Asks what [`Request::FixTask`] would do for a task. Asks GitHub about its pull
    /// request and starts nothing. It answers [`Response::FixPlan`], or with an error if
    /// nothing is wrong that the agent can fix.
    PlanFix {
        project: ProjectName,
        task: TaskId,
        /// How many bytes the user is about to add to the text of the plan. Logs and comments
        /// leave that much room for them.
        #[serde(default)]
        adds: usize,
    },
    /// Runs the agent of a task again to fix what is wrong with it or with its pull
    /// request, and returns at once. Sent only after the user has confirmed `faults`, and
    /// refused if something else is wrong by now. It answers [`Response::Task`] with the
    /// task as it is then, which is Preparing or Queued.
    FixTask {
        project: ProjectName,
        task: TaskId,
        /// What is wrong, from [`Response::FixPlan`].
        faults: Vec<Fault>,
        /// What the agent is told: the text of the plan, or what the user made of it.
        prompt: String,
        /// The one of the plan that `prompt` is from. What the user wrote for the task since is
        /// added to it. If this is missing, so is everything that no agent got yet: twice does
        /// less harm than never.
        #[serde(default)]
        as_of: u64,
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
    /// Reads the issues with the label of a project now, also if its settings do not turn
    /// that on, and makes, changes, and drops tasks as they say. It answers
    /// [`Response::IssuesSynced`].
    SyncIssues {
        project: ProjectName,
    },
    /// Asks GitHub for several open issues and for what blocks each of them, so that a person
    /// can look at them before [`Request::RunAll`] makes a task of each. It answers
    /// [`Response::IssuesPlanned`], or with which one is not there.
    PlanIssues {
        /// The project of the repository.
        project: ProjectName,
        /// The numbers of the issues.
        numbers: Vec<u64>,
    },
    /// Asks GitHub for an open issue, so that a person can read its text and agree to it. It
    /// answers [`Response::AgreementPlan`], or with why there is none.
    PlanAgreement {
        /// The project of the repository.
        project: ProjectName,
        /// The number of the issue.
        number: u64,
    },
    /// Agrees that an agent gets the text of an issue that somebody else wrote. The label of
    /// the issue then makes a task while GitHub has this text, and no other one. It answers
    /// [`Response::AgreementRecorded`].
    AgreeToIssue {
        /// The project of the repository.
        project: ProjectName,
        /// The issue that the person has read, as [`Response::AgreementPlan`] had it.
        issue: Issue,
    },
    /// Starts a conversation with the agent about a task that has stopped, in the
    /// worktree of the task, also if every slot is in use. It answers
    /// [`Response::Task`] with the task, which is then Running, and
    /// [`Request::Attach`] gives access to the terminal. It is refused, and changes
    /// nothing, if the task has not stopped or is cleaned, or if its agent cannot run
    /// interactively.
    StartConversation {
        project: ProjectName,
        task: TaskId,
    },
    /// Asks what [`Request::OpenPullRequest`] would do for a task. Asks GitHub and
    /// changes nothing. It answers [`Response::PullRequestPlan`], or with what is
    /// missing.
    PlanPullRequest {
        project: ProjectName,
        task: TaskId,
    },
    /// Pushes the checked commit of a Passed task, and opens a pull request unless
    /// the branch has an open one. Sent only after the user has confirmed `target` or
    /// asked for the push with a command that prints it, and refused if the push would
    /// go elsewhere by now. It answers
    /// [`Response::PullRequest`]. After a failure it can be sent again.
    OpenPullRequest {
        project: ProjectName,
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
        project: ProjectName,
        task: TaskId,
    },
    /// Merges the pull request of a Passed task on GitHub. Sent only after the user has
    /// confirmed `target` or asked for the merge with a command that prints it, and
    /// refused if something else would be merged by now. It answers [`Response::Task`],
    /// with the task closed as merged if GitHub said already that it is. After a failure
    /// it can be sent again.
    MergePullRequest {
        project: ProjectName,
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
        project: ProjectName,
        task: TaskId,
        /// The number of the pull request that the user saw.
        number: u64,
        /// Why, if the user said so. It becomes a comment on the pull request, which stays
        /// open if that cannot be written.
        reason: Option<String>,
    },
    /// Asks GitHub to run the checks of the pull request of a task again that failed or were
    /// cut off. Sent only when the user asks for it. It answers
    /// [`Response::ChecksRunAgain`], and the task waits for the checks as after a push. It is
    /// refused, and changes nothing, if a run has not ended, if the pull request has another
    /// commit than the task, if only another app can run the checks again, or if GitHub
    /// refuses.
    RerunCi {
        project: ProjectName,
        task: TaskId,
    },
    /// Drafts an issue on GitHub from the note that the agent of a task left. Asks
    /// nobody and changes nothing. It answers [`Response::IssueDraft`], or with what is
    /// missing.
    DraftIssue {
        project: ProjectName,
        task: TaskId,
        /// The run whose note it is from, or the last run with a note that has no
        /// issue if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<u32>,
    },
    /// Opens an issue on GitHub from a note. Sent only after the user has seen the
    /// repository, the title, and the whole text, and refused if the note has an
    /// issue or the repository is another one by now. It answers
    /// [`Response::IssueOpened`] with the issue, which is recorded with the task.
    OpenIssue {
        project: ProjectName,
        task: TaskId,
        /// The [`IssueDraft`] as the user confirmed it. Its title and text are sent
        /// as they are.
        #[serde(flatten)]
        confirmed: IssueDraft,
    },
    /// Follows the events of a project and takes over the connection. It
    /// answers with the messages described in the documentation of
    /// [`crate::protocol`], or with an error if it is refused.
    Subscribe {
        /// The project to follow.
        project: ProjectName,
        /// The sequence number of the last event the client has. The first
        /// message is then the next event, and there is no snapshot. Without
        /// it, the first message is the snapshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u64>,
    },
    WatchUsage,
    RefreshUsage,
    /// Lists the accounts of the agents. It answers [`Response::Accounts`].
    ListAccounts,
    /// Makes a new account and lets a person sign in to it. It takes over the connection, and
    /// answers with the messages described in the documentation of [`crate::protocol`], or with
    /// an error if it is refused.
    AddAccount {
        kind: Kind,
        name: AccountName,
        /// The size that the terminal gets.
        #[serde(flatten)]
        size: TerminalSize,
    },
    /// Lets every agent of a kind that starts from now on use this account. It answers
    /// [`Response::Accounts`].
    UseAccount(AccountKey),
    /// Gives an account another name. It answers [`Response::Accounts`].
    RenameAccount {
        #[serde(flatten)]
        account: AccountKey,
        name: AccountName,
    },
    /// Signs out of an account and deletes its home. Sent only after the user agreed, and
    /// refused if an agent works with it. It answers [`Response::Accounts`] when that is over.
    RemoveAccount {
        #[serde(flatten)]
        account: AccountKey,
        /// Deletes the home although the login may stay valid, for one that cannot sign out.
        #[serde(default)]
        without_sign_out: bool,
    },
    /// Runs the setup and the gates once, in a worktree that is removed afterwards, and
    /// takes over the connection. These are commands of the project, so it is sent only after
    /// the user agreed. It answers with [`Response::Trial`] messages, or with an error if it
    /// is refused.
    TryGates {
        /// A directory in the working tree whose commit and `nook.toml` are tried, the file
        /// as it is there.
        dir: PathBuf,
    },
    /// Deletes the logs of one closed task, or of all of them. It answers
    /// [`Response::LogsDeleted`].
    DeleteLogs {
        /// The project of the tasks.
        project: ProjectName,
        /// The ID of the task, or every closed task of the project if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<TaskId>,
    },
    /// Lists the registered projects. It answers [`Response::Projects`].
    ListProjects {
        /// A directory of which the client wants to know what it is to nook.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dir: Option<PathBuf>,
    },
    /// Looks for one registered project. It answers [`Response::Project`], or with why there is
    /// none.
    FindProject {
        #[serde(flatten)]
        key: ProjectKey,
    },
    /// Changes the name that is shown for a project. It answers [`Response::Project`] with the
    /// project as it is then.
    RenameProject {
        project: ProjectName,
        name: DisplayName,
    },
    /// Changes the name of a project, its group, or both in one step. What is missing stays as
    /// it is. It answers [`Response::ProjectArranged`].
    ArrangeProject {
        project: ProjectName,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<DisplayName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<ToGroup>,
    },
    /// Makes a group of projects, which leave the groups that they were in. It answers
    /// [`Response::GroupChanged`].
    AddGroup {
        name: GroupName,
        /// At least one.
        projects: Vec<ProjectName>,
    },
    /// Changes the name of a group. It answers [`Response::GroupChanged`].
    RenameGroup {
        group: GroupKey,
        name: GroupName,
    },
    /// Removes a group, and none of its projects. It answers [`Response::GroupChanged`].
    RemoveGroup {
        group: GroupKey,
    },
    /// Follows the projects and their groups. The daemon sends [`Response::Projects`] now and
    /// each time that a client changed them, and reads no further request.
    WatchProjects,
    /// Says that a command has changed the registry itself, so that the clients that follow
    /// the projects get them again. It answers [`Response::RefreshRequested`]. It is the one
    /// request that needs no handshake, because a handshake would stop an older daemon that
    /// is idle.
    RefreshProjects,
    /// Lists the agents that the settings of a project have. It answers [`Response::Agents`].
    ListAgents {
        project: ProjectName,
    },
    /// Looks for repositories that can be added as projects. It answers
    /// [`Response::Repositories`].
    FindRepositories {
        /// A folder that comes first, unless its repository is registered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        first: Option<PathBuf>,
    },
    /// Asks which `nook.toml` a repository would get, so that a person can look at it before
    /// [`Request::AddProject`]. It answers [`Response::ProjectProposed`].
    ProposeProject {
        /// A directory of the repository.
        dir: PathBuf,
        /// The names of the kinds of project that the file is for, or those that Nook finds
        /// if missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presets: Option<Vec<String>>,
    },
    /// Registers a repository as a project. It answers [`Response::ProjectAdded`].
    AddProject {
        /// A directory of the repository.
        dir: PathBuf,
        /// The file that the user agreed to. An existing one is never changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nook_toml: Option<Draft>,
    },
    /// Makes nook forget a project, whose repository and data stay. It leaves its group. It is
    /// refused while a task is waiting, queued, or active. It answers
    /// [`Response::ProjectRemoved`].
    RemoveProject {
        /// The project to remove.
        project: ProjectName,
    },
    /// Stops a project: no agent and no gate starts in it until [`Request::StartProject`], also
    /// after a restart of the daemon. It answers [`Response::ProjectStop`] with the stop that
    /// the project has then, which is an earlier one if that was by Nook.
    StopProject {
        project: ProjectName,
        /// Why, if the user said so.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// Whether to interrupt the tasks that run too. The answer comes when they have ended.
        #[serde(default)]
        now: bool,
    },
    /// Starts a stopped project again, and with it the tasks that wait. It answers
    /// [`Response::ProjectStop`] without a stop, also if the project was not stopped.
    StartProject {
        project: ProjectName,
    },
    /// Tells what an agent says about itself or its operations. It answers
    /// [`Response::OperationAnswered`], or an error if no agent that runs has this secret.
    /// An operation that the agent asks about must not happen then, nor after any other
    /// answer. A message that asks nothing is answered with [`Answer::Allow`].
    HearAgent {
        /// The secret of the run of the agent, see [`crate::operation`].
        secret: String,
        message: Message,
    },
    /// Starts the daemon again, with the program that is now where its own was, as soon as no
    /// task is active. Until then it goes on as before. It answers
    /// [`Response::RestartPlanned`].
    RestartDaemon,
}

impl Request {
    /// The `type` of every request, so an unknown `type` can be told apart
    /// from a known one with the wrong fields.
    fn types() -> &'static [&'static str] {
        names_of_variants::<Self>("type")
    }

    /// Whether an agent that Nook runs may send this. It may read, and say what it does.
    /// Everything that changes something is for a person, and so is a plan of a change, which
    /// is refused at once instead of after GitHub was asked. `Attach` is for a person too,
    /// because a client that is attached can type.
    ///
    /// `ProposeProject` is such a plan. `FindRepositories` only reads, but it is for a person
    /// too: it reads up to thousands of folders of the home directory, and what it finds is
    /// only good for `AddProject`.
    ///
    /// A request that is not named here is refused, so a new one that changes something needs
    /// no line. One that only reads needs one, also if no agent has a use for it. The board
    /// can be opened from a process of an agent. And before the daemon refuses anything, it
    /// lists all processes of the machine, which is too much for what a client asks for
    /// several times a second.
    pub(crate) fn is_for_agents(&self) -> bool {
        matches!(
            self,
            Self::Hello { .. }
                | Self::Ping
                | Self::ShowChanges { .. }
                | Self::Wait { .. }
                | Self::ListTasks { .. }
                | Self::ShowTask { .. }
                | Self::ReadText { .. }
                | Self::CountOperations { .. }
                | Self::ListCommits { .. }
                | Self::ListProjects { .. }
                | Self::FindProject { .. }
                | Self::ListAgents { .. }
                | Self::ListIssues { .. }
                | Self::ReadIssue { .. }
                | Self::Subscribe { .. }
                | Self::WatchUsage
                | Self::WatchProjects
                | Self::RefreshProjects
                | Self::RefreshUsage
                | Self::ListAccounts
                | Self::HearAgent { .. }
        )
    }
}

/// The names that the enum `T` has for its variants in the field `tag`. Serde gives them to
/// the error about a name that is none of them, so nobody has to write them down again.
fn names_of_variants<T: DeserializeOwned>(tag: &str) -> &'static [&'static str] {
    let unknown = MapDeserializer::<_, Names>::new(std::iter::once((tag, "")));
    T::deserialize(unknown).map_or_else(|Names(names)| names, |_| &[])
}

/// The error that [`names_of_variants`] asks for. It is never shown.
#[derive(Debug)]
struct Names(&'static [&'static str]);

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

/// A message from the daemon to a client. Its `type` is the variant in snake case.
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
    /// The task that a request created, waited for, or changed, as it is then. Several
    /// features answer with it.
    Task(TaskReport),
    /// The answer to [`Request::RunAll`].
    TasksRequested {
        /// One for each task of the request, in its order.
        tasks: Vec<RequestedTask>,
    },
    /// The answer to [`Request::RunAll`] if something is wrong. No task was created.
    TasksRefused {
        mistakes: Vec<Mistake>,
    },
    /// The answer to [`Request::RunAll`] for a file that was given before. Nothing was changed.
    FileDiffers {
        /// What is different now, in the order of the file, and then the tasks that it does not
        /// have anymore. Empty if it says what it said before.
        difference: Vec<Step>,
        /// The numbers of the issues that a task gets and that are closed.
        closed_issues: Vec<u64>,
    },
    /// The answer to [`Request::RunAll`] if the difference that the client has shown was applied.
    FileApplied {
        /// The new tasks, in the order of the file.
        created: Vec<RequestedTask>,
        /// Those that were changed, and then those that were dropped, as they are now.
        changed: Vec<RequestedTask>,
    },
    /// The answer to [`Request::RunAll`] if something is wrong in a file that was given before.
    /// Nothing was changed.
    FileRefused {
        mistakes: Vec<Mistake>,
    },
    InterruptRequested,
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
        /// The first task in the order in which they start, or `None` if none starts by
        /// itself.
        next: Option<Next>,
        /// How far Nook has read the issues of the project, or `None` if it does not.
        issues: Option<Box<IssueSync>>,
        /// Why the project is stopped, or `None` if it is not.
        stop: Option<Box<Stop>>,
        /// What to add to the settings, see
        /// [`Config::kind_hints`](crate::config::Config::kind_hints). It is empty if they
        /// cannot be read.
        hints: Vec<String>,
        /// What the worktrees take on the disk, or `None` if they could not be found.
        #[serde(default)]
        disk: Option<Box<ProjectDiskUse>>,
    },
    TaskDetails(Box<TaskDetails>),
    TaskText(TextPiece),
    /// The answer to [`Request::CountOperations`].
    OperationsCounted {
        total: usize,
        /// Whether there were more than the list holds.
        is_cut: bool,
    },
    /// The answer to [`Request::ListCommits`].
    Commits {
        /// The oldest first. It is empty if the task has no commit to check yet.
        commits: Vec<TaskCommit>,
    },
    TaskCleaned(Ended<Outcome>),
    OpenIssues(OpenIssues),
    Issue(NamedIssue),
    /// The answer to [`Request::SyncIssues`].
    IssuesSynced {
        /// How far the issues are read, with why if something could not be.
        issues: IssueSync,
        /// The tasks that were made, changed, or dropped, as they are then.
        tasks: Vec<TaskReport>,
    },
    /// How far the issues are read. A message of a subscription.
    IssueSync {
        /// `None` if Nook does not read them.
        issues: Option<IssueSync>,
    },
    /// The answer to [`Request::PlanIssues`].
    IssuesPlanned {
        /// The issues, in the order in which they were asked for.
        issues: Vec<PlannedIssue>,
    },
    /// The answer to [`Request::PlanAgreement`].
    AgreementPlan(Box<AgreementPlan>),
    /// The answer to [`Request::AgreeToIssue`].
    AgreementRecorded,
    /// The answer to [`Request::DecideTask`].
    TaskDecided {
        /// The task as it is then.
        task: TaskReport,
        /// Whether Nook now pushes the task to a pull request without being asked.
        is_pushed: bool,
    },
    TaskDropped(Ended<DropOutcome>),
    /// The answer to [`Request::PlanBehind`] if nothing was changed.
    Behind {
        behind: Behind,
        /// The title of each task: first the direct ones, then the others.
        titles: Vec<String>,
    },
    /// The answer to [`Request::PlanBehind`] if the way was taken.
    BehindChanged {
        /// The tasks that it changed, as they are then.
        tasks: Vec<TaskReport>,
    },
    FixPlan(Box<FixPlan>),
    PullRequestPlan(Box<Plan>),
    /// The answer to [`Request::OpenPullRequest`].
    PullRequest {
        /// The task.
        task: Box<TaskReport>,
        /// The pull request that has its changes now.
        pull_request: Box<PullRequest>,
    },
    MergePlan(Box<MergePlan>),
    /// The answer to [`Request::RerunCi`].
    ChecksRunAgain(RerunAnswer),
    IssueDraft(Box<IssueDraft>),
    IssueOpened(IssueOpened),
    /// The answer to [`Request::DeleteLogs`].
    LogsDeleted {
        /// The tasks whose logs were deleted, ordered by ID. A task that had no
        /// logs is not among them.
        tasks: Vec<TaskId>,
    },
    Projects(ProjectList),
    /// The answer to [`Request::FindProject`] and [`Request::RenameProject`].
    Project(ListedProject),
    /// The answer to [`Request::ListAgents`].
    Agents {
        /// The names. The first one is the default.
        agents: Vec<String>,
    },
    /// The answer to [`Request::FindRepositories`].
    Repositories {
        folders: Vec<PathBuf>,
    },
    /// The answer to [`Request::ProposeProject`].
    ProjectProposed {
        /// `None` if the repository needs no file.
        file: Option<ProposedFile>,
    },
    ProjectAdded(AddedProject),
    ProjectRemoved {
        /// The group that is gone too, because this was its last project.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        removed_group: Option<GroupName>,
    },
    /// The answer to [`Request::ArrangeProject`].
    ProjectArranged(ArrangedProject),
    /// The answer to [`Request::AddGroup`], [`Request::RenameGroup`], and
    /// [`Request::RemoveGroup`].
    GroupChanged(ChangedGroup),
    /// The answer to [`Request::StopProject`] and [`Request::StartProject`], and a message of a
    /// subscription.
    ProjectStop {
        /// Why the project is stopped, or `None` if it is not.
        stop: Option<Stop>,
    },
    OperationAnswered(Answer),
    /// The answer to [`Request::RestartDaemon`].
    RestartPlanned {
        /// How many tasks are active, whose end the daemon waits for.
        active_tasks: u32,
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
    /// What the worktrees of a project take on the disk, in a subscription.
    WorktreesDisk(WorktreesDisk),
    Usage {
        /// One for each account of each kind of agent that can tell its usage, always in the
        /// same order.
        usages: Vec<Usage>,
        accounts: AccountList,
    },
    RefreshRequested,
    Accounts(AccountList),
    AccountAdded(AccountReport),
    SessionResized(TerminalSize),
    SessionOutput(SessionOutput),
    SessionEnded,
    Trial(TrialProgress),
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
    /// A daemon with no active task stops after it answers a client of a newer
    /// version, so that the client can start its own. An older client, such as a
    /// screen that was open during an update of nook, does not stop it.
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
    /// The agent ended a sign-in by itself without a login, and its terminal says why.
    SignInFailed,
    /// The client speaks another protocol version than the daemon.
    VersionMismatch {
        /// The version the daemon speaks.
        daemon_protocol: u32,
        /// The version the client sent.
        client_protocol: u32,
        /// The number of active tasks (Preparing, Running, or Verifying).
        /// With none, the daemon stops after it sends this error to a newer client.
        active_tasks: u32,
    },
}

/// Parses one line, without its newline, into a request. The error is the
/// response to send back.
fn parse_request(line: &[u8]) -> Result<Request, Box<Response>> {
    let refused = |code, message: String| Box::new(Response::error(code, message));
    let value: Value = serde_json::from_slice(line)
        .map_err(|error| refused(ErrorCode::InvalidJson, error.to_string()))?;
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return Err(refused(
            ErrorCode::InvalidRequest,
            "a request is a JSON object with a string \"type\"".to_owned(),
        ));
    };
    if !Request::types().contains(&kind) {
        return Err(refused(
            ErrorCode::UnknownCommand,
            format!("unknown command {kind:?}"),
        ));
    }
    let kind = kind.to_owned();
    serde_json::from_value(value).map_err(|error| {
        refused(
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
    /// Write the pieces of this text and read the next line.
    Text(Text),
    /// Send the messages of this subscription from now on, and read no more
    /// requests.
    Subscription(Subscription),
    /// Send the usage from now on, and read no more requests.
    Usage(Watcher),
    /// Send the projects from now on, and read no more requests.
    Projects(ProjectsWatcher),
    /// Connect the client with this session from now on.
    Session(Attachment),
    /// Connect the client with this sign-in from now on, and cancel it when the client closes
    /// the connection.
    SignIn(SigningIn),
    /// Send the messages of this trial from now on, and stop it when the client closes the
    /// connection or its sending side.
    Trial(Watched),
}

/// The state of one connection: whether its handshake is done.
///
/// A session holds no I/O. Feed it the lines of a connection in order and
/// act on the replies.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Waiting for `hello`. Every other command is refused, except for `refresh_projects`.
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

    /// Handles one line that `peer` has sent, without its newline, and returns the reply.
    ///
    /// A failed request changes nothing: the session stays as it was and
    /// accepts the next line.
    pub async fn handle_line(&mut self, engine: &Engine, peer: Peer, line: &[u8]) -> Reply {
        let request = match parse_request(line) {
            Ok(request) => request,
            Err(response) => return Reply::One(*response),
        };
        let needs_hello = !matches!(request, Request::Hello { .. } | Request::RefreshProjects);
        if *self == Self::AwaitingHello && needs_hello {
            return Reply::One(handshake_required());
        }
        let reply = engine.handle(request, peer).await;
        if matches!(reply, Reply::One(Response::Welcome { .. })) {
            *self = Self::Ready;
        }
        reply
    }
}

/// Handles `hello`. A client that repeats it after a successful handshake
/// gets `welcome` again.
pub(crate) fn hello(engine: &Engine, client_protocol: u32) -> Response {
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
    Response::Welcome {
        protocol: PROTOCOL_VERSION,
        version: VERSION.to_owned(),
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
    use std::path::Path;

    use nook_test_support::assert_golden;

    use super::samples::features;
    use super::{
        ErrorCode, PROTOCOL_VERSION, Reply, Request, Response, Session, SessionInput, VERSION,
        names_of_variants, parse_request,
    };
    use crate::engine::Engine;
    use crate::event::Event;
    use crate::peer::Peer;

    /// One of every request.
    fn sample_requests() -> Vec<Request> {
        let features = features().into_iter();
        features.flat_map(|(_, samples)| samples.requests).collect()
    }

    /// One of every response, with every kind of event, every outcome of a cleaning, and
    /// every error code.
    fn sample_responses() -> Vec<Response> {
        let features = features().into_iter();
        features
            .flat_map(|(_, samples)| samples.responses)
            .collect()
    }

    /// The JSON of the `messages` with each field on a line of its own. On the wire, a message
    /// is one line, but Git could not merge two new fields in the same one.
    fn to_lines<T: serde::Serialize>(messages: &[T]) -> String {
        messages
            .iter()
            .map(|message| serde_json::to_string_pretty(message).unwrap() + "\n")
            .collect()
    }

    #[test]
    fn the_wire_format_of_every_message_is_fixed() {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/protocol");
        for (feature, samples) in features() {
            let requests = to_lines(&samples.requests);
            let inputs = to_lines(&samples.inputs);
            let responses = to_lines(&samples.responses);
            // An input can look like a request, so a file with some says what is what.
            let actual = if inputs.is_empty() {
                requests + &responses
            } else {
                format!(
                    "# requests\n{requests}# input of an attached client\n{inputs}# responses\n{responses}"
                )
            };
            assert_golden(golden.join(format!("{feature}.jsonl")), &actual);
        }

        // A file that belongs to no feature is one whose samples nobody collects.
        let files: BTreeSet<String> = std::fs::read_dir(golden)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let features = features().into_iter();
        let expected = features.map(|(feature, _)| format!("{feature}.jsonl"));
        assert_eq!(files, expected.collect());
    }

    #[test]
    fn every_sample_survives_a_round_trip() {
        for request in sample_requests() {
            let line = serde_json::to_vec(&request).unwrap();
            assert_eq!(parse_request(&line), Ok(request));
        }
        for input in features()
            .into_iter()
            .flat_map(|(_, samples)| samples.inputs)
        {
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
        let known = Request::types().iter().map(|kind| format!("{kind:?}"));
        assert_eq!(sampled, known.collect());
    }

    #[test]
    fn an_agent_may_read_and_say_what_it_does_and_nothing_else() {
        let mut for_agents = BTreeSet::new();
        let mut for_people = BTreeSet::new();
        for request in sample_requests() {
            let json = serde_json::to_value(&request).unwrap();
            let types = if request.is_for_agents() {
                &mut for_agents
            } else {
                &mut for_people
            };
            types.insert(json["type"].as_str().unwrap().to_owned());
        }

        let expected = [
            "hello",
            "ping",
            "show_changes",
            "wait",
            "list_tasks",
            "show_task",
            "read_text",
            "count_operations",
            "list_commits",
            "list_projects",
            "find_project",
            "list_agents",
            "list_issues",
            "read_issue",
            "subscribe",
            "watch_usage",
            "watch_projects",
            "refresh_projects",
            "refresh_usage",
            "list_accounts",
            "hear_agent",
        ];
        assert_eq!(for_agents, expected.map(str::to_owned).into());
        for name in [
            "run",
            "decide_task",
            "plan_behind",
            "update_task",
            "merge_pull_request",
            "attach",
            "plan_issues",
            "plan_agreement",
            "agree_to_issue",
            "find_repositories",
            "propose_project",
            "add_project",
            "rename_project",
            "arrange_project",
            "add_group",
            "rename_group",
            "remove_group",
            "restart_daemon",
            "add_account",
            "use_account",
            "rename_account",
            "remove_account",
        ] {
            assert!(for_people.contains(name), "{name}: {for_people:?}");
        }
    }

    #[test]
    fn every_response_type_and_every_kind_of_event_has_a_sample() {
        let (mut types, mut kinds) = (BTreeSet::new(), BTreeSet::new());
        for response in sample_responses() {
            let json = serde_json::to_value(&response).unwrap();
            types.insert(json["type"].to_string());
            if let Response::Event(_) = response {
                kinds.insert(json["kind"].to_string());
            }
        }
        let named = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|name| format!("{name:?}")).collect()
        };
        assert_eq!(types, named(names_of_variants::<Response>("type")));
        assert_eq!(kinds, named(names_of_variants::<Event>("kind")));
    }

    fn handle(session: &mut Session, line: &str) -> Response {
        handle_bytes(session, line.as_bytes())
    }

    fn handle_bytes(session: &mut Session, line: &[u8]) -> Response {
        let reply = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(session.handle_line(&Engine::idle(), Peer::own(), line));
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
    fn that_the_projects_changed_is_heard_without_a_handshake_and_is_none() {
        let mut session = Session::new();

        let response = handle(&mut session, r#"{"type":"refresh_projects"}"#);

        assert_eq!(response, Response::RefreshRequested);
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
    fn only_a_newer_client_stops_a_daemon_with_no_active_task() {
        let mismatch = |client_protocol, active_tasks| {
            Response::error(
                ErrorCode::VersionMismatch {
                    daemon_protocol: 2,
                    client_protocol,
                    active_tasks,
                },
                "versions differ",
            )
        };

        assert!(mismatch(3, 0).stops_the_daemon());
        assert!(!mismatch(3, 1).stops_the_daemon());
        assert!(!mismatch(1, 0).stops_the_daemon());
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
    fn a_new_task_is_either_a_prompt_or_a_conversation() {
        let run = |work: &str| format!(r#"{{"type":"run","project":"app"{work}}}"#);
        for (work, refused) in [
            ("", Some("needs a `prompt` or a `conversation`")),
            (r#","prompt":"p","conversation":null"#, Some("not both")),
            (r#","prompt":"p""#, None),
            (r#","conversation":null"#, None),
            (r#","conversation":"p""#, None),
        ] {
            let read = serde_json::from_str::<Request>(&run(work));
            match refused {
                Some(why) => assert!(read.unwrap_err().to_string().contains(why), "{work}"),
                None => assert!(read.is_ok(), "{work}: {read:?}"),
            }
        }
    }

    #[test]
    fn a_client_that_does_not_say_what_its_plan_of_a_fix_knew_is_understood() {
        let read = |line| serde_json::from_str::<Request>(line).unwrap();
        let plan = read(r#"{"type":"plan_fix","project":"app","task":7}"#);
        assert!(matches!(plan, Request::PlanFix { adds: 0, .. }), "{plan:?}");
        // Everything that no agent got is newer than that.
        let fix = r#"{"type":"fix_task","project":"app","task":7,"faults":[],"prompt":"p"}"#;
        let fix = read(fix);
        assert!(matches!(fix, Request::FixTask { as_of: 0, .. }), "{fix:?}");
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
