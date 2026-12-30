//! What a dialog asks the daemon for: what it shows first, and what it is confirmed with.

use nook_protocol::board::Group;
use nook_protocol::event::Verdict;
use nook_protocol::pattern::PathPattern;
use nook_protocol::protocol::Request;
use nook_protocol::scheduler::{NewTask, Work};

use super::fix::request_for_fix;
use super::issue::request_for_issue;
use super::merge::request_for_merge;
use super::pull_request::request_for_pull_request;
use super::recheck::more_time;
use super::{Form, Known, Purpose, Row};
use crate::action::Action;
use crate::app::{App, Link};
use crate::asker::{Ask, Then, Want};
use crate::issues::Way;
use crate::project_group::Card;
use crate::prompt_form;

impl App {
    /// Reads which agents there are, if `form` has a row for them, or will have one.
    pub(crate) fn ask_for_agents(&mut self, form: &Form) {
        if form.rows().contains(&Row::Agent) || form.purpose == Purpose::New {
            let project = self.spaces.shown().project.clone();
            self.asks.push(Ask {
                want: Want::Agents(project),
                then: Then::Agents { form: form.number },
            });
        }
    }

    /// Finds out what a pull request, a merge, a fix, or an issue would
    /// be, or whether a task can be resumed, if `form` is for one.
    pub(super) fn ask_for_plan(&mut self, form: &mut Form) {
        let error = self.ensure_same_version().err();
        let can_ask = error.is_none();
        let project = self.spaces.shown().project.clone();
        let request = match form.purpose {
            Purpose::Issue(task) => {
                form.issue.draft.said = error.map(Err);
                let run = form.issue.run;
                Request::DraftIssue { project, task, run }
            }
            Purpose::Act(Action::Fix, task) => {
                form.fix.plan.said = error.map(Err);
                Request::PlanFix {
                    project,
                    task,
                    adds: 0,
                }
            }
            // The record of the conversation can be gone since the details were read.
            Purpose::Act(Action::Resume, task) => {
                form.resume.possible.said = error.map(Err);
                Request::ShowTask { project, task }
            }
            Purpose::Act(Action::PullRequest, task) => {
                form.pull_request.plan.said = error.map(Err);
                Request::PlanPullRequest { project, task }
            }
            Purpose::Act(Action::Merge, task) => {
                form.merge.plan.said = error.map(Err);
                Request::PlanMerge { project, task }
            }
            Purpose::New | Purpose::Act(..) => return,
        };
        if can_ask {
            let then = Then::Plan { form: form.number };
            self.asks.push(Ask::daemon(request, then));
        }
    }

    pub(crate) fn ensure_same_version(&self) -> Result<(), String> {
        if self.spaces.shown().link == Link::OtherVersion {
            // A handshake with an idle daemon of an older version stops it.
            return Err(
                "The daemon runs another version of nook. Leave and open nook again.".into(),
            );
        }
        Ok(())
    }

    /// Asks the daemon to do what the dialog is about. Only what the user has to
    /// fill in is checked here.
    pub(super) fn confirm(&mut self, form: &mut Form) {
        if form.sending || form.waits_for_plan() {
            return;
        }
        if form.lacks_something() {
            // What was missing may be there now.
            form.error = None;
            self.ask_for_plan(form);
            return;
        }
        if form.lacks_agents() {
            self.read_agents_again(form);
            return;
        }
        if let Some(question) = self.asks_once_more(form) {
            form.error = Some(question);
            return;
        }
        match self.request(form) {
            Ok(request) => {
                let (board, space) = (self.board(), self.spaces.shown().number);
                let card = form.task().map(|task| Card { space, task });
                let mut waiting = board.column(Group::NeedsYou).iter();
                let at = waiting.position(|&waits| Some(waits) == card);
                form.place = at.unwrap_or(0);
                form.error = None;
                form.sending = true;
                let then = Then::Done {
                    form: form.number,
                    project: self.spaces.shown().project.clone(),
                    purpose: form.purpose,
                };
                self.asks.push(Ask::daemon(request, then));
            }
            Err(error) => form.error = Some(error),
        }
    }

