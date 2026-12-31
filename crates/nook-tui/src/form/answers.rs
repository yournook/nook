//! What the asking thread answers, and what the user sees then.

use nook_client::text::one_line;
use nook_protocol::board::Group;
use nook_protocol::protocol::Response;
use nook_protocol::status::TaskReport;
use nook_protocol::task::Task;

use super::said::{but_short, said};
use super::{Form, Purpose};
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::asker::{Answer, Got, Then};
use crate::machine::ProjectKey;
use crate::project_group::{Card, Entry};
use crate::prompt_form;
use crate::text::sentence;

impl App {
    /// The dialog `number`, if it is open.
    fn form_numbered(&mut self, number: u64) -> Option<&mut Form> {
        self.form.as_mut().filter(|form| form.number == number)
    }

    /// Takes in what the asking thread answers.
    pub(crate) fn answered(&mut self, Answer { then, got }: Answer) {
        match (then, got) {
            (Then::Agents { form }, Ok(Got::Agents(agents))) => {
                self.take_agents(form, Ok(agents));
            }
            (Then::Agents { form }, Err(error)) => self.take_agents(form, Err(error)),
            (Then::Plan { form }, Ok(Got::Response(plan))) => {
                let open = self.form_numbered(form);
                if let Some(other) = open.and_then(|open| open.take_plan(plan)) {
                    let got = Err(Got::Response(other).unexpected());
                    let then = Then::Plan { form };
                    return self.answered(Answer { then, got });
                }
                self.retry_instead();
            }
            (Then::Plan { form }, Err(error)) => {
                if let Some(open) = self.form_numbered(form)
                    && let Some(preview) = open.preview_mut()
                {
                    preview.reset(Some(sentence(&one_line(&error))));
                    open.keep_a_row();
                }
            }
            (Then::Issues { form }, Ok(Got::Response(Response::OpenIssues(issues)))) => {
                if let Some(open) = self.form_numbered(form) {
                    open.picker.take(Ok(issues));
                }
            }
            (Then::Issues { form }, Err(error)) => {
                if let Some(open) = self.form_numbered(form) {
                    open.picker.take(Err(sentence(&one_line(&error))));
                }
            }
            (
                Then::Done {
                    form,
                    project,
                    purpose,
                },
                Ok(Got::Response(response)),
            ) => {
                self.was_done(form, &project, purpose, &response);
            }
            (
                Then::Done {
                    form,
                    project,
                    purpose,
                },
                Err(error),
            ) => {
                self.was_refused(form, &project, purpose, &error);
            }
            (Then::Repositories { form }, Ok(Got::Repositories(found))) => {
                self.repositories_found(form, Ok(found));
            }
            (Then::Repositories { form }, Err(error)) => self.repositories_found(form, Err(error)),
            (Then::Project { form, change }, Ok(Got::Projects(changed))) => {
                self.project_changed(form, &change, Ok(changed));
            }
            (Then::Project { form, .. }, Ok(Got::Offer(offer))) => self.offered(form, offer),
            (Then::Project { form, change }, Err(error)) => {
                self.project_changed(form, &change, Err(error));
            }
            (Then::Started { project, task }, Ok(Got::Response(Response::Task(now)))) => {
                self.talk_started(&project, task, Ok(but_short(&now.reason)));
            }
            (Then::Started { project, task }, Err(error)) => {
                self.talk_started(&project, task, Err(error));
            }
            (Then::Finished { talk }, Ok(Got::Response(Response::FinishRequested))) => {
                self.finish_answered(talk, Ok(()));
            }
            (Then::Finished { talk }, Err(error)) => self.finish_answered(talk, Err(error)),
            (
                Then::Changes { talk },
                Ok(Got::Response(Response::Changes {
                    computation,
                    changes,
                })),
            ) => {
                self.changes_answered(talk, Ok((computation, changes)));
            }
            (Then::Changes { talk }, Err(error)) => self.changes_answered(talk, Err(error)),
            (Then::Lead(about), got) => self.lead_answered(about, got),
            (Then::Sync(about), got) => self.sync_answered(about, got),
            (Then::Tried, Ok(got)) if got.is_done() => {}
            (Then::Tried, Err(error)) => self.tell(Bottom::Wrong(one_line(&error))),
            // An answer of another kind than was asked for is said as an error.
            (then, Ok(other)) => {
                let got = Err(other.unexpected());
                return self.answered(Answer { then, got });
            }
        }
        self.settle_details();
    }

    /// Takes in what the daemon did for the dialog `form`. The dialog closes if it is
    /// still open.
    fn was_done(&mut self, form: u64, project: &ProjectKey, purpose: Purpose, response: &Response) {
        let goes_on = self.can_be_pushed_after(project, purpose, response);
        if let Some(open) = self.form.take_if(|open| open.number == form) {
            self.go_on(open, response, goes_on);
        }
        let said = self
            .said_of_queue(project, purpose, response)
            .unwrap_or_else(|| said(purpose, response, goes_on, &self.keys()));
        self.tell_about(project, said);
    }

