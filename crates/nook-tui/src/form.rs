//! A dialog stays open until the daemon has answered, so that a refusal is shown where the user
//! decided.

use nook_protocol::prompt::Expected;
use nook_protocol::protocol::Response;
use nook_protocol::task::{Task, TaskId};
use nook_words::say;

use crate::action::Action;
use crate::app::{App, Bottom};
use crate::by_hand::ForTakeOver;
use crate::field::Field;
use crate::group_task::ForGroup;
use crate::issues::{Picker, Way};
use crate::machine::ProjectKey;
use crate::preview::Answer;
use crate::reader::Reading;
use crate::resume::ForResume;
use crate::schedule::Schedule;
use crate::text::sentence;
use crate::{no_resume, prompt_form};
use nook_client::ui_settings::Keys;

mod answers;
pub(crate) mod approve;
mod ask;
pub(crate) mod drop;
pub(crate) mod fix;
pub(crate) mod issue;
mod keys;
pub(crate) mod line_note;
pub(crate) mod merge;
pub(crate) mod merge_hold;
pub(crate) mod new_task;
pub(crate) mod pull_request;
pub(crate) mod recheck;
pub(crate) mod said;

use fix::ForFix;
use issue::ForIssue;
use line_note::ForLineNote;
use merge::ForMerge;
use merge_hold::ForRelease;
use pull_request::ForPullRequest;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    New,
    Act(Action, TaskId),
    Issue(TaskId),
    NoteLine(TaskId),
}

impl Purpose {
    pub(crate) fn task(self) -> Option<TaskId> {
        match self {
            Self::New => None,
            Self::Act(_, task) | Self::Issue(task) | Self::NoteLine(task) => Some(task),
        }
    }

