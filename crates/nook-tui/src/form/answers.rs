use nook_client::text::one_line;
use nook_protocol::board::Group;
use nook_protocol::protocol::Response;
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Task, TaskId};
use nook_words::{said_by_daemon, say};

use super::said::{but_short, said};
use super::{ForRelease, Form, Purpose, RanAgain};
use crate::action::Action;
use crate::app::{App, Bottom};
use crate::asker::{Answer, Got, Then};
use crate::machine::ProjectKey;
use crate::project_group::{Card, Entry};
use crate::prompt_form;
use crate::text::sentence;

impl App {
    fn form_numbered(&mut self, number: u64) -> Option<&mut Form> {
        self.form.as_mut().filter(|form| form.number == number)
    }

    pub(crate) fn answered(&mut self, answer: Answer) {
        self.with_the_keys_kept(|app| app.take_answer(answer));
    }

    fn take_answer(&mut self, Answer { then, got }: Answer) {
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
                    return self.take_answer(Answer { then, got });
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
                got,
            ) => self.was_answered(form, &project, purpose, got),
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
            (Then::Looked, _) | (Then::Settled, Ok(Got::Response(Response::Task(_)))) => {}
            (Then::Tried, Ok(got)) if got.is_done() => {}
            (Then::Tried | Then::Settled, Err(error)) => self.tell(Bottom::Wrong(one_line(&error))),
            // An answer of another kind than was asked for is said as an error.
            (then, Ok(other)) => {
                let got = Err(other.unexpected());
                return self.take_answer(Answer { then, got });
            }
        }
        self.settle_details();
    }

    fn was_answered(
        &mut self,
        form: u64,
        project: &ProjectKey,
        purpose: Purpose,
        got: Result<Got, String>,
    ) {
        match got {
            Ok(Got::Response(response)) => self.was_done(form, project, purpose, &response),
            Ok(Got::RanAgain { says, last }) => {
                self.was_refused(form, project, purpose, &says);
                let space = self.spaces.by_project(project);
                let now = purpose.task().and_then(|id| space?.live.task(id));
                let holds = now.map(Task::merge_holds);
                if let Some(open) = self.form_numbered(form) {
                    // They are drawn together with the refusal.
                    open.release = ForRelease::new(holds.unwrap_or_default());
                    open.scroll = 0;
                    open.ran_again = open.error.take().map(|says| RanAgain {
                        says,
                        last,
                        was_drawn: false,
                    });
                }
            }
            Ok(other) => self.was_refused(form, project, purpose, &other.unexpected()),
            Err(error) => self.was_refused(form, project, purpose, &error),
        }
    }

    /// Closes the dialog if it is still open.
    fn was_done(&mut self, form: u64, project: &ProjectKey, purpose: Purpose, response: &Response) {
        let goes_on = self.can_be_pushed_after(project, purpose, response);
        let open = self.form.take_if(|open| open.number == form);
        match self.leaves_the_details(form, open.as_ref(), purpose, response) {
            Some(place) => self.go_back_to_the_board(project, purpose, place),
            None => {
                if let Some(open) = open {
                    self.go_on(open, response, goes_on);
                }
            }
        }
        let is_chosen = { purpose.task() }.is_some_and(|task| self.keys_are_for(project, task));
        let said = self
            .said_of_queue(project, purpose, response)
            .unwrap_or_else(|| said(purpose, response, goes_on, is_chosen, &self.keys()));
        self.tell_about(project, said);
    }

    /// Says it in the dialog, if it is still open, or else at the bottom.
    fn was_refused(&mut self, form: u64, project: &ProjectKey, purpose: Purpose, error: &str) {
        if let Some(mut open) = self.form.take_if(|open| open.number == form) {
            open.sending = false;
            open.error = Some(sentence(&one_line(error)));
            // A part of it may be done, such as the push, or something else may be
            // wrong by now.
            self.ask_for_plan(&mut open);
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
            Purpose::New => say!("No new task").to_owned(),
            Purpose::Act(action, task) => action.did_not_work(task),
            Purpose::Issue(task) => say!("No issue was opened from task {task}", task),
            Purpose::NoteLine(task) => say!("The notes on task {task} are as before", task),
        };
        let wrong = Bottom::Wrong(format!("{what}: {}", one_line(&said_by_daemon(error))));
        self.tell_about(project, wrong);
    }

    /// The place of the task among those that need the user, if the details of it are to be closed.
    /// If the user closed the dialog before this answer, that is only so if they have done nothing
    /// else since then, and never with a conversation open, which the next key can be typed to.
    fn leaves_the_details(
        &self,
        form: u64,
        open: Option<&Form>,
        purpose: Purpose,
        response: &Response,
    ) -> Option<usize> {
        let ends = matches!(purpose, Purpose::Act(action, _) if action.ends_the_turn());
        let is_done = matches!(
            response,
            Response::Task(_)
                | Response::TaskDecided { .. }
                | Response::TaskDropped(_)
                | Response::PullRequest { .. }
        );
        if !ends || !is_done {
            return None;
        }
        if let Some(open) = open {
            return open.place.in_details.then_some(open.place.among);
        }
        let sent = self.details.as_ref()?.sent?;
        let is_as_before =
            sent.form == form && self.talk.is_none() && !self.is_covered() && !self.bottom.asks();
        is_as_before.then_some(sent.place)
    }

    /// The next task that needs the user is chosen there. What was opened from the list of the
    /// closed tasks goes back to that, unless the task is no longer one of them.
    fn go_back_to_the_board(&mut self, project: &ProjectKey, purpose: Purpose, place: usize) {
        self.details = None;
        self.close_talk();
        let starts = matches!(purpose, Purpose::Act(Action::Resume | Action::Retry, _));
        let was_closed = self.closed.take_if(|_| starts).is_some();
        if self.closed.is_some() {
            return;
        }
        let Some(task) = purpose.task() else {
            return;
        };
        if !self.choose_next_to(project, task, place)
            && was_closed
            && let Some(space) = self.spaces.by_project_mut(project)
        {
            space.follow = Some((task, false));
        }
        self.sync();
    }

    /// Chooses the one at `place` of those that need the user apart from `task`, or the last of
    /// them. Returns whether there is one.
    fn choose_next_to(&mut self, project: &ProjectKey, task: TaskId, place: usize) -> bool {
        let Some(space) = self.spaces.by_project(project) else {
            return false;
        };
        let done = Card {
            space: space.number,
            task,
        };
        let board = self.board();
        let waiting = board.column(Group::NeedsYou).iter().copied();
        let others: Vec<Card> = waiting.filter(|&card| card != done).collect();
        let Some(last) = others.len().checked_sub(1) else {
            return false;
        };
        self.choose(others[place.min(last)]);
        true
    }

    /// For what was done on the board, and for what leaves the details open. The next task that
    /// needs the user is chosen in place of one that does not need them anymore, unless a pull
    /// request is offered for that.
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
            // The person goes on with the next line.
            Purpose::NoteLine(_) => return,
            // The user sees where the task is now, or GitHub says later what it means for the task.
            Purpose::Act(Action::Change | Action::Prompt | Action::Merge | Action::Close, _) => {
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
        self.choose_next_to(&project, task.id, place.among);
    }

    /// Has the state that `task` says.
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

    /// Waits until the dialog or the field in the last row is closed.
    pub(crate) fn tell(&mut self, what: Bottom) {
        if self.has_dialog() || self.bottom.asks() {
            self.later = Some(what);
        } else {
            self.bottom = what;
        }
    }

    /// Only if no dialog and no field is open and nothing else is said.
    pub(crate) fn say_what_waited(&mut self) {
        if self.bottom == Bottom::Keys
            && !self.has_dialog()
            && let Some(later) = { self.later.take() }.or_else(|| self.take_about_settings())
        {
            self.bottom = later;
        }
    }

    /// Like [`Self::tell`]. If not only the board of `project` is shown, it begins with the label
    /// of the project, so that it is clear where it happened.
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

pub(super) fn unexpected(response: &Response) -> Bottom {
    let error = nook_client::unexpected(response.clone());
    Bottom::Wrong(one_line(&said_by_daemon(&error.to_string())))
}