    /// Says why the daemon did not do what the dialog `form` asked for: in the dialog,
    /// if it is still open, or else at the bottom.
    fn was_refused(&mut self, form: u64, project: &ProjectKey, purpose: Purpose, error: &str) {
        if let Some(mut open) = self.form.take_if(|open| open.number == form) {
            open.sending = false;
            open.error = Some(sentence(&one_line(error)));
            // A part of it may be done, such as the push, or something else may be
            // wrong by now.
            self.ask_for_plan(&mut open);
            open.run = self.last_run(&open);
            // The user has read that the task is not as before.
            let space = self.spaces.by_project(&open.project);
            let overview = open.task().and_then(|id| space?.live.task(id));
            if let Some(now) = overview.and_then(prompt_form::seen) {
                open.expects = Some(now);
            }
            self.form = Some(open);
            return;
        }
        let what = match purpose {
            Purpose::New => "No new task".to_owned(),
            Purpose::Act(action @ (Action::Merge | Action::Close), task) => {
                format!("The pull request of task {task} was not {}", action.done())
            }
            Purpose::Act(action, task) => format!("Task {task} was not {}", action.done()),
            Purpose::Issue(task) => format!("No issue was opened from task {task}"),
        };
        let wrong = Bottom::Wrong(format!("{what}: {}", one_line(error)));
        self.tell_about(project, wrong);
    }

    /// Chooses what the user sees after something was done. An open task stays
    /// open, unless it was dropped or merged, because nothing comes next. On the board, the next
    /// task that needs the user is chosen in place of one that does not need them
    /// anymore, unless a pull request is offered for that.
    fn go_on(&mut self, open: Form, response: &Response, goes_on: bool) {
        let (project, purpose, place) = (open.project.clone(), open.purpose, open.place);
        let task = match response {
            Response::Task(task) => task,
            Response::TaskDecided { task, .. } => task.as_ref(),
            Response::TaskDropped(dropped) => dropped.task.as_ref(),
            _ => return,
        };
        if purpose == Purpose::New {
            self.go_on_after_new(task.id, open);
            return;
        }
        match purpose {
            Purpose::Act(Action::Drop, _) => {
                self.details = None;
                self.close_talk();
            }
            // The user sees where the task is now.
            Purpose::Act(Action::Change | Action::Prompt, _) => return,
            // What it means for the task comes from GitHub, so the user stays here.
            Purpose::Act(Action::Merge | Action::Close, _) => {
                if task.state.is_closed() {
                    self.details = None;
                    self.close_talk();
                }
                return;
            }
            // It is no longer among the closed tasks.
            Purpose::Act(Action::Resume | Action::Retry, _) if self.closed.take().is_some() => {
                if let Some(space) = self.spaces.by_project_mut(&project) {
                    space.follow = Some((task.id, false));
                }
                self.sync();
                return;
            }
            _ => {}
        }
        let needs_you = self
            .told(&project, task)
            .is_some_and(|task| task.needs_person());
        if self.details.is_some() || goes_on || needs_you {
            return;
        }
        let Some(space) = self.spaces.by_project(&project) else {
            return;
        };
        let done = Card {
            space: space.number,
            task: task.id,
        };
        let board = self.board();
        let waiting = board.column(Group::NeedsYou).iter().copied();
        let others: Vec<Card> = waiting.filter(|&card| card != done).collect();
        if let Some(last) = others.len().checked_sub(1) {
            self.choose(others[place.min(last)]);
        }
    }

    /// The task of `project` as it is when it is in the state that `task` says.
    pub(super) fn told(&self, project: &ProjectKey, task: &TaskReport) -> Option<Task> {
        let overview = self.spaces.by_project(project)?.live.task(task.id)?;
        Some(Task {
            state: task.state,
            reason: task.reason.clone(),
            waiting_check: task.waiting_check.clone(),
            activity: task.activity,
            ..overview.clone()
        })
    }

    /// Says `what`, or does so once the dialog or the field in the last row is closed.
    pub(crate) fn tell(&mut self, what: Bottom) {
        if self.has_dialog() || self.bottom.asks() {
            self.later = Some(what);
        } else {
            self.bottom = what;
        }
    }

    /// Says what waited, if no dialog and no field is open and nothing else is said.
    pub(crate) fn say_what_waited(&mut self) {
        if self.bottom == Bottom::Keys
            && !self.has_dialog()
            && let Some(later) = { self.later.take() }.or_else(|| self.take_about_settings())
        {
            self.bottom = later;
        }
    }

    /// Says `what` as [`Self::tell`] does. If the board of `project` is not the one
    /// that is shown, or if that has other projects too, it begins with the label of the
    /// project, so that it is clear where it happened.
    pub(crate) fn tell_about(&mut self, project: &ProjectKey, what: Bottom) {
        if self.spaces.shown_entry() == Entry::Project(project.clone()) {
            return self.tell(what);
        }
        let label = match self.spaces.by_project(project) {
            Some(space) => space.label.clone(),
            None => project.name.to_string(),
        };
        self.tell(match what {
            Bottom::Message(text) => Bottom::Message(format!("{label}: {text}")),
            Bottom::Done { text, .. } => Bottom::done(format!("{label}: {text}")),
            Bottom::Wrong(text) => Bottom::Wrong(format!("{label}: {text}")),
            other => other,
        });
    }
}

/// What is said about an answer that does not belong to what was asked.
pub(super) fn unexpected(response: &Response) -> Bottom {
    let error = nook_client::unexpected(response.clone());
    Bottom::Wrong(one_line(&error.to_string()))
}
