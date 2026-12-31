//! The dialogs that ask before something is done, and what follows.
//!
//! A dialog stays open until the daemon has answered, so that a refusal is shown
//! where the user decided.

use nook_protocol::prompt::Expected;
use nook_protocol::protocol::Response;
use nook_protocol::task::{Task, TaskId};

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
use crate::ui_settings::Keys;
use crate::{no_resume, prompt_form};

mod answers;
pub(crate) mod approve;
mod ask;
pub(crate) mod drop;
pub(crate) mod fix;
pub(crate) mod issue;
mod keys;
pub(crate) mod merge;
pub(crate) mod new_task;
pub(crate) mod pull_request;
pub(crate) mod recheck;
pub(crate) mod said;

use fix::ForFix;
use issue::ForIssue;
use merge::ForMerge;
use pull_request::ForPullRequest;

/// What a dialog is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    New,
    Act(Action, TaskId),
    /// Open an issue on GitHub from a note of the agent of the task.
    Issue(TaskId),
}

impl Purpose {
    pub(crate) fn task(self) -> Option<TaskId> {
        match self {
            Self::New => None,
            Self::Act(_, task) | Self::Issue(task) => Some(task),
        }
    }

    /// Whether the text is a single line: a note or a title.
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

/// A part of a dialog that takes keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    /// The prompt, the reason, or the note.
    Text,
    /// The project that a new task goes to, on the board of a group.
    Project,
    Agent,
    /// Whether the user talks with the agent.
    Talk,
    Branch,
    Scope,
    /// Whether the pull request is a draft.
    Draft,
    /// How the pull request is merged.
    Method,
    /// What the user looks for among the issues.
    Find,
    /// The title of an issue.
    Title,
    Priority,
    /// The tasks that have to be done before this one starts.
    After,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Form {
    /// Which dialog an answer belongs to.
    pub(crate) number: u64,
    /// The project of its task, or the one that a new task goes to. What the dialog asks for
    /// goes there, whichever project is shown by then.
    pub(crate) project: ProjectKey,
    pub(crate) purpose: Purpose,
    /// The row that has the keys, if the dialog has any.
    pub(crate) row: Option<Row>,
    pub(crate) text: Field,
    /// What was in the field before the user wrote anything.
    pub(crate) first: String,
    pub(crate) branch: Field,
    /// The name that the branch gets from the title of the issue. It is in the field
    /// until the user changes it, and empty without an issue.
    pub(crate) suggested: String,
    /// Patterns with spaces between them.
    pub(crate) scope: Field,
    /// The names of the agents, once they were read.
    pub(crate) agents: Option<Result<Vec<String>, String>>,
    /// The agent that the user chose. It stays if the project gets another one that does not
    /// have it.
    pub(crate) chosen: Option<String>,
    /// What the dialog said below its rows when it was drawn last, which can be about that
    /// agent.
    pub(crate) said: Option<String>,
    pub(crate) pull_request: ForPullRequest,
    pub(crate) merge: ForMerge,
    /// The number of the pull request that the dialog closes.
    pub(crate) closes: Option<u64>,
    /// The last run of the task when the dialog was opened, or when the daemon refused
    /// what it asks for.
    run: Option<u32>,
    pub(crate) fix: ForFix,
    pub(crate) resume: ForResume,
    /// How the user saw the task whose text the dialog changes or adds to.
    pub(crate) expects: Option<Expected>,
    pub(crate) issue: ForIssue,
    pub(crate) schedule: Schedule,
    /// Where the text of a new task comes from.
    pub(crate) way: Way,
    pub(crate) picker: Picker,
    pub(crate) group: ForGroup,
    /// Whether a new task begins a conversation with its agent.
    pub(crate) talks: bool,
    /// Whether the dialog of a recheck asks how much more time the gates get that did
    /// not finish. Its field then has one gate in each line.
    pub(crate) more_time: bool,
    pub(crate) take_over: ForTakeOver,
    /// The first reason that is shown.
    pub(crate) scroll: usize,
    /// Which results were known when the dialog was drawn last.
    pub(crate) shown: Option<u64>,
    pub(crate) error: Option<String>,
    /// Whether the daemon was asked and has not answered.
    pub(crate) sending: bool,
    /// The place of the task among those that need the user, when they confirmed.
    place: usize,
}

impl Form {
    /// `first` is what Nook puts into the field, and `typed` is what the user wrote
    /// for it already, which replaces that.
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
            run: None,
            fix: ForFix::default(),
            resume: ForResume::default(),
            expects: None,
            issue: ForIssue::default(),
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
            place: 0,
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