    pub(crate) fn has_one_line(self) -> bool {
        matches!(
            self,
            Self::Act(
                Action::Approve | Action::Drop | Action::PullRequest | Action::Close,
                _
            )
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    Text,
    Project,
    Agent,
    Talk,
    Branch,
    Scope,
    Draft,
    Method,
    Find,
    Title,
    Priority,
    After,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Form {
    pub(crate) number: u64,
    /// What the dialog asks for goes to this project, whichever is shown by then.
    pub(crate) project: ProjectKey,
    pub(crate) purpose: Purpose,
    pub(crate) row: Option<Row>,
    pub(crate) text: Field,
    pub(crate) first: String,
    pub(crate) branch: Field,
    /// The name that the branch gets from the title of the issue. It is empty without an issue.
    pub(crate) suggested: String,
    pub(crate) scope: Field,
    pub(crate) agents: Option<Result<Vec<String>, String>>,
    /// It stays if the project gets another one that does not have this agent.
    pub(crate) chosen: Option<String>,
    /// What the dialog said below its rows when it was drawn last.
    pub(crate) said: Option<String>,
    pub(crate) pull_request: ForPullRequest,
    pub(crate) merge: ForMerge,
    pub(crate) closes: Option<u64>,
    pub(crate) release: ForRelease,
    /// The run that the user has seen: the one that the screen showed when the dialog was opened,
    /// or the one that the last refusal named.
    pub(crate) run: Option<u32>,
    pub(crate) ran_again: Option<RanAgain>,
    pub(crate) fix: ForFix,
    pub(crate) resume: ForResume,
    pub(crate) expects: Option<Expected>,
    pub(crate) issue: ForIssue,
    pub(crate) line_note: Option<ForLineNote>,
    pub(crate) schedule: Schedule,
    pub(crate) way: Way,
    pub(crate) picker: Picker,
    pub(crate) group: ForGroup,
    pub(crate) talks: bool,
    /// For a recheck that gives more time to the gates that did not finish. The field then has one
    /// gate in each line.
    pub(crate) more_time: bool,
    pub(crate) take_over: ForTakeOver,
    pub(crate) scroll: usize,
    pub(crate) shown: Option<u64>,
    pub(crate) error: Option<String>,
    pub(crate) sending: bool,
    place: Place,
}

/// The daemon refused what the dialog asked for last, because the task ran again. It is not in
/// [`Form::error`], which a new plan or the next key can take away before anybody has read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RanAgain {
    says: String,
    /// The run that the task is at.
    last: u32,
    was_drawn: bool,
}

/// Where the user was when they confirmed.
#[derive(Debug, Clone, Copy, Default)]
struct Place {
    in_details: bool,
    /// Of the task among those that need the user.
    among: usize,
}

impl Form {
    /// `first` is what Nook puts into the field, and `typed` is what the user wrote already, which
    /// replaces that.
    fn new(number: u64, project: ProjectKey, purpose: Purpose, first: &str, typed: &str) -> Self {
        let mut form = Self {
            number,
            project,
            purpose,
            row: None,
            first: String::new(),
            text: Field::lines(),
            branch: Field::line(),
            suggested: String::new(),
            scope: Field::line(),
            agents: None,
            chosen: None,
            said: None,
            pull_request: ForPullRequest::default(),
            merge: ForMerge::default(),
            closes: None,
            release: ForRelease::default(),
            run: None,
            ran_again: None,
            fix: ForFix::default(),
            resume: ForResume::default(),
            expects: None,
            issue: ForIssue::default(),
            line_note: None,
            schedule: Schedule::default(),
            way: Way::Write,
            picker: Picker::new(),
            group: ForGroup::default(),
            talks: false,
            more_time: false,
            take_over: ForTakeOver::default(),
            scroll: 0,
            shown: None,
            error: None,
            sending: false,
            place: Place::default(),
        };
        form.fill(first);
        if !typed.is_empty() {
            let first = form.first.clone();
            form.fill(typed);
            form.first = first;
        }
        form.keep_a_row();
        form
    }

    pub(crate) fn fill(&mut self, text: &str) {
        self.text = if self.purpose.has_one_line() {
            Field::line()
        } else {
            Field::lines()
        };
        self.text.insert(text);
        self.text.text().clone_into(&mut self.first);
    }

    pub(crate) fn task(&self) -> Option<TaskId> {
        self.purpose.task()
    }

    pub(crate) fn rows(&self) -> &'static [Row] {
        match self.purpose {
            Purpose::New if self.way == Way::Pick && self.group.has_projects => {
                &[Row::Find, Row::Project]
            }
            Purpose::New if self.way == Way::Pick => &[Row::Find],
            // The text of an issue is for its own project.
            Purpose::New if self.way == Way::Write && self.group.has_projects => &[
                Row::Text,
                Row::Project,
                Row::Agent,
                Row::Talk,
                Row::Branch,
                Row::Scope,
                Row::Priority,
                Row::After,
            ],
            Purpose::New => &[
                Row::Text,
                Row::Agent,
                Row::Talk,
                Row::Branch,
                Row::Scope,
                Row::Priority,
                Row::After,
            ],
            Purpose::Act(Action::Change, _) => &[Row::Priority, Row::After],
            Purpose::Act(Action::Retry, _) => &[Row::Text, Row::Agent],
            Purpose::Act(Action::Fix, _) if self.fix.edits => &[Row::Text, Row::Agent],
            Purpose::Act(
                Action::Approve | Action::Reject | Action::Prompt | Action::Close | Action::Drop,
                _,
            )
            | Purpose::NoteLine(_) => &[Row::Text],
            Purpose::Act(Action::Resume, _) if self.resume.has_field() => &[Row::Text],
            Purpose::Act(Action::PullRequest, _) if self.opens_one() => &[Row::Text, Row::Draft],
            Purpose::Act(Action::Recheck, _) if self.more_time => &[Row::Text],
            Purpose::Act(Action::Merge, _) if self.merge.methods().len() > 1 => &[Row::Method],
            Purpose::Issue(_) if self.issue.draft.plan().is_some() => &[Row::Title, Row::Text],
            Purpose::Act(
                Action::Stop
                | Action::Fix
                | Action::Resume
                | Action::NoResume
                | Action::Update
                | Action::Recheck
                | Action::PullRequest
                | Action::Merge
                | Action::HoldMerge
                | Action::LetNookMerge,
                _,
            )
            | Purpose::Issue(_) => &[],
        }
    }

    fn preview(&self) -> Option<&dyn Answer> {
        Some(match self.purpose {
            Purpose::Act(Action::Resume | Action::Retry, _) => &self.resume.possible,
            Purpose::Act(Action::PullRequest, _) => &self.pull_request.plan,
            Purpose::Act(Action::Merge, _) => &self.merge.plan,
            Purpose::Act(Action::Fix, _) => &self.fix.plan,
            Purpose::Issue(_) => &self.issue.draft,
            Purpose::New | Purpose::Act(..) | Purpose::NoteLine(_) => return None,
        })
    }

    pub(crate) fn preview_mut(&mut self) -> Option<&mut dyn Answer> {
        Some(match self.purpose {
            Purpose::Act(Action::Resume | Action::Retry, _) => &mut self.resume.possible,
            Purpose::Act(Action::PullRequest, _) => &mut self.pull_request.plan,
            Purpose::Act(Action::Merge, _) => &mut self.merge.plan,
            Purpose::Act(Action::Fix, _) => &mut self.fix.plan,
            Purpose::Issue(_) => &mut self.issue.draft,
            Purpose::New | Purpose::Act(..) | Purpose::NoteLine(_) => return None,
        })
    }

    /// The dialog cannot say yet what would be done, or nothing can be.
    pub(crate) fn waits_for_plan(&self) -> bool {
        // Only a retry that began as a resume has a preview.
        let is_retry = matches!(self.purpose, Purpose::Act(Action::Retry, _));
        let waits = self.preview().is_some_and(|preview| !preview.is_there());
        !is_retry && (waits || self.resume.has_no_way())
    }

    pub(crate) fn lacks_something(&self) -> bool {
        self.preview().is_some_and(Answer::is_refused)
    }

    /// Until the screen has shown that the task ran again, whatever the user presses is still about
    /// the run before.
    fn hides_that_it_ran_again(&self) -> bool {
        { self.ran_again.as_ref() }.is_some_and(|refusal| !refusal.was_drawn)
    }

    /// Also that the task ran again, but nothing newer.
    pub(crate) fn what_went_wrong(&self) -> Option<&str> {
        let ran_again = { self.ran_again.as_ref() }.map(|refusal| &*refusal.says);
        if self.hides_that_it_ran_again() {
            return ran_again;
        }
        self.error.as_deref().or(ran_again)
    }

    /// What the user confirms from now on is about the run that the refusal names.
    pub(crate) fn was_drawn(&mut self) {
        if let Some(refusal) = &mut self.ran_again {
            refusal.was_drawn = true;
            // The line of a note can be another one in the next run.
            if !matches!(self.purpose, Purpose::NoteLine(_)) {
                self.run = Some(refusal.last);
            }
        }
    }

    /// The user goes on, so they have read what went wrong.
    fn forget_what_went_wrong(&mut self) {
        self.error = None;
        self.ran_again.take_if(|refusal| refusal.was_drawn);
    }

    fn take_plan(&mut self, plan: Response) -> Option<Response> {
        match (self.purpose, plan) {
            (Purpose::Act(Action::PullRequest, _), Response::PullRequestPlan(plan)) => {
                self.take_pull_request_plan(plan);
            }
            (Purpose::Act(Action::Merge, _), Response::MergePlan(plan)) => {
                self.merge.plan.take(plan);
            }
            (Purpose::Act(Action::Fix, _), Response::FixPlan(plan)) => self.take_fix_plan(plan),
            (Purpose::Act(Action::Resume, _), Response::TaskDetails(details)) => {
                self.take_possible(&details);
            }
            (Purpose::Issue(_), Response::IssueDraft(draft)) => self.take_issue_draft(draft),
            (_, other) => return Some(other),
        }
        self.keep_a_row();
        None
    }

    pub(crate) fn keep_a_row(&mut self) {
        if self.row.is_none_or(|row| !self.rows().contains(&row)) {
            self.row = self.rows().first().copied();
        }
    }

    pub(crate) fn field_mut(&mut self) -> Option<&mut Field> {
        if let Some(list) = &mut self.schedule.list {
            return Some(&mut list.find);
        }
        match self.row? {
            Row::Text => Some(&mut self.text),
            Row::Branch => Some(&mut self.branch),
            Row::Scope => Some(&mut self.scope),
            Row::Find => Some(&mut self.picker.find),
            Row::Title => Some(&mut self.issue.title),
            Row::Project
            | Row::Agent
            | Row::Talk
            | Row::Draft
            | Row::Method
            | Row::Priority
            | Row::After => None,
        }
    }

    pub(crate) fn has_text(&self) -> bool {
        self.text.text() != self.first
            || self.issue.title.text() != self.issue.first_title
            || self.picker.has_text()
            || self.own_branch().is_some()
            || !self.scope.text().is_empty()
            || self.schedule.change().is_some()
            || self.group.has_text()
    }

    /// The one that the user chose, or else `last`, the agent of the last run, or else for a new
    /// task the default one.
    pub(crate) fn agent(&self, last: Option<&str>) -> Option<&str> {
        let Some(Ok(agents)) = &self.agents else {
            return None;
        };
        let find = |name: &str| agents.iter().find(|agent| *agent == name);
        self.chosen
            .as_deref()
            .or(last)
            .and_then(find)
            .or_else(|| agents.first().filter(|_| self.purpose == Purpose::New))
            .map(String::as_str)
    }
}

pub(crate) enum Known<'a> {
    Reading,
    Failed(&'a str),
    Results(&'a crate::reader::Results),
}

impl App {
    pub(crate) fn current(&self) -> Option<TaskId> {
        let open = self.details.as_ref().map(|details| details.task);
        open.or(self.chosen())
    }

    /// Says why if the task does not allow the `action`.
    pub(crate) fn act(&mut self, action: Action, text: &str) {
        let space = self.spaces.shown();
        let Some(overview) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong(say!("There is no task here.").to_owned());
            return;
        };
        let id = overview.id;
        if !action.is_possible(overview) {
            self.bottom = Bottom::Wrong(why_not(action, overview, &self.keys()));
            return;
        }
        let first = match action {
            Action::Retry => overview.text_for_retry(),
            Action::Prompt => prompt_form::first(overview),
            _ => String::new(),
        };
        let expects = prompt_form::seen(overview);
        let number = overview.pull_request.as_ref().map(|open| open.number);
        let schedule = Schedule::of(overview);
        let holds = overview.merge_holds();
        self.open_form(Purpose::Act(action, id), &first, text);
        if let Some(form) = &mut self.form {
            match action {
                Action::Change => form.schedule = schedule,
                Action::Close => form.closes = number,
                Action::LetNookMerge => form.release = ForRelease::new(holds),
                Action::Prompt => form.expects = expects,
                _ => {}
            }
        }
    }

    pub(crate) fn open_form(&mut self, purpose: Purpose, first: &str, typed: &str) {
        let project = self.spaces.shown().project.clone();
        let mut form = Form::new(self.next_number(), project, purpose, first, typed);
        form.group.has_projects = self.spaces.shown_group().is_some();
        self.ask_for_agents(&form);
        self.ask_for_plan(&mut form);
        form.run = form.task().and_then(|task| self.run_on_screen(task));
        self.form = Some(form);
        if let Purpose::Act(Action::Recheck, task) = purpose {
            // Files that are not committed are in the way of it.
            self.read_again(task);
        }
        self.offer_more_time();
        self.bottom = Bottom::Keys;
    }

    /// Up to the last event of the task.
    pub(crate) fn known(&self, task: TaskId) -> Known<'_> {
        match self.reading_of(task).and_then(Reading::known) {
            Some(Ok(results)) => Known::Results(results),
            Some(Err(failure)) => Known::Failed(failure),
            None => Known::Reading,
        }
    }

