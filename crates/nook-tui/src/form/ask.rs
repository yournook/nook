use nook_protocol::board::Group;
use nook_protocol::event::Verdict;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::task::TaskId;
use nook_words::say;

use super::approve::Seen;
use super::recheck::more_time;
use super::{
    Form, Known, Place, Purpose, Row, fix, issue, line_note, merge, merge_hold, new_task,
    pull_request,
};
use crate::action::Action;
use crate::app::{App, Link};
use crate::asker::{Ask, Then, Want};
use crate::details::Sent;
use crate::machine::ProjectKey;
use crate::project_group::Card;
use crate::prompt_form;

impl App {
    /// Only if `form` has a row for them, or will have one.
    pub(crate) fn ask_for_agents(&mut self, form: &Form) {
        if form.rows().contains(&Row::Agent) || form.purpose == Purpose::New {
            self.asks.push(Ask {
                want: Want::Agents(form.project.clone()),
                then: Then::Agents { form: form.number },
            });
        }
    }

    /// Only for a pull request, a merge, a fix, an issue, or a resume.
    pub(super) fn ask_for_plan(&mut self, form: &mut Form) {
        let project = form.project.name.clone();
        let request = match form.purpose {
            Purpose::Issue(task) => {
                let run = form.issue.run;
                Request::DraftIssue { project, task, run }
            }
            Purpose::Act(Action::Fix, task) => {
                let adds = 0;
                Request::PlanFix {
                    project,
                    task,
                    adds,
                }
            }
            // The record of the conversation can be gone since the details were read.
            Purpose::Act(Action::Resume, task) => Request::ShowTask {
                project,
                task,
                only_recorded: true,
            },
            Purpose::Act(Action::PullRequest, task) => Request::PlanPullRequest { project, task },
            Purpose::Act(Action::Merge, task) => Request::PlanMerge { project, task },
            Purpose::New | Purpose::Act(..) | Purpose::NoteLine(_) => return,
        };
        let error = self.ensure_same_version(&form.project).err();
        let can_ask = error.is_none();
        if let Some(preview) = form.preview_mut() {
            preview.reset(error);
        }
        if can_ask {
            let then = Then::Plan { form: form.number };
            let machine = form.project.machine;
            self.asks.push(Ask::daemon(machine, request, then));
        }
    }

    pub(crate) fn ensure_same_version(&self, project: &ProjectKey) -> Result<(), String> {
        let space = self.spaces.by_project(project);
        if space.is_some_and(|space| space.link == Link::OtherVersion) {
            // A handshake with an idle daemon of an older version stops it.
            return Err(say!(
                "The daemon runs another version of nook. Leave and open nook again."
            )
            .into());
        }
        Ok(())
    }

    /// They go along with a rejection, and say enough.
    fn has_open_notes(&self, form: &Form) -> bool {
        let space = self.spaces.by_project(&form.project);
        let overview = form.task().and_then(|task| space?.live.task(task));
        overview.is_some_and(|overview| !overview.open_notes().is_empty())
    }

