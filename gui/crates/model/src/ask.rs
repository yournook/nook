//! The requests of a person. Each one blocks until the daemon has answered, which can take minutes
//! if it asks GitHub or pushes, so an app calls them off its main thread.
//!
//! No request is sent twice by itself, because the daemon may have done it although the answer got
//! lost. A [`Failure`] then says to look first.

use std::fmt;

use nook_client::{Connection, Refusal, unexpected};
use nook_protocol::changes::ChangesSoFar;
use nook_protocol::commits::TaskCommit;
use nook_protocol::event::{PullRequest, Verdict};
use nook_protocol::fix::FixPlan;
use nook_protocol::issue::{NamedIssue, OpenIssues};
use nook_protocol::limit::GateLimit;
use nook_protocol::line_note::LinePlace;
use nook_protocol::project::ProjectName;
use nook_protocol::prompt::NewPrompt;
use nook_protocol::protocol::{Ended, Request, Response};
use nook_protocol::pull_request::{MergeHold, MergeMethod, MergePlan, Plan};
use nook_protocol::queue::Reschedule;
use nook_protocol::scheduler::NewTask;
use nook_protocol::status::{TaskDetails, TaskReport};
use nook_protocol::stop::Stop;
use nook_protocol::task::Seen;
use nook_protocol::task_text::{Stream, TaskText};
use nook_protocol::timeline::Timeline;
use nook_protocol::worktree::{DropOutcome, Outcome};
use nook_words::{said_by_daemon, say};

use crate::Machine;
use crate::clean::{one_line, sentence};
use crate::diff::Patch;
use crate::review::Thing;
use crate::snapshot::{LeadKey, MachineId, ProjectKey, TaskKey};

/// Why there is no answer, in a sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    says: String,
    is_refusal: bool,
    asks_anew: bool,
}

impl Failure {
    pub(crate) fn new(says: impl AsRef<str>) -> Self {
        Self {
            says: sentence(&one_line(&said_by_daemon(says.as_ref()))),
            is_refusal: false,
            asks_anew: false,
        }
    }

    pub(crate) fn gone_on() -> Self {
        Self {
            asks_anew: true,
            ..Self::new(say!("The task has gone on since you opened this."))
        }
    }

    #[must_use]
    pub fn says(&self) -> &str {
        &self.says
    }

    /// Whether the daemon said no, so that nothing was done.
    #[must_use]
    pub fn is_refusal(&self) -> bool {
        self.is_refusal
    }

    /// Whether the task is not what the person was asked about anymore. Nothing was done. The
    /// question has to be asked again about the task as it is now, with what the person wrote.
    #[must_use]
    pub fn asks_anew(&self) -> bool {
        self.asks_anew
    }
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Self {
            is_refusal: Refusal::is_reason_of(&error),
            asks_anew: Refusal::ran_again(&error).is_some(),
            // Nook says first what to do, and then what the system said about it.
            ..Self::new(format!("{error:#}"))
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.says)
    }
}

impl std::error::Error for Failure {}

pub type Answer<T> = Result<T, Failure>;

/// A piece of a log that can still grow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogPiece {
    /// The log begins again, so what was read of it before does not count.
    pub restarts: bool,
    pub bytes: Vec<u8>,
}

/// The answer as `$kind`, or a [`Failure`].
macro_rules! expect {
    ($answer:expr, $pattern:pat => $value:expr) => {
        match $answer? {
            $pattern => Ok($value),
            other => Err(unexpected(other).into()),
        }
    };
}

/// Each method that acts on a task gets the `run` that the person saw, as in
/// [`Task::runs`](nook_protocol::task::Task::runs). It is refused if the task ran again since, and
/// the [`Failure`] then [asks anew](Failure::asks_anew). A push and a merge have the commit of their
/// plan instead.
impl Machine {
    /// Only for the machine that the key names, so that nothing is done to a task of another one
    /// that has the same number.
    fn connect_for(&self, machine: &MachineId) -> Answer<Connection> {
        self.must_be(machine)?;
        self.connect()
    }

    pub(crate) fn must_be(&self, machine: &MachineId) -> Answer<()> {
        if self.id() == *machine {
            Ok(())
        } else {
            Err(Failure::new(say!("this is a task of another computer")))
        }
    }