    /// The details can still show an earlier run than the board knows of.
    pub(crate) fn run_on_screen(&self, task: TaskId) -> Option<u32> {
        let details = { self.details.as_ref() }.filter(|details| details.task == task);
        let results = details.and_then(|details| details.reading.results.as_ref());
        let of_board = || Some(self.spaces.shown().live.task(task)?.runs);
        { results.map(|results| results.details.runs) }.or_else(of_board)
    }

    pub(crate) fn last_agent(&self, form: &Form) -> Option<String> {
        match self.known(form.task()?) {
            Known::Results(results) => results.details.agent.clone(),
            Known::Reading | Known::Failed(_) => None,
        }
    }
}

fn why_not(action: Action, overview: &Task, keys: &Keys) -> String {
    let (id, state) = (overview.id, overview.state);
    let what_is_missing = match action {
        Action::PullRequest => overview.commit_to_push().err(),
        Action::Merge => overview.pull_request_to_merge().err(),
        Action::Close => overview.pull_request_to_close().err(),
        _ => None,
    };
    if let Some(error) = what_is_missing {
        return sentence(&error.to_string());
    }
    let is_about_the_verdict = matches!(action, Action::Recheck | Action::Update);
    match action {
        Action::Prompt => return prompt_form::why_not(overview, keys),
        Action::NoResume => return no_resume::why_not(id),
        Action::HoldMerge | Action::LetNookMerge => return merge_hold::why_not(overview),
        Action::Fix => {
            return say!(
                "Nothing is wrong with task {id} that its agent could fix.",
                id
            );
        }
        Action::Update => match overview.base_conflict() {
            Some(conflict) if Action::Fix.is_possible(overview) => {
                let conflict = sentence(&conflict.describe());
                return say!(
                    "{conflict}. A fix lets the agent of task {id} solve that first.",
                    conflict,
                    id
                );
            }
            None if !overview.may_need_update() => {
                return say!(
                    "Task {id} has the last changes of the tasks that it needs.",
                    id
                );
            }
            _ => {}
        },
        _ => {}
    }
    let is_update = action == Action::Update;
    if is_about_the_verdict && overview.rejection().is_some() {
        if is_update {
            say!("You rejected task {id}, so it cannot be updated.", id)
        } else {
            say!("You rejected task {id}, so it cannot be checked again.", id)
        }
    } else if let Some(before) = overview.lost().filter(|_| is_about_the_verdict) {
        let was = before.state.words();
        if is_update {
            say!(
                "Task {id} was {was} before its conversation could not go on, so it cannot be updated.",
                id,
                was
            )
        } else {
            say!(
                "Task {id} was {was} before its conversation could not go on, so it cannot be checked again.",
                id,
                was
            )
        }
    } else {
        action.refused(id, state)
    }
}

#[cfg(test)]
mod tests;