    /// Only what the user has to fill in is checked here.
    pub(super) fn confirm(&mut self, form: &mut Form) {
        if form.sending || form.waits_for_plan() || form.hides_that_it_ran_again() {
            return;
        }
        form.ran_again = None;
        if merge_hold::reads_on(form) {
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
                let (board, space) = (self.board(), self.spaces.by_project(&form.project));
                let card = form.task().zip(space).map(|(task, space)| Card {
                    space: space.number,
                    task,
                });
                let mut waiting = board.column(Group::NeedsYou).iter();
                let at = waiting.position(|&waits| Some(waits) == card);
                form.place = Place {
                    in_details: self.details.is_some(),
                    among: at.unwrap_or(0),
                };
                if let Some(details) = &mut self.details {
                    details.sent = Some(Sent {
                        form: form.number,
                        place: form.place.among,
                    });
                }
                form.error = None;
                form.sending = true;
                let then = Then::Done {
                    form: form.number,
                    project: form.project.clone(),
                    purpose: form.purpose,
                };
                let machine = form.project.machine;
                self.asks.push(Ask::daemon(machine, request, then));
            }
            Err(error) => form.error = Some(error),
        }
    }

    fn request(&self, form: &Form) -> Result<Request, String> {
        self.ensure_same_version(&form.project)?;
        let project = form.project.name.clone();
        let text = form.text.text();
        let is_empty = text.trim().is_empty();
        let run = form.run;
        let agent = || {
            let last = self.last_agent(form);
            form.agent(last.as_deref()).map(str::to_owned)
        };
        let (action, task) = match form.purpose {
            Purpose::Act(action, task) => (action, task),
            Purpose::Issue(task) => return issue::request(form, project, task),
            Purpose::NoteLine(task) => return line_note::request(form, project, task),
            Purpose::New => {
                let label = &self.spaces.shown().label;
                return new_task::request(form, project, label, agent());
            }
        };
        Ok(match action {
            Action::Approve => return self.approval(form, project, task),
            Action::Reject if is_empty && !self.has_open_notes(form) => {
                return Err(say!("Say why, so that the next attempt can do better.").to_owned());
            }
            Action::Reject => Request::DecideTask {
                project,
                task,
                run,
                verdict: Verdict::Rejected {
                    reason: text.trim().to_owned(),
                },
            },
            Action::Stop => Request::StopTask { project, task, run },
            Action::NoResume => Request::DeclineResume { project, task, run },
            Action::Change => Request::ChangeTask {
                project,
                task,
                run,
                change: form
                    .schedule
                    .change()
                    .ok_or(say!("Nothing is changed yet."))?,
            },
            Action::Update => Request::UpdateTask { project, task, run },
            Action::Recheck => {
                self.ensure_seen(form, task, Seen::Results)?;
                let more_time = if form.more_time {
                    more_time(text)?
                } else {
                    Vec::new()
                };
                Request::RecheckTask {
                    project,
                    task,
                    run,
                    more_time,
                    seen: form.take_over.drawn.clone(),
                }
            }
            Action::Resume => {
                form.resume.ensure_seen()?;
                Request::ResumeTask {
                    project,
                    task,
                    run,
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
                    run,
                    prompt: (!is_empty).then(|| text.to_owned()),
                    agent: agent(),
                }
            }
            Action::Fix => return fix::request(form, project, task, agent()),
            Action::PullRequest => return pull_request::request(form, project, task),
            Action::Merge => return merge::request(form, project, task),
            Action::HoldMerge | Action::LetNookMerge => merge_hold::request(form, project, task),
            Action::Close => Request::ClosePullRequest {
                project,
                task,
                run,
                number: form.closes.ok_or(say!("There is no pull request."))?,
                reason: (!is_empty).then(|| text.trim().to_owned()),
            },
            Action::Drop => Request::DropTask {
                project,
                task,
                run,
                note: (!is_empty).then(|| text.trim().to_owned()),
            },
        })
    }

    fn approval(&self, form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
        self.ensure_seen(form, task, Seen::Reasons)?;
        let Known::Results(results) = self.known(task) else {
            return Err(
                say!("The reasons could not be read, so you have not seen them.").to_owned(),
            );
        };
        let note = form.text.text().trim();
        Ok(Request::DecideTask {
            project,
            task,
            run: Some(results.details.runs),
            verdict: Verdict::Approved {
                reason: (!note.is_empty()).then(|| note.to_owned()),
            },
        })
    }

    /// For `:reject <reason>` and `:close-pr <reason>`.
    pub(crate) fn act_at_once(&mut self, action: Action, text: &str) {
        self.act(action, text);
        if let Some(mut form) = self.form.take() {
            self.confirm(&mut form);
            self.form = Some(form);
        }
    }
}