    fn ask(&self, machine: &MachineId, request: &Request) -> Answer<Response> {
        match self.connect_for(machine)?.request(request)? {
            error @ Response::Error { .. } => Err(unexpected(error).into()),
            answer => Ok(answer),
        }
    }

    /// For what has no method of its own here. It is not for a request that takes over the
    /// connection.
    pub fn request(&self, request: &Request) -> Answer<Response> {
        self.ask(&self.id(), request)
    }

    fn ask_task(&self, key: &TaskKey, request: &Request) -> Answer<TaskReport> {
        expect!(self.ask(&key.machine, request), Response::Task(task) => task)
    }

    /// Everything that was recorded about the task, with its reasons and what helps. The daemon also
    /// looks at the worktree and the branch as they are now.
    pub fn details(&self, key: &TaskKey) -> Answer<TaskDetails> {
        let mut daemon = self.connect_for(&key.machine)?;
        Ok(daemon.task_details(key.project.clone(), key.task)?)
    }

    /// The oldest first.
    pub fn commits(&self, key: &TaskKey) -> Answer<Vec<TaskCommit>> {
        let request = Request::ListCommits {
            project: key.project.clone(),
            task: key.task,
        };
        expect!(self.ask(&key.machine, &request), Response::Commits { commits } => commits)
    }

    pub fn history(&self, key: &TaskKey) -> Answer<Timeline> {
        let request = Request::ShowHistory {
            project: key.project.clone(),
            task: key.task,
        };
        expect!(self.ask(&key.machine, &request), Response::TaskHistory(history) => history)
    }

    fn text(&self, key: &TaskKey, text: TaskText) -> Answer<LogPiece> {
        let mut daemon = self.connect_for(&key.machine)?;
        let read = daemon.whole_text(key.project.clone(), key.task, text, || true);
        let (restarts, bytes) = read?;
        Ok(LogPiece { restarts, bytes })
    }

    /// All changes of the task, as they were checked.
    pub fn diff(&self, key: &TaskKey) -> Answer<Patch> {
        let text = self.text(key, TaskText::Diff)?;
        Ok(Patch::parse(&text.bytes))
    }

    pub fn file(&self, key: &TaskKey, path: &str) -> Answer<Patch> {
        let path = path.to_owned();
        let text = self.text(key, TaskText::File { path })?;
        Ok(Patch::parse(&text.bytes))
    }

    pub fn files(&self, key: &TaskKey, paths: &[String]) -> Answer<Patch> {
        let patches = paths.iter().map(|path| self.file(key, path));
        let patches = patches.collect::<Answer<Vec<_>>>()?;
        let files = patches.into_iter().flat_map(|patch| patch.files);
        Ok(Patch {
            files: files.collect(),
        })
    }

    pub fn commit(&self, key: &TaskKey, hash: &str) -> Answer<Patch> {
        let hash = hash.to_owned();
        let text = self.text(key, TaskText::Commit { hash })?;
        Ok(Patch::parse(&text.bytes))
    }

    /// The bytes after the first `from` ones. The `step` is from
    /// [`StepLog`](nook_protocol::status::StepLog). [`clean::log`](crate::clean::log) makes lines of
    /// them.
    pub fn log(&self, key: &TaskKey, step: &str, stream: Stream, from: u64) -> Answer<LogPiece> {
        self.text(
            key,
            TaskText::Log {
                step: step.to_owned(),
                stream,
                from,
                only_settled: true,
            },
        )
    }

    fn decide(&self, key: &TaskKey, run: u32, verdict: Verdict) -> Answer<Decided> {
        let request = Request::DecideTask {
            project: key.project.clone(),
            task: key.task,
            run: Some(run),
            verdict,
        };
        expect!(
            self.ask(&key.machine, &request),
            Response::TaskDecided { task, is_pushed } => Decided { task: *task, is_pushed }
        )
    }

    /// The `run` is that of the details.
    pub fn approve(&self, key: &TaskKey, run: u32, reason: &str) -> Answer<Decided> {
        let reason = some(reason);
        self.decide(key, run, Verdict::Approved { reason })
    }

