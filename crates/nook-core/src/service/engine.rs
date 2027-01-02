//! What the daemon does with a request. The engine knows nothing of sockets, connections or JSON
//! lines.

use std::sync::Arc;

use nook_agent::{Kind, Said};
use tokio::sync::watch;

use crate::Error;
use crate::records::status::TaskReport;
use crate::records::store::EventStore;
use crate::records::task::Seen;
use crate::repository::project::ProjectName;
use crate::run::usage::Meter;
use crate::service::peer::Peer;
use crate::service::protocol::{ErrorCode, Reply, Request, Response, hello};
use crate::service::scheduler::Scheduler;
use crate::system::error::describe;

#[derive(Debug)]
pub struct Engine {
    scheduler: Scheduler,
    meter: Arc<Meter>,
    answering: watch::Sender<usize>,
}

#[derive(Debug)]
pub(crate) struct Answering<'a>(&'a watch::Sender<usize>);

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl Engine {
    #[must_use]
    pub fn new(scheduler: Scheduler) -> Self {
        let tell_usage = Kind::all().filter(|kind| kind.usage().is_some());
        Self {
            scheduler,
            meter: Arc::new(Meter::new(tell_usage)),
            answering: watch::Sender::new(0),
        }
    }

    pub(crate) fn begin_answer(&self) -> Answering<'_> {
        self.answering.send_modify(|count| *count += 1);
        Answering(&self.answering)
    }

    pub(crate) async fn all_answered(&self) {
        let mut answering = self.answering.subscribe();
        let _ = answering.wait_for(|&count| count == 0).await;
    }

    #[cfg(test)]
    pub(crate) fn idle() -> Self {
        Self::new(Scheduler::new(
            crate::system::paths::NookDir::new("/nonexistent"),
            Arc::default(),
            std::iter::empty::<(&str, &str)>().collect(),
        ))
    }

    #[must_use]
    pub fn active_tasks(&self) -> u32 {
        self.scheduler.active_tasks()
    }

    pub(crate) fn meter(&self) -> &Arc<Meter> {
        &self.meter
    }

    /// Refuses what `peer` may not ask for because it is an agent.
    pub async fn handle(&self, request: Request, peer: Peer) -> Reply {
        let answered = async {
            let supervisor = self.scheduler.supervisor();
            let to_know = self.scheduler.to_know_before(&request).await?;
            let is_person = peer.ensure_may_ask(&request, to_know, supervisor).await?;
            let project = request.project().cloned();
            Ok(match (self.answer(request, is_person).await?, project) {
                (Reply::One(response), Some(project)) => {
                    Reply::One(self.as_of_now(project, response).await)
                }
                (reply, _) => reply,
            })
        };
        answered.await.unwrap_or_else(|error: Error| {
            let code = match error {
                Error::TaskRanAgain { last, .. } => ErrorCode::TaskRanAgain { last },
                _ => ErrorCode::RequestFailed,
            };
            Reply::One(Response::error(code, describe(&error)))
        })
    }

    /// Every answer goes through here, so that no request has to think of why its tasks wait.
    async fn as_of_now(&self, project: ProjectName, mut response: Response) -> Response {
        let told = self.scheduler.blocking(move |scheduler| {
            scheduler.tell_why_now(&project, response.tasks_mut());
            response
        });
        told.await
    }

    #[expect(clippy::too_many_lines, reason = "it has one arm for each request")]
    async fn answer(&self, request: Request, is_person: bool) -> Result<Reply, Error> {
        let s = &if is_person {
            self.scheduler.clone()
        } else {
            self.scheduler.for_a_lead()
        };
        let response = match request {
            Request::Hello { protocol } => hello(self, protocol),
            Request::Ping => Response::Pong,
            // These take over the connection.
            first @ (Request::Subscribe { .. } | Request::Unsubscribe { .. }) => {
                return Ok(Reply::Follow(s.clone(), first));
            }
            Request::Attach {
                project,
                task,
                size,
                place,
            } => {
                let attachment = s.attach(project, task, size).await?;
                return Ok(Reply::Session(attachment.from(place)));
            }
            Request::AttachLead { of, size, place } => {
                let attachment = s.attach_lead(of, size).await?;
                return Ok(Reply::Session(attachment.from(place)));
            }
            Request::WatchUsage => {
                // The client says also elsewhere than in the dialog which login new agents use.
                s.look_again_at_accounts().await;
                return Ok(Reply::Usage(self.meter.watch(s.accounts())));
            }
            Request::WatchProjects => return Ok(Reply::Projects(s.watch_projects())),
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
            Request::FinishSession { project, task, run } => {
                s.finish_session(project, Seen { task, run }).await?;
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
            Request::Interrupt { project, task, run } => {
                s.interrupt(project, Seen { task, run }).await?;
                Response::InterruptRequested
            }
            Request::StopTask { project, task, run } => {
                s.stop(&project, Seen { task, run }).await?.into()
            }
            Request::ListTasks { project } => {
                let tasks = s.tasks(&project).await?;
                let stop = s.with_store(&project, EventStore::stop).await?;
                let issues = s.with_store(&project, EventStore::issue_sync).await?;
                Response::Tasks {
                    next: s.next_of(&project, &tasks).await?,
                    tasks,
                    issues: issues.map(Box::new),
                    stop: stop.map(Box::new),
                    hints: s.kind_hints(&project).await,
                }
            }
            Request::ChangeTask {
                project,
                task,
                run,
                change,
            } => s
                .change_task(project, Seen { task, run }, change)
                .await?
                .into(),
            Request::EditPrompt {
                project,
                task,
                run,
                new,
            } => s
                .edit_prompt(project, Seen { task, run }, new)
                .await?
                .into(),
            Request::DeclineResume { project, task, run } => {
                s.decline_resume(project, Seen { task, run }).await?.into()
            }
            Request::ShowTask {
                project,
                task,
                only_recorded,
            } => {
                let details = if only_recorded {
                    s.recorded_details(&project, task).await?
                } else {
                    s.task_details(&project, task).await?
                };
                Response::TaskDetails(Box::new(details))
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
            Request::CleanTask { project, task, run } => {
                Response::TaskCleaned(s.clean(project, Seen { task, run }).await?)
            }
            Request::DropTask {
                project,
                task,
                run,
                note,
            } => Response::TaskDropped(s.drop_task(project, Seen { task, run }, note).await?),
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
                run,
                more_time,
                seen,
            } => {
                s.recheck_seen(project, Seen { task, run }, more_time, seen)
                    .await?
            }
            .into(),
            Request::UpdateTask { project, task, run } => {
                s.update(project, Seen { task, run }).await?.into()
            }
            Request::RetryTask {
                project,
                task,
                run,
                prompt,
                agent,
            } => s
                .retry(project, Seen { task, run }, prompt, agent)
                .await?
                .into(),
            Request::ResumeTask {
                project,
                task,
                run,
                prompt,
                or_retry,
            } => s
                .resume(project, Seen { task, run }, prompt, or_retry)
                .await?
                .into(),
            Request::PlanFix {
                project,
                task,
                adds,
            } => Response::FixPlan(Box::new(s.plan_fix(project, task, adds).await?)),
            Request::FixTask {
                project,
                task,
                run,
                faults,
                prompt,
                as_of,
                agent,
            } => {
                let fix = s.fix(project, Seen { task, run }, faults, prompt, as_of, agent);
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
            Request::HoldMerge {
                project,
                task,
                run,
                held,
                shown,
            } => s
                .hold_merge(project, Seen { task, run }, held, shown)
                .await?
                .into(),
            Request::ClosePullRequest {
                project,
                task,
                run,
                number,
                reason,
            } => s
                .close_pull_request(project, Seen { task, run }, number, reason)
                .await?
                .into(),
            Request::DraftIssue { project, task, run } => {
                Response::IssueDraft(Box::new(s.draft_issue(project, task, run).await?))
            }
            Request::OpenIssue {
                project,
                task,
                confirmed,
            } => Response::IssueOpened(s.open_issue(project, task, confirmed).await?),
            Request::StartConversation { project, task, run } => s
                .start_conversation(project, Seen { task, run })
                .await?
                .into(),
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
            Request::StartLead { of } => Response::LeadStarted {
                projects: s.start_lead(of).await?,
            },
            Request::ClearLead { of } => Response::LeadCleared {
                was_there: s.clear_lead(of).await?,
            },
            Request::FollowChat { of, last } => match s.follow_chat(of, last).await {
                Ok(follower) => return Ok(Reply::Chat(Box::new(follower))),
                Err(error @ Error::NoChat) => Response::error(ErrorCode::NoChat, describe(&error)),
                Err(error) => return Err(error),
            },
            Request::AnswerAgent {
                of,
                question,
                reply,
            } => {
                let terminal = s.talk_with(of).await?;
                let outcome = terminal.talk.answer(&question, reply).await?;
                Response::AgentAnswered { outcome }
            }
            Request::SayToAgent {
                of,
                recording,
                id,
                text,
                erase,
            } => {
                let terminal = s.talk_with(of).await?;
                let outcome = terminal.hand_over(&recording, id, &text, erase).await?;
                Response::AgentTold { outcome }
            }
            Request::BreakOffAgent { of, recording } => Response::AgentBrokenOff {
                was_working: s.talk_with(of).await?.break_off(&recording).await,
            },
            Request::HearAgent { secret, message } => {
                if let Said::AsksPerson(asking) = message.said {
                    let asks = s.blocking(move |s| {
                        let transcript = message.transcript.as_deref();
                        s.hooks().ask_person(&secret, asking, transcript)
                    });
                    return Ok(Reply::Asks(Box::new(asks.await?)));
                }
                let answer = s.blocking(move |s| s.hooks().hear(&secret, message));
                Response::OperationAnswered(answer.await?)
            }
            Request::RestartDaemon => Response::RestartPlanned {
                active_tasks: s.plan_restart(),
            },
        };
        Ok(Reply::One(response))
    }
}

#[cfg(test)]
mod tests;
