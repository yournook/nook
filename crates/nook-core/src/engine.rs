//! The Core Engine: what the daemon does with a request, independent of how
//! the request arrived.
//!
//! The engine knows nothing of sockets, connections or JSON lines. The daemon
//! reaches it through [`crate::protocol::Session`], and the TUI of a later
//! phase can call it directly.

use std::sync::Arc;

use nook_agent::Kind;
use tokio::sync::watch;

use crate::Error;
use crate::behind::Planned;
use crate::error::describe;
use crate::peer::Peer;
use crate::project::ProjectName;
use crate::protocol::{ErrorCode, Reply, Request, Response, hello};
use crate::scheduler::Scheduler;
use crate::status::TaskReport;
use crate::store::EventStore;
use crate::usage::Meter;

/// Runs requests and returns their replies.
#[derive(Debug)]
pub struct Engine {
    scheduler: Scheduler,
    meter: Arc<Meter>,
    /// How many requests are being answered.
    answering: watch::Sender<usize>,
}

/// A request that is being answered, until this is dropped.
#[derive(Debug)]
pub(crate) struct Answering<'a>(&'a watch::Sender<usize>);

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl Engine {
    /// An engine that runs its tasks with `scheduler`.
    #[must_use]
    pub fn new(scheduler: Scheduler) -> Self {
        let tell_usage = Kind::all().filter(|kind| kind.usage().is_some());
        Self {
            scheduler,
            meter: Arc::new(Meter::new(tell_usage)),
            answering: watch::Sender::new(0),
        }
    }

    /// Counts a request until its answer is written.
    pub(crate) fn begin_answer(&self) -> Answering<'_> {
        self.answering.send_modify(|count| *count += 1);
        Answering(&self.answering)
    }

    /// Waits until every request is answered.
    pub(crate) async fn all_answered(&self) {
        let mut answering = self.answering.subscribe();
        // It fails only without the sender, which is in here.
        let _ = answering.wait_for(|&count| count == 0).await;
    }

    /// An engine that has no project and no task.
    #[cfg(test)]
    pub(crate) fn idle() -> Self {
        Self::new(Scheduler::new(
            crate::paths::NookDir::new("/nonexistent"),
            Arc::default(),
            std::iter::empty::<(&str, &str)>().collect(),
        ))
    }

    /// The number of active tasks of every project: those in Preparing,
    /// Running, or Verifying.
    #[must_use]
    pub fn active_tasks(&self) -> u32 {
        self.scheduler.active_tasks()
    }

    /// What finds out the usage.
    pub(crate) fn meter(&self) -> &Arc<Meter> {
        &self.meter
    }

    /// Does what `request` asks, unless `peer`, which has sent it, is an agent that may not
    /// ask for this, and returns the reply for the client.
    pub async fn handle(&self, request: Request, peer: Peer) -> Reply {
        let answered = async {
            let supervisor = self.scheduler.supervisor();
            peer.ensure_may_ask(&request, supervisor).await?;
            let project = request.project().cloned();
            Ok(match (self.answer(request).await?, project) {
                (Reply::One(response), Some(project)) => {
                    Reply::One(self.as_of_now(project, response).await)
                }
                (reply, _) => reply,
            })
        };
        answered.await.unwrap_or_else(|error: Error| {
            Reply::One(Response::error(ErrorCode::RequestFailed, describe(&error)))
        })
    }

    /// The `response` about `project` in which each task says why it waits now. Every answer goes
    /// through here, so no request has to think of it.
    async fn as_of_now(&self, project: ProjectName, mut response: Response) -> Response {
        let told = self.scheduler.blocking(move |scheduler| {
            scheduler.tell_why_now(&project, response.tasks_mut());
            response
        });
        told.await
    }

    #[expect(clippy::too_many_lines, reason = "it has one arm for each request")]
    async fn answer(&self, request: Request) -> Result<Reply, Error> {
        let s = &self.scheduler;
        let response = match request {
            Request::Hello { protocol } => hello(self, protocol),
            Request::Ping => Response::Pong,
            // These take over the connection.
            Request::Subscribe { project, after } => {
                return Ok(Reply::Subscription(s.subscribe(project, after).await?));
            }
            Request::Attach {
                project,
                task,
                size,
            } => return Ok(Reply::Session(s.attach(project, task, size).await?)),
            Request::AttachLead { lead, size } => {
                return Ok(Reply::Session(s.attach_lead(lead, size).await?));
            }
            Request::WatchUsage => {
                // The client says also elsewhere than in the dialog which login new agents use.
                s.look_again_at_accounts().await;
                return Ok(Reply::Usage(self.meter.watch(s.accounts())));
            }
            Request::WatchProjects => return Ok(Reply::Projects(s.watch_projects())),
            Request::TryGates { dir } => return Ok(Reply::Trial(s.try_gates(dir).await?)),
            Request::RefreshProjects => {
                s.projects_changed();
                Response::RefreshRequested
            }
            Request::RefreshUsage => {
                self.meter.refresh();
                s.look_again_at_accounts().await;
                Response::RefreshRequested
            }
            Request::ListAccounts => Response::Accounts(s.list_accounts().await?),
            Request::AddAccount { kind, name, size } => {
                return Ok(Reply::SignIn(s.add_account(kind, name, size).await?));
            }
            Request::UseAccount(account) => Response::Accounts(s.use_account(account).await?),
            Request::RenameAccount { account, name } => {
                Response::Accounts(s.rename_account(account, name).await?)
            }
            Request::RemoveAccount {
                account,
                without_sign_out,
            } => Response::Accounts(s.remove_account(account, without_sign_out).await?),
            Request::Run(new) => s.request(new).await?.into(),
            Request::RunAll {
                project,
                tasks,
                only_check,
                file,
            } => s.request_all(project, tasks, only_check, file).await?,
            Request::FinishSession { project, task } => {
                s.finish_session(project, task).await?;
                Response::FinishRequested
            }
            Request::ShowChanges {
                project,
                task,
                known,
            } => {
                let (computation, changes) = s.changes_so_far(project, task, known).await?;
                Response::Changes {
                    computation,
                    changes,
                }
            }
            Request::Wait { project, task } => s.wait(&project, task).await?.into(),
            Request::Interrupt { project, task } => {
                s.interrupt(project, task).await?;
                Response::InterruptRequested
            }
            Request::StopTask { project, task } => s.stop(&project, task).await?.into(),
            Request::ListTasks { project } => {
                let tasks = s.tasks(&project).await?;
                let stop = s.with_store(&project, EventStore::stop).await?;
                let retry_stop = s.with_store(&project, EventStore::retry_stop).await?;
                let issues = s.with_store(&project, EventStore::issue_sync).await?;
                Response::Tasks {
                    next: s.next_of(&project, &tasks).await?,
                    tasks,
                    issues: issues.map(Box::new),
                    stop: stop.map(Box::new),
                    retry_stop,
                    hints: s.kind_hints(&project).await,
                    disk: s.project_disk_use(&project).await.map(Box::new),
                }
            }
            Request::ChangeTask {
                project,
                task,
                change,
            } => s.change_task(project, task, change).await?.into(),
            Request::EditPrompt { project, task, new } => {
                s.edit_prompt(project, task, new).await?.into()
            }
            Request::DeclineResume { project, task } => {
                s.decline_resume(project, task).await?.into()
            }
            Request::ShowTask { project, task } => {
                Response::TaskDetails(Box::new(s.task_details(&project, task).await?))
            }
            Request::ReadText {
                project,
                task,
                text,
            } => return Ok(Reply::Text(s.read_text(project, task, text).await?)),
            Request::CountOperations { project, task, run } => {
                let (total, is_cut) = s.count_operations(&project, task, run).await?;
                Response::OperationsCounted { total, is_cut }
            }
            Request::ListCommits { project, task } => Response::Commits {
                commits: s.commits(&project, task).await?,
            },
            Request::ShowHistory { project, task } => {
                Response::TaskHistory(s.timeline(&project, task).await?)
            }
            Request::ShowProjectHistory { project } => {
                Response::ProjectHistory(s.project_history(&project).await?)
            }
            Request::PlanBehind {
                project,
                task,
                way,
                seen,
            } => match s.plan_behind(project, task, way, seen).await? {
                Planned::Shown(behind, titles) => Response::Behind { behind, titles },
                Planned::Changed(tasks) => Response::BehindChanged { tasks },
            },
            Request::CleanTask { project, task } => {
                Response::TaskCleaned(s.clean(project, task).await?)
            }
            Request::DropTask {
                project,
                task,
                note,
            } => Response::TaskDropped(s.drop_task(project, task, note).await?),
            Request::DecideTask {
                project,
                task,
                run,
                verdict,
            } => {
                let (task, is_pushed) = s.decide(project, task, run, verdict).await?;
                Response::TaskDecided {
                    task: Box::new(task.into()),
                    is_pushed,
                }
            }
            Request::RecheckTask {
                project,
                task,
                more_time,
                seen,
            } => { s.recheck_seen(project, task, more_time, seen).await? }.into(),
            Request::UpdateTask { project, task } => s.update(project, task).await?.into(),
            Request::RetryTask {
                project,
                task,
                prompt,
                agent,
            } => s.retry(project, task, prompt, agent).await?.into(),
            Request::ResumeTask {
                project,
                task,
                prompt,
                or_retry,
            } => s.resume(project, task, prompt, or_retry).await?.into(),
            Request::PlanFix {
                project,
                task,
                adds,
            } => Response::FixPlan(Box::new(s.plan_fix(project, task, adds).await?)),
            Request::FixTask {
                project,
                task,
                faults,
                prompt,
                as_of,
                agent,
            } => {
                let fix = s.fix(project, task, faults, prompt, as_of, agent);
                fix.await?.into()
            }
            Request::ListIssues { project } => Response::OpenIssues(s.open_issues(project).await?),
            Request::ReadIssue { project, number } => {
                Response::Issue(s.named_issue(project, number).await?)
            }
            Request::SyncIssues { project } => {
                let (issues, tasks) = s.sync_issues(project).await?;
                Response::IssuesSynced {
                    issues,
                    tasks: tasks.into_iter().map(TaskReport::from).collect(),
                }
            }
            Request::PlanIssues { project, numbers } => Response::IssuesPlanned {
                issues: s.plan_issues(project, numbers).await?,
            },
            Request::PlanAgreement { project, number } => {
                Response::AgreementPlan(Box::new(s.plan_agreement(project, number).await?))
            }
            Request::AgreeToIssue { project, issue } => {
                s.agree_to_issue(project, issue).await?;
                Response::AgreementRecorded
            }
            Request::PlanPullRequest { project, task } => {
                Response::PullRequestPlan(Box::new(s.plan_pull_request(project, task).await?))
            }
            Request::OpenPullRequest {
                project,
                task,
                target,
                title,
                draft,
            } => {
                let opened = s.open_pull_request(project, task, target, title, draft);
                let (task, pull_request) = opened.await?;
                Response::PullRequest {
                    task: Box::new(task.into()),
                    pull_request: Box::new(pull_request),
                }
            }
            Request::PlanMerge { project, task } => {
                Response::MergePlan(Box::new(s.plan_merge(project, task).await?))
            }
            Request::MergePullRequest {
                project,
                task,
                target,
                method,
            } => s
                .merge_pull_request(project, task, target, method)
                .await?
                .into(),
            Request::ClosePullRequest {
                project,
                task,
                number,
                reason,
            } => s
                .close_pull_request(project, task, number, reason)
                .await?
                .into(),
            Request::RerunCi { project, task } => {
                Response::ChecksRunAgain(s.rerun_ci(project, task).await?)
            }
            Request::DraftIssue { project, task, run } => {
                Response::IssueDraft(Box::new(s.draft_issue(project, task, run).await?))
            }
            Request::OpenIssue {
                project,
                task,
                confirmed,
            } => Response::IssueOpened(s.open_issue(project, task, confirmed).await?),
            Request::StartConversation { project, task } => {
                s.start_conversation(project, task).await?.into()
            }
            Request::DeleteLogs { project, task } => Response::LogsDeleted {
                tasks: s.delete_logs(project, task).await?,
            },
            Request::ListProjects { dir } => Response::Projects(s.projects(dir).await?),
            Request::FindProject { key } => Response::Project(s.find_project(key).await?),
            Request::RenameProject { project, name } => {
                Response::Project(s.rename_project(project, name).await?)
            }
            Request::ListAgents { project } => Response::Agents {
                agents: s.agents(project).await?,
            },
            Request::FindRepositories { first } => Response::Repositories {
                folders: s.repositories(first).await?,
            },
            Request::ProposeProject { dir, presets } => Response::ProjectProposed {
                file: s.propose_project(dir, presets).await?,
            },
            Request::AddProject { dir, nook_toml } => {
                Response::ProjectAdded(s.add_project(dir, nook_toml).await?)
            }
            Request::RemoveProject { project } => Response::ProjectRemoved {
                removed_group: s.remove_project(project).await?,
            },
            Request::ArrangeProject {
                project,
                name,
                group,
            } => Response::ProjectArranged(s.arrange_project(project, name, group).await?),
            Request::AddGroup { name, projects } => {
                Response::GroupChanged(s.add_group(name, projects).await?)
            }
            Request::RenameGroup { group, name } => {
                Response::GroupChanged(s.rename_group(group, name).await?)
            }
            Request::RemoveGroup { group } => Response::GroupChanged(s.remove_group(group).await?),
            Request::StopProject {
                project,
                reason,
                now,
            } => Response::ProjectStop {
                stop: Some(s.stop_project(project, reason, now).await?),
            },
            Request::StartProject { project } => {
                s.start_project(project).await?;
                Response::ProjectStop { stop: None }
            }
            Request::AllowRetries { project } => {
                s.allow_retries(project).await?;
                Response::RetryStop { stop: None }
            }
            Request::StartLead { lead } => Response::Lead(s.start_lead(lead).await?),
            Request::ShowLead { lead } => Response::Lead(s.show_lead(lead).await?),
            Request::ListLeadTasks { lead, conversation } => {
                let (tasks, unread) = s.lead_tasks(lead, conversation).await?;
                Response::LeadTasks { tasks, unread }
            }
            Request::ListLeads => Response::Leads {
                leads: s.leads().await?,
            },
            Request::ClearLead { lead } => Response::LeadCleared(s.clear_lead(lead).await?),
            Request::ReadLeadLog { lead, conversation } => {
                return Ok(Reply::Text(s.read_lead_log(lead, conversation).await?));
            }
            Request::HearAgent { secret, message } => s.hear(secret, message).await?,
            Request::AddLeadTask { secret, task } => {
                Response::LeadTaskAdded(s.add_lead_task(&secret, task).await?)
            }
            Request::DraftLeadPlan { secret, plan } => {
                Response::LeadPlan(s.draft_lead_plan(&secret, plan).await?)
            }
            Request::ReadLeadIssues { secret, issues } => Response::LeadAnswered {
                text: s.read_lead_issues(&secret, issues).await?,
            },
            Request::SuggestLeadTasks { secret, list } => Response::LeadAnswered {
                text: s.suggest_lead_tasks(&secret, list).await?,
            },
            Request::ReadStoppedTasks { secret, stopped } => Response::LeadAnswered {
                text: s.read_stopped_tasks(&secret, stopped).await?,
            },
            Request::TakeSmallStep { secret, step } => Response::LeadAnswered {
                text: s.take_small_step(&secret, step).await?,
            },
            Request::ShowLeadSuggestions { lead } => Response::LeadAnswered {
                text: s.lead_suggestions(lead).await?,
            },
            Request::ShowLeadPlan {
                lead,
                conversation,
                number,
            } => Response::LeadPlan(s.lead_plan(lead, conversation, number).await?),
            Request::LetLead {
                lead,
                issues,
                small_things,
            } => Response::LeadMay(s.let_lead(lead, issues, small_things).await?),
            Request::AddLeadPlan {
                lead,
                conversation,
                number,
                read,
                only_check,
            } => {
                s.add_lead_plan(lead, conversation, number, read, only_check)
                    .await?
            }
            Request::TurnDownLeadPlan {
                lead,
                conversation,
                number,
            } => Response::LeadPlan(s.turn_down_lead_plan(lead, conversation, number).await?),
            Request::RestartDaemon => Response::RestartPlanned {
                active_tasks: s.plan_restart(),
            },
        };
        Ok(Reply::One(response))
    }
}

#[cfg(test)]
mod tests;