    #[expect(clippy::too_many_lines, reason = "it has one arm for each action")]
    fn request(&self, form: &Form) -> Result<Request, String> {
        self.ensure_same_version()?;
        let project = self.spaces.shown().project.clone();
        let text = form.text.text();
        let is_empty = text.trim().is_empty();
        let agent = || {
            let last = self.last_agent(form);
            form.agent(last.as_deref()).map(str::to_owned)
        };
        let (action, task) = match form.purpose {
            Purpose::Act(action, task) => (action, task),
            Purpose::Issue(task) => return request_for_issue(form, project, task),
            Purpose::New => {
                if is_empty && !form.talks {
                    return Err("The prompt is empty.".to_owned());
                }
                let scope = form.scope.text().split_whitespace();
                let scope: Result<Vec<PathPattern>, _> = scope.map(str::parse).collect();
                let scope = scope.map_err(|error| error.to_string())?;
                form.ensure_agent(&self.spaces.shown().label)?;
                // Without one, the daemon makes the same name from the title of the issue
                // and adds a number if it is taken.
                let branch = form.own_branch().map(str::to_owned);
                let issue = match &form.way {
                    Way::Issue(issue) => Some(issue.clone()),
                    Way::Write | Way::Pick => None,
                };
                let work = if form.talks {
                    Work::Conversation((!is_empty).then(|| text.to_owned()))
                } else {
                    Work::Prompt(text.to_owned())
                };
                return Ok(Request::Run(NewTask {
                    project,
                    branch,
                    agent: agent(),
                    scope,
                    work,
                    issue,
                    title: None,
                    after: form.schedule.after.iter().copied().collect(),
                    priority: form.schedule.priority,
                }));
            }
        };
        Ok(match action {
            Action::Approve => {
                self.ensure_seen(form, task, "reasons")?;
                let Known::Results(results) = self.known(task) else {
                    return Err("The reasons could not be read, so you have not seen them.".into());
                };
                let reason = (!is_empty).then(|| text.trim().to_owned());
                Request::DecideTask {
                    project,
                    task,
                    run: Some(results.details.runs),
                    verdict: Verdict::Approved { reason },
                }
            }
            Action::Reject if is_empty => {
                return Err("Say why, so that the next attempt can do better.".to_owned());
            }
            Action::Reject => Request::DecideTask {
                project,
                task,
                run: form.run,
                verdict: Verdict::Rejected {
                    reason: text.trim().to_owned(),
                },
            },
            Action::Stop => Request::StopTask { project, task },
            Action::NoResume => Request::DeclineResume { project, task },
            Action::Change => Request::ChangeTask {
                project,
                task,
                change: form.schedule.change().ok_or("Nothing is changed yet.")?,
            },
            Action::Update => Request::UpdateTask { project, task },
            Action::Recheck => {
                self.ensure_seen(form, task, "results")?;
                let more_time = if form.more_time {
                    more_time(text)?
                } else {
                    Vec::new()
                };
                Request::RecheckTask {
                    project,
                    task,
                    more_time,
                    seen: form.take_over.drawn.clone(),
                }
            }
            Action::Resume => {
                form.resume.ensure_seen()?;
                Request::ResumeTask {
                    project,
                    task,
                    prompt: (!is_empty).then(|| text.to_owned()),
                    // The dialog says which of the two it is before.
                    or_retry: false,
                }
            }
            Action::Prompt => return prompt_form::request(form, project, task),
            Action::Retry => {
                form.resume.ensure_seen()?;
                Request::RetryTask {
                    project,
                    task,
                    prompt: (!is_empty).then(|| text.to_owned()),
                    agent: agent(),
                }
            }
            Action::Fix => return request_for_fix(form, project, task, agent()),
            Action::PullRequest => return request_for_pull_request(form, project, task),
            Action::Merge => return request_for_merge(form, project, task),
            Action::Close => Request::ClosePullRequest {
                project,
                task,
                number: form.closes.ok_or("There is no pull request.")?,
                reason: (!is_empty).then(|| text.trim().to_owned()),
            },
            Action::Drop => Request::DropTask {
                project,
                task,
                note: (!is_empty).then(|| text.trim().to_owned()),
            },
        })
    }

    /// Opens the dialog and confirms it at once, as `:reject <reason>` and
    /// `:close-pr <reason>` do.
    pub(crate) fn act_at_once(&mut self, action: Action, text: &str) {
        self.act(action, text);
        if let Some(mut form) = self.form.take() {
            self.confirm(&mut form);
            self.form = Some(form);
        }
    }
}