    /// Puts `text` into the field, as what is there before the user writes anything.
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
            ) => &[Row::Text],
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
                | Action::Merge,
                _,
            )
            | Purpose::Issue(_) => &[],
        }
    }

    /// What the dialog shows before it can be confirmed, if the daemon has to say that first.
    fn preview(&self) -> Option<&dyn Answer> {
        Some(match self.purpose {
            Purpose::Act(Action::Resume | Action::Retry, _) => &self.resume.possible,
            Purpose::Act(Action::PullRequest, _) => &self.pull_request.plan,
            Purpose::Act(Action::Merge, _) => &self.merge.plan,
            Purpose::Act(Action::Fix, _) => &self.fix.plan,
            Purpose::Issue(_) => &self.issue.draft,
            Purpose::New | Purpose::Act(..) => return None,
        })
    }

    pub(crate) fn preview_mut(&mut self) -> Option<&mut dyn Answer> {
        Some(match self.purpose {
            Purpose::Act(Action::Resume | Action::Retry, _) => &mut self.resume.possible,
            Purpose::Act(Action::PullRequest, _) => &mut self.pull_request.plan,
            Purpose::Act(Action::Merge, _) => &mut self.merge.plan,
            Purpose::Act(Action::Fix, _) => &mut self.fix.plan,
            Purpose::Issue(_) => &mut self.issue.draft,
            Purpose::New | Purpose::Act(..) => return None,
        })
    }

    /// Whether there is nothing to confirm: the dialog cannot say yet what would be done, or
    /// nothing can be.
    pub(crate) fn waits_for_plan(&self) -> bool {
        // Only a retry that began as a resume has a preview.
        let is_retry = matches!(self.purpose, Purpose::Act(Action::Retry, _));
        let waits = self.preview().is_some_and(|preview| !preview.is_there());
        !is_retry && (waits || self.resume.has_no_way())
    }

    /// Whether the daemon said what is missing for what the dialog is about.
    pub(crate) fn lacks_something(&self) -> bool {
        self.preview().is_some_and(Answer::is_refused)
    }

    /// Takes in what the dialog would do. Gives back what is no answer to what it asked.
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

    /// Goes to the first row if the dialog does not have the one with the keys anymore.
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

    /// Whether closing the dialog would lose something that the user wrote.
    pub(crate) fn has_text(&self) -> bool {
        self.text.text() != self.first
            || self.issue.title.text() != self.issue.first_title
            || self.picker.has_text()
            || self.own_branch().is_some()
            || !self.scope.text().is_empty()
            || self.schedule.change().is_some()
            || self.group.has_text()
    }

    /// The agent that is marked: the one that the user chose, or else `last`, the
    /// agent of the last run, or else for a new task the default one.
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

/// What is known about the results of a task.
pub(crate) enum Known<'a> {
    Reading,
    Failed(&'a str),
    Results(&'a crate::reader::Results),
}

impl App {
    /// The task that the keys of an action are about: the one whose details are
    /// open, or the chosen one of the list that is shown.
    pub(crate) fn current(&self) -> Option<TaskId> {
        let open = self.details.as_ref().map(|details| details.task);
        open.or(self.chosen())
    }

    /// Opens the dialog of `action`, with `text` in its field, or says why the task
    /// does not allow it.
    pub(crate) fn act(&mut self, action: Action, text: &str) {
        let space = self.spaces.shown();
        let Some(overview) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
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
        self.open_form(Purpose::Act(action, id), &first, text);
        if let Some(form) = &mut self.form {
            match action {
                Action::Change => form.schedule = schedule,
                Action::Close => form.closes = number,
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
        form.run = self.last_run(&form);
        self.form = Some(form);
        if let Purpose::Act(Action::Recheck, task) = purpose {
            // Files that are not committed are in the way of it.
            self.read_again(task);
        }
        self.offer_more_time();
        self.bottom = Bottom::Keys;
    }

    /// The results of `task`, up to its last event.
    pub(crate) fn known(&self, task: TaskId) -> Known<'_> {
        match self.reading_of(task).and_then(Reading::known) {
            Some(Ok(results)) => Known::Results(results),
            Some(Err(failure)) => Known::Failed(failure),
            None => Known::Reading,
        }
    }

    /// The last run of the task that the dialog is about.
    fn last_run(&self, form: &Form) -> Option<u32> {
        let space = self.spaces.by_project(&form.project)?;
        Some(space.live.task(form.task()?)?.runs)
    }

    /// The agent of the last run of the task that the dialog is about.
    pub(crate) fn last_agent(&self, form: &Form) -> Option<String> {
        match self.known(form.task()?) {
            Known::Results(results) => results.details.agent.clone(),
            Known::Reading | Known::Failed(_) => None,
        }
    }
}

/// Why the task does not allow `action`, and what the person can do instead.
fn why_not(action: Action, overview: &Task, keys: &Keys) -> String {
    let (id, state, done) = (overview.id, overview.state, action.done());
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
        Action::Fix => {
            return format!("Nothing is wrong with task {id} that its agent could fix.");
        }
        Action::Update => match overview.base_conflict() {
            Some(conflict) if Action::Fix.is_possible(overview) => {
                let conflict = sentence(&conflict.describe());
                return format!("{conflict}. A fix lets the agent of task {id} solve that first.");
            }
            None if !overview.may_need_update() => {
                return format!("Task {id} has the last changes of the tasks that it needs.");
            }
            _ => {}
        },
        _ => {}
    }
    if is_about_the_verdict && overview.rejection().is_some() {
        format!("You rejected task {id}, so it cannot be {done}.")
    } else if let Some(before) = overview.lost().filter(|_| is_about_the_verdict) {
        let was = before.state;
        format!(
            "Task {id} was {was} before its conversation could not go on, so it cannot be {done}."
        )
    } else {
        format!("Task {id} is {state}, so it cannot be {done}.")
    }
}

/// `text` with a capital letter at its start.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

#[cfg(test)]
mod tests;