    /// The notes on lines that are not settled go along. Without any, it needs a `reason`.
    pub fn reject(&self, key: &TaskKey, run: u32, reason: &str) -> Answer<Decided> {
        let reason = reason.trim().to_owned();
        self.decide(key, run, Verdict::Rejected { reason })
    }

    /// Replaces the note on the line. A blank `text` removes it.
    pub fn note_line(
        &self,
        key: &TaskKey,
        run: u32,
        place: LinePlace,
        text: &str,
    ) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::NoteLine {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                place,
                text: text.to_owned(),
            },
        )
    }

    /// The `number` is that of the note. One that is not `settled` is open again.
    pub fn settle_note(&self, key: &TaskKey, number: u64, settled: bool) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::SettleNote {
                project: key.project.clone(),
                task: key.task,
                number,
                settled,
            },
        )
    }

    /// The thing was on the screen, so every device shows all its reasons as seen.
    pub fn see(&self, key: &TaskKey, run: u32, thing: &Thing) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::SeeReasons {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                reasons: thing.whys.iter().map(|why| why.id.clone()).collect(),
            },
        )
    }

    /// Starts the agent anew. [`Task::text_for_retry`](nook_protocol::task::Task::text_for_retry) is
    /// what to propose as the text. Without an `agent`, it is the one of the last run.
    pub fn retry(
        &self,
        key: &TaskKey,
        run: u32,
        text: &str,
        agent: Option<String>,
    ) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::RetryTask {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                prompt: whole(text),
                agent,
            },
        )
    }

    /// The agent goes on in its conversation. Without a text, it is told to go on.
    pub fn resume(&self, key: &TaskKey, run: u32, text: &str) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::ResumeTask {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                prompt: whole(text),
                or_retry: false,
            },
        )
    }

    pub fn plan_fix(&self, key: &TaskKey) -> Answer<FixPlan> {
        let request = Request::PlanFix {
            project: key.project.clone(),
            task: key.task,
            adds: 0,
        };
        expect!(self.ask(&key.machine, &request), Response::FixPlan(plan) => *plan)
    }

    /// The `plan` is the one that the person saw, and `prompt` its text or what they made of it.
    pub fn fix(
        &self,
        key: &TaskKey,
        run: u32,
        plan: &FixPlan,
        prompt: &str,
        agent: Option<String>,
    ) -> Answer<TaskReport> {
        if prompt.trim().is_empty() {
            return Err(Failure::new(say!("The prompt is empty.")));
        }
        self.ask_task(
            key,
            &Request::FixTask {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                faults: plan.faults(),
                prompt: prompt.to_owned(),
                as_of: plan.as_of,
                agent,
            },
        )
    }

    /// Runs the gates again. With `more_time`, such as what
    /// [`TaskDetails::did_not_finish`] proposes, only those without a result. `seen` is the commit
    /// of `by_hand` in the details that the person saw, if there is one.
    pub fn recheck(
        &self,
        key: &TaskKey,
        run: u32,
        more_time: Vec<GateLimit>,
        seen: Option<String>,
    ) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::RecheckTask {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                more_time,
                seen,
            },
        )
    }

    /// Brings in the last changes of the earlier tasks.
    pub fn update(&self, key: &TaskKey, run: u32) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::UpdateTask {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
            },
        )
    }

    /// Returns before the task has ended, which the snapshot shows.
    pub fn stop(&self, key: &TaskKey, run: u32) -> Answer<()> {
        let request = Request::Interrupt {
            project: key.project.clone(),
            task: key.task,
            run: Some(run),
        };
        expect!(self.ask(&key.machine, &request), Response::InterruptRequested => ())
    }

    /// Gives the task up. Its branch stays.
    pub fn drop_task(&self, key: &TaskKey, run: u32, note: &str) -> Answer<Ended<DropOutcome>> {
        let request = Request::DropTask {
            project: key.project.clone(),
            task: key.task,
            run: Some(run),
            note: some(note),
        };
        expect!(self.ask(&key.machine, &request), Response::TaskDropped(ended) => ended)
    }

    /// Removes the worktree of a finished task, and its branch if that is merged.
    pub fn clean(&self, key: &TaskKey, run: u32) -> Answer<Ended<Outcome>> {
        let request = Request::CleanTask {
            project: key.project.clone(),
            task: key.task,
            run: Some(run),
        };
        expect!(self.ask(&key.machine, &request), Response::TaskCleaned(ended) => ended)
    }

    /// The priority, the agent, and what it waits for, of a task that has not started.
    pub fn change(&self, key: &TaskKey, run: u32, change: Reschedule) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::ChangeTask {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                change,
            },
        )
    }

    /// See [`Task::prompt_edit`](nook_protocol::task::Task::prompt_edit).
    pub fn edit_prompt(&self, key: &TaskKey, run: u32, new: NewPrompt) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::EditPrompt {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                new,
            },
        )
    }

    /// Keeps nook from resuming the task by itself once the limit of the plan is over.
    pub fn decline_resume(&self, key: &TaskKey, run: u32) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::DeclineResume {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
            },
        )
    }

    /// The agents of the project. The first one is the default.
    pub fn agents(&self, key: &ProjectKey) -> Answer<Vec<String>> {
        let request = Request::ListAgents {
            project: key.project.clone(),
        };
        expect!(self.ask(&key.machine, &request), Response::Agents { agents } => agents)
    }

    /// `new.project` is that of a project of this machine.
    pub fn new_task(&self, new: NewTask) -> Answer<TaskReport> {
        expect!(self.request(&Request::Run(new)), Response::Task(task) => task)
    }

    pub(crate) fn tasks(&self, key: &ProjectKey) -> Answer<Vec<TaskReport>> {
        let request = Request::ListTasks {
            project: key.project.clone(),
        };
        expect!(self.ask(&key.machine, &request), Response::Tasks { tasks, .. } => tasks)
    }

    pub fn plan_pull_request(&self, key: &TaskKey) -> Answer<Plan> {
        let request = Request::PlanPullRequest {
            project: key.project.clone(),
            task: key.task,
        };
        expect!(self.ask(&key.machine, &request), Response::PullRequestPlan(plan) => *plan)
    }

    /// The `plan` is the one that the person saw. It pushes, and opens a pull request unless the
    /// branch has an open one.
    pub fn open_pull_request(
        &self,
        key: &TaskKey,
        plan: &Plan,
        title: &str,
        draft: bool,
    ) -> Answer<PullRequest> {
        let request = Request::OpenPullRequest {
            project: key.project.clone(),
            task: key.task,
            target: plan.target.clone(),
            title: title.trim().to_owned(),
            draft,
        };
        expect!(
            self.ask(&key.machine, &request),
            Response::PullRequest { pull_request, .. } => *pull_request
        )
    }

    pub fn plan_merge(&self, key: &TaskKey) -> Answer<MergePlan> {
        let request = Request::PlanMerge {
            project: key.project.clone(),
            task: key.task,
        };
        expect!(self.ask(&key.machine, &request), Response::MergePlan(plan) => *plan)
    }

    /// The `plan` is the one that the person saw. The method is one of it, or `None` if it has none.
    pub fn merge(
        &self,
        key: &TaskKey,
        plan: &MergePlan,
        method: Option<MergeMethod>,
    ) -> Answer<TaskReport> {
        if method.is_none() && !plan.target.into_queue {
            return Err(Failure::new(say!("The repository allows no merge.")));
        }
        self.ask_task(
            key,
            &Request::MergePullRequest {
                project: key.project.clone(),
                task: key.task,
                target: plan.target.clone(),
                method,
            },
        )
    }

    /// Keeps Nook from merging the task by itself.
    pub fn hold_merge(&self, key: &TaskKey) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::HoldMerge {
                project: key.project.clone(),
                task: key.task,
                run: None,
                held: true,
                shown: Vec::new(),
            },
        )
    }

    /// Ends what the person was `shown`, and not what came after that.
    pub fn let_nook_merge(
        &self,
        key: &TaskKey,
        run: u32,
        shown: &[MergeHold],
    ) -> Answer<TaskReport> {
        let seen = Seen {
            task: key.task,
            run: Some(run),
        };
        let request = Request::release_merge(key.project.clone(), seen, shown);
        self.ask_task(key, &request)
    }

    /// Closes it without a merge. The `reason` becomes a comment.
    pub fn close_pull_request(
        &self,
        key: &TaskKey,
        run: u32,
        number: u64,
        reason: &str,
    ) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::ClosePullRequest {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
                number,
                reason: some(reason),
            },
        )
    }

    /// The open ones, the newest first.
    pub fn issues(&self, key: &ProjectKey) -> Answer<OpenIssues> {
        let request = Request::ListIssues {
            project: key.project.clone(),
        };
        expect!(self.ask(&key.machine, &request), Response::OpenIssues(issues) => issues)
    }

    pub fn issue(&self, key: &ProjectKey, number: u64) -> Answer<NamedIssue> {
        let request = Request::ReadIssue {
            project: key.project.clone(),
            number,
        };
        expect!(self.ask(&key.machine, &request), Response::Issue(issue) => issue)
    }

    /// Asks the agents now. The answer comes with the usage that is followed.
    pub fn refresh_usage(&self) -> Answer<()> {
        expect!(self.request(&Request::RefreshUsage), Response::RefreshRequested => ())
    }

    /// No agent and no gate starts until the project is started again. Returns the stop that holds.
    pub fn stop_project(&self, key: &ProjectKey, reason: &str) -> Answer<Option<Stop>> {
        let request = Request::StopProject {
            project: key.project.clone(),
            reason: some(reason),
            now: false,
        };
        expect!(self.ask(&key.machine, &request), Response::ProjectStop { stop } => stop)
    }

    pub fn start_project(&self, key: &ProjectKey) -> Answer<()> {
        let request = Request::StartProject {
            project: key.project.clone(),
        };
        expect!(self.ask(&key.machine, &request), Response::ProjectStop { .. } => ())
    }

    /// Starts a conversation about a task that has stopped. [`Machine::attach`] then shows it.
    pub fn start_conversation(&self, key: &TaskKey, run: u32) -> Answer<TaskReport> {
        self.ask_task(
            key,
            &Request::StartConversation {
                project: key.project.clone(),
                task: key.task,
                run: Some(run),
            },
        )
    }

    /// Ends the conversation that is open here, and then the gates run.
    pub fn finish_conversation(&self, key: &TaskKey) -> Answer<()> {
        let snapshot = self.snapshot();
        // The daemon can have begun it before this has heard of that.
        let open = snapshot.task(key).filter(|task| task.has_open_talk());
        let request = Request::FinishSession {
            project: key.project.clone(),
            task: key.task,
            run: open.map(|task| task.runs),
        };
        expect!(self.ask(&key.machine, &request), Response::FinishRequested => ())
    }

    /// What the agent has changed since the conversation started. `None` if that is still what the
    /// computation `known` had. Returns the number of the computation too.
    pub fn changes_so_far(
        &self,
        key: &TaskKey,
        known: Option<u64>,
    ) -> Answer<(u64, Option<ChangesSoFar>)> {
        let request = Request::ShowChanges {
            project: key.project.clone(),
            task: key.task,
            known,
        };
        expect!(
            self.ask(&key.machine, &request),
            Response::Changes { computation, changes } => (computation, changes)
        )
    }

    /// Starts the program of the lead unless it runs. [`Machine::attach_lead`] then shows it. The
    /// answer has the projects of its group that the program was told of when it started.
    pub fn start_lead(&self, key: &LeadKey) -> Answer<Vec<ProjectName>> {
        let request = Request::StartLead { of: key.of.clone() };
        expect!(self.ask(&key.machine, &request), Response::LeadStarted { projects } => projects)
    }

    /// Ends the conversation with the lead. The next one begins anew.
    pub fn clear_lead(&self, key: &LeadKey) -> Answer<()> {
        let request = Request::ClearLead { of: key.of.clone() };
        expect!(self.ask(&key.machine, &request), Response::LeadCleared { .. } => ())
    }
}

/// What became of a task after an approval or a rejection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    pub task: TaskReport,
    /// Whether nook now pushes the task to a pull request without being asked.
    pub is_pushed: bool,
}

fn some(text: &str) -> Option<String> {
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

/// An agent gets the text as it was written.
fn whole(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| text.to_owned())
}
