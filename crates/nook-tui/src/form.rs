//! The dialogs that ask before something is done, and what follows.
//!
//! A dialog stays open until the daemon has answered, so that a refusal is shown
//! where the user decided.

use nook_client::text::one_line;
use nook_core::event::Verdict;
use nook_core::fix::{Fault, FixPlan};
use nook_core::hold;
use nook_core::limit::{self, GateLimit};
use nook_core::note_issue::IssueDraft;
use nook_core::pattern::PathPattern;
use nook_core::project::ProjectName;
use nook_core::prompt::Expected;
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::{ClosedInQueue, MergeMethod, MergePlan, Plan};
use nook_core::queue::Turn;
use nook_core::scheduler::{NewTask, Work};
use nook_core::status::TaskReport;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::ui_settings::Keys;
use nook_core::worktree::{DropOutcome, Ended};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::Action;
use crate::app::{App, Bottom, Group, Link};
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::behind::Wants;
use crate::by_hand::ForTakeOver;
use crate::card::needs_you;
use crate::field::Field;
use crate::group_task::ForGroup;
use crate::issues::{Picker, Way};
use crate::keys::fill;
use crate::no_resume;
use crate::preview::Preview;
use crate::project_group::{Card, Entry};
use crate::prompt_form;
use crate::reader::Reading;
use crate::rerun_ci;
use crate::resume::{ForResume, text_for_retry};
use crate::review::{Review, why_none};
use crate::schedule::Schedule;
use crate::ui::Does;

/// What a dialog says when a click beside it would close it and lose what the user
/// wrote.
const KEPT: &str = "Still open, to keep what you wrote. esc closes it.";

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
    pub(crate) review: Review,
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

/// What only the dialog for a pull request has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForPullRequest {
    /// What would be done, or what is missing for it, once GitHub has answered.
    pub(crate) plan: Preview<Plan>,
    pub(crate) draft: bool,
}

/// What only the dialog for a merge has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForMerge {
    /// What would be merged, or why nothing can be, once GitHub has answered.
    pub(crate) plan: Preview<MergePlan>,
    /// How the user wants it merged, if they chose that.
    pub(crate) chosen: Option<MergeMethod>,
}

impl ForMerge {
    /// How the repository allows a merge, with the default first.
    pub(crate) fn methods(&self) -> &[MergeMethod] {
        self.plan.plan().map_or(&[], |plan| &plan.methods)
    }

    /// The place of the method that is marked, among [`Self::methods`].
    pub(crate) fn at(&self) -> usize {
        let mut methods = self.methods().iter();
        let chosen = methods.position(|method| Some(*method) == self.chosen);
        chosen.unwrap_or(0)
    }

    fn turn(&mut self, forward: bool) {
        let count = self.methods().len();
        let by = if forward { 1 } else { count.saturating_sub(1) };
        let next = (self.at() + by).checked_rem(count);
        self.chosen = next.map(|at| self.methods()[at]);
    }
}

/// What only the dialog for a fix has.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForFix {
    /// What is wrong, or why nothing can be fixed, once the daemon has answered.
    pub(crate) plan: Preview<FixPlan>,
    /// Whether the user changes what the agent is told.
    pub(crate) edits: bool,
    /// Whether the text of the user is about what was wrong before.
    pub(crate) is_old: bool,
    /// The last event of the task that the plan knew from which the text in the field is.
    pub(crate) as_of: u64,
}

/// What only the dialog for an issue has. Its text is in [`Form::text`].
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForIssue {
    /// The run whose note it is from, or `None` for the last note without an issue.
    pub(crate) run: Option<u32>,
    /// What Nook drafted, or why there is nothing to draft, once the daemon has answered.
    pub(crate) draft: Preview<IssueDraft>,
    pub(crate) title: Field,
    /// What was in the title before the user changed it.
    first_title: String,
}

impl Default for ForIssue {
    fn default() -> Self {
        Self {
            run: None,
            draft: Preview::default(),
            title: Field::line(),
            first_title: String::new(),
        }
    }
}

impl Form {
    /// `first` is what Nook puts into the field, and `typed` is what the user wrote
    /// for it already, which replaces that.
    fn new(number: u64, purpose: Purpose, first: &str, typed: &str) -> Self {
        let is_line = purpose.has_one_line();
        let field_with = |text: &str| {
            let mut field = if is_line {
                Field::line()
            } else {
                Field::lines()
            };
            field.insert(text);
            field
        };
        let field = field_with(first);
        let first = field.text().to_owned();
        let field = if typed.is_empty() {
            field
        } else {
            field_with(typed)
        };
        let mut form = Self {
            number,
            purpose,
            row: None,
            first,
            text: field,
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
            review: Review::default(),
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
        form.row = form.rows().first().copied();
        form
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
            Purpose::New if self.way == Way::Review => &[Row::Agent],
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
                | Action::RerunCi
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

    /// Whether a new pull request is opened, as far as GitHub has answered.
    fn opens_one(&self) -> bool {
        let plan = self.pull_request.plan.plan();
        plan.is_some_and(|plan| plan.target.pull_request.is_none())
    }

    /// Whether there is nothing to confirm: the dialog cannot say yet what would be done, or
    /// nothing can be.
    pub(crate) fn waits_for_plan(&self) -> bool {
        match self.purpose {
            Purpose::Act(Action::Resume, _) => {
                self.resume.possible.said.is_none() || self.resume.has_no_way()
            }
            Purpose::Act(Action::PullRequest, _) => self.pull_request.plan.said.is_none(),
            Purpose::Act(Action::Merge, _) => self.merge.plan.said.is_none(),
            Purpose::Act(Action::Fix, _) => self.fix.plan.said.is_none(),
            Purpose::Issue(_) => self.issue.draft.said.is_none(),
            Purpose::New => self.way == Way::Review && self.review.is_reading,
            Purpose::Act(..) => false,
        }
    }

    /// Whether the daemon said what is missing for what the dialog is about.
    pub(crate) fn lacks_something(&self) -> bool {
        self.pull_request.plan.is_refused()
            || self.merge.plan.is_refused()
            || self.fix.plan.is_refused()
            || self.resume.possible.is_refused()
            || self.issue.draft.is_refused()
            || self.way == Way::Review && self.review.failure.is_some()
    }

    /// Whether `response` is what the dialog shows before it is confirmed.
    fn is_plan(&self, response: &Response) -> bool {
        matches!(
            (self.purpose, response),
            (
                Purpose::Act(Action::PullRequest, _),
                Response::PullRequestPlan(_)
            ) | (Purpose::Act(Action::Merge, _), Response::MergePlan(_))
                | (Purpose::Act(Action::Fix, _), Response::FixPlan(_))
                | (Purpose::Act(Action::Resume, _), Response::TaskDetails(_))
                | (Purpose::Issue(_), Response::IssueDraft(_))
                | (Purpose::New, Response::IssuesPlanned { .. })
        )
    }

    /// Takes in what the dialog would do, or why nothing can be done.
    fn take_plan(&mut self, plan: Result<Response, String>) {
        match (self.purpose, plan) {
            (_, Ok(Response::PullRequestPlan(plan))) => self.take_pull_request_plan(Ok(plan)),
            (_, Ok(Response::MergePlan(plan))) => self.take_merge_plan(Ok(plan)),
            (_, Ok(Response::FixPlan(plan))) => self.take_fix_plan(Ok(plan)),
            (_, Ok(Response::TaskDetails(details))) => self.take_possible(Ok(&details)),
            (_, Ok(Response::IssueDraft(draft))) => self.take_issue_draft(Ok(draft)),
            (_, Ok(Response::IssuesPlanned { issues })) => self.review.take(Ok(issues)),
            // Only a plan comes here.
            (_, Ok(_)) => {}
            (Purpose::New, Err(error)) => self.review.take(Err(error)),
            (Purpose::Act(Action::Merge, _), Err(error)) => self.take_merge_plan(Err(error)),
            (Purpose::Act(Action::Fix, _), Err(error)) => self.take_fix_plan(Err(error)),
            (Purpose::Act(Action::Resume, _), Err(error)) => self.take_possible(Err(error)),
            (Purpose::Issue(_), Err(error)) => self.take_issue_draft(Err(error)),
            (_, Err(error)) => self.take_pull_request_plan(Err(error)),
        }
    }

    /// Goes to the first row if the dialog does not have the one with the keys anymore.
    pub(crate) fn keep_a_row(&mut self) {
        if self.row.is_none_or(|row| !self.rows().contains(&row)) {
            self.row = self.rows().first().copied();
        }
    }

    /// Takes in what Nook drafted from the note. What the user wrote stays.
    fn take_issue_draft(&mut self, draft: Result<Box<IssueDraft>, String>) {
        if let Ok(draft) = &draft {
            if self.text.text() == self.first {
                self.text = Field::lines();
                self.text.insert(&draft.body);
                self.text.text().clone_into(&mut self.first);
            }
            let title = &mut self.issue;
            if title.title.text() == title.first_title {
                title.title = Field::line();
                title.title.insert(&draft.title);
                title.title.text().clone_into(&mut title.first_title);
            }
        }
        self.issue.draft.take(draft);
        self.keep_a_row();
    }

    fn take_more_time(&mut self, gates: &str) {
        if self.sending || gates == self.first || self.text.text() != self.first {
            return;
        }
        self.text = Field::lines();
        self.text.insert(gates);
        self.text.text().clone_into(&mut self.first);
        self.more_time = !gates.is_empty();
        self.row = self.rows().first().copied();
        self.error = None;
    }

    /// Takes in what is wrong with the task. A text that the user changed stays.
    fn take_fix_plan(&mut self, plan: Result<Box<FixPlan>, String>) {
        if let Ok(plan) = &plan {
            let mut prompt = Field::lines();
            prompt.insert(&plan.prompt);
            let is_new = prompt.text() != self.first;
            if self.text.text() == self.first {
                prompt.text().clone_into(&mut self.first);
                self.text = prompt;
                self.fix.as_of = plan.as_of;
            } else if is_new {
                self.fix.is_old = true;
            }
        }
        self.fix.plan.take(plan);
    }

    /// Takes in what GitHub says. What the user wrote stays.
    fn take_pull_request_plan(&mut self, plan: Result<Box<Plan>, String>) {
        if let Ok(plan) = &plan
            && self.text.text() == self.first
        {
            self.text = Field::line();
            self.text.insert(&plan.title);
            self.text.text().clone_into(&mut self.first);
        }
        self.pull_request.plan.take(plan);
        self.keep_a_row();
    }

    /// Takes in what would be merged. The method that the user chose stays.
    fn take_merge_plan(&mut self, plan: Result<Box<MergePlan>, String>) {
        self.merge.plan.take(plan);
        self.row = self.rows().first().copied();
    }

    /// Whether a pull request that was closed is to be done again.
    pub(crate) fn is_about_closed(&self) -> bool {
        let plan = self.fix.plan.plan();
        plan.is_some_and(|plan| plan.faults().contains(&Fault::Closed))
    }

    fn next_row(&mut self, forward: bool) {
        let rows = self.rows();
        if let Some(at) = rows.iter().position(|&row| Some(row) == self.row) {
            let by = if forward { 1 } else { rows.len() - 1 };
            self.row = Some(rows[(at + by) % rows.len()]);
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
            || !self.review.marked.is_empty()
            || self.group.has_text()
    }

    /// The name of the branch, if the user typed or changed it.
    fn own_branch(&self) -> Option<&str> {
        let name = self.branch.text().trim();
        (!name.is_empty() && name != self.suggested).then_some(name)
    }

    /// Puts `name` into the field for the branch, unless the user has typed another one.
    pub(crate) fn suggest_branch(&mut self, name: &str) {
        if self.own_branch().is_none() {
            self.branch = Field::line();
            self.branch.insert(name);
        }
        name.clone_into(&mut self.suggested);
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

    fn turn(&mut self, last: Option<&str>, forward: bool) {
        let Some(Ok(agents)) = &self.agents else {
            return;
        };
        let count = agents.len();
        if count == 0 {
            return;
        }
        let marked = self.agent(last);
        let at = agents
            .iter()
            .position(|agent| Some(agent.as_str()) == marked);
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        self.chosen = Some(agents[next].clone());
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
        let (id, state) = (overview.id, overview.state);
        if !action.is_possible(overview) {
            let done = action.done();
            let is_fix = action == Action::Fix;
            let what_is_missing = match action {
                Action::PullRequest => overview.commit_to_push().err(),
                Action::Merge => overview.pull_request_to_merge().err(),
                Action::RerunCi => overview.checks_to_run_again().err(),
                Action::Close => overview.pull_request_to_close().err(),
                _ => None,
            };
            let why = if let Some(error) = what_is_missing {
                sentence(&error.to_string())
            } else if action == Action::Prompt {
                prompt_form::why_not(overview, &self.keys())
            } else if action == Action::NoResume {
                no_resume::why_not(id)
            } else if is_fix {
                format!("Nothing is wrong with task {id} that its agent could fix.")
            } else if action == Action::Update
                && let Some(conflict) = overview.base_conflict()
                && Action::Fix.is_possible(overview)
            {
                let conflict = sentence(&conflict.describe());
                format!("{conflict}. A fix lets the agent of task {id} solve that first.")
            } else if action == Action::Update
                && overview.base_conflict().is_none()
                && !overview.may_need_update()
            {
                format!("Task {id} has the last changes of the tasks that it needs.")
            } else if !action.is_allowed_in(state) {
                format!("Task {id} is {state}, so it cannot be {done}.")
            } else if overview.rejection().is_some() {
                format!("You rejected task {id}, so it cannot be {done}.")
            } else {
                let before = overview.verdict_state();
                format!(
                    "Task {id} was {before} before its conversation could not go on, so it cannot \
                     be {done}."
                )
            };
            self.bottom = Bottom::Wrong(why);
            return;
        }
        let first = match action {
            Action::Retry => text_for_retry(overview),
            Action::Prompt => prompt_form::first(overview),
            _ => String::new(),
        };
        let expects = prompt_form::seen(overview);
        let number = overview.pull_request.as_ref().map(|open| open.number);
        let schedule = Schedule::of(overview);
        self.open_form(Purpose::Act(action, id), &first, text);
        if let Some(form) = self.form.as_mut().filter(|_| action == Action::Change) {
            form.schedule = schedule;
        }
        if let Some(form) = self.form.as_mut().filter(|_| action == Action::Close) {
            form.closes = number;
        }
        if let Some(form) = self.form.as_mut().filter(|_| action == Action::Prompt) {
            form.expects = expects;
        }
    }

    /// Puts the gates that did not finish into the dialog of a recheck, each in a line
    /// with the limit that Nook suggests, once the results are read. What the user wrote
    /// stays.
    pub(crate) fn offer_more_time(&mut self) {
        let Some(Purpose::Act(Action::Recheck, task)) = self.form.as_ref().map(|it| it.purpose)
        else {
            return;
        };
        let Known::Results(results) = self.known(task) else {
            return;
        };
        // Every gate has to run on new commits.
        let is_same = results.details.task.by_hand.is_none();
        let gates = results.details.did_not_finish().into_iter();
        let lines: Vec<String> = gates
            .filter(|_| is_same)
            .map(|gate| format!("{} {}", gate.name, limit::show(gate.timeout)))
            .collect();
        if let Some(form) = &mut self.form {
            form.take_more_time(&lines.join("\n"));
        }
    }

    pub(crate) fn open_form(&mut self, purpose: Purpose, first: &str, typed: &str) {
        let mut form = Form::new(self.next_number(), purpose, first, typed);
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

    /// Opens the dialog for an issue from the note of the agent in `run`, or by
    /// default from its last note without an issue. Says why not if the results that
    /// were read show that there is no such note.
    pub(crate) fn offer_issue(&mut self, run: Option<u32>) {
        let space = self.spaces.shown();
        let Some(overview) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
            return;
        };
        let id = overview.id;
        if overview.note.is_none() {
            self.bottom = Bottom::Wrong(format!("The agent of task {id} left no note."));
            return;
        }
        if let Known::Results(results) = self.known(id) {
            let with_note =
                results.details.agent_runs.iter().filter(|report| {
                    report.note.is_some() && run.is_none_or(|run| report.run == run)
                });
            let notes: Vec<_> = with_note.collect();
            let without_issue = notes.iter().find(|report| report.issue.is_none());
            let why = match (notes.last(), without_issue) {
                (None, _) => Some(format!("The agent of task {id} left no note.")),
                (Some(report), None) => report.issue.as_ref().map(|issue| {
                    format!("Issue #{} was opened from this note already.", issue.number)
                }),
                (Some(_), Some(_)) => None,
            };
            if let Some(why) = why {
                self.bottom = Bottom::Wrong(why);
                return;
            }
        }
        let mut form = Form::new(self.next_number(), Purpose::Issue(id), "", "");
        form.issue.run = run;
        self.ask_for_plan(&mut form);
        self.form = Some(form);
        self.bottom = Bottom::Keys;
    }

    /// Finds out what a pull request, a merge, a fix, an issue, or the tasks of several
    /// issues would be, or whether a task can be resumed, if `form` is for one.
    fn ask_for_plan(&mut self, form: &mut Form) {
        if form.way == Way::Review {
            self.ask_for_review(form);
            return;
        }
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

    /// Does what `key` does in the dialog for a fix, as long as no field has the keys.
    /// Returns whether the dialog is done.
    fn fix_key(&mut self, form: &mut Form, key: char) -> bool {
        match key {
            'e' if form.fix.plan.plan().is_some() => {
                form.fix.edits = true;
                form.row = Some(Row::Text);
                self.ask_for_agents(form);
                return false;
            }
            'i' => self.talk_to_current(),
            'f' if self.can_run_as_asked(form) => self.act(Action::Retry, ""),
            'D' if form.is_about_closed() => self.act(Action::Drop, ""),
            _ => return false,
        }
        true
    }

    /// Whether the dialog for a fix also leads to a run with the prompt of the task.
    pub(crate) fn can_run_as_asked(&self, form: &Form) -> bool {
        let task = form.task().and_then(|id| self.spaces.shown().live.task(id));
        task.is_some_and(|overview| Action::Retry.is_possible(overview))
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
        let overview = self.spaces.shown().live.task(form.task()?)?;
        Some(overview.runs)
    }

    /// The agent of the last run of the task that the dialog is about.
    pub(crate) fn last_agent(&self, form: &Form) -> Option<String> {
        match self.known(form.task()?) {
            Known::Results(results) => results.details.agent.clone(),
            Known::Reading | Known::Failed(_) => None,
        }
    }

    pub(crate) fn form_key(&mut self, key: KeyEvent) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        match key.code {
            _ if form.schedule.list.is_some() => self.list_key(&mut form, key),
            KeyCode::Esc => return self.go_back_behind(&form.group),
            KeyCode::Enter if key.modifiers.is_empty() && form.way == Way::Pick => {
                if self.pick(&mut form) {
                    return;
                }
            }
            KeyCode::Enter if key.modifiers.is_empty() => self.confirm(&mut form),
            _ if form.sending => {}
            code => {
                form.error = None;
                let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                let scrolls = matches!(
                    form.purpose,
                    Purpose::Act(Action::Approve | Action::PullRequest | Action::Fix, _)
                );
                let picks = form.way == Way::Pick;
                let reviews = form.way == Way::Review;
                if let KeyCode::Char(key) = code
                    && form.row.is_none()
                    && matches!(form.purpose, Purpose::Act(Action::Fix, _))
                {
                    if self.fix_key(&mut form, key) {
                        return;
                    }
                    self.form = Some(form);
                    return;
                }
                match code {
                    KeyCode::Char('t')
                        if key.modifiers == KeyModifiers::CONTROL
                            && form.purpose == Purpose::New =>
                    {
                        self.switch_tab(&mut form);
                    }
                    KeyCode::Char('s') if key.modifiers == KeyModifiers::CONTROL && picks => {
                        if let Some(number) = form.picker.chosen().map(|issue| issue.number) {
                            self.mark(&mut form, number);
                        }
                    }
                    KeyCode::Char(letter) if reviews && key.modifiers.is_empty() => {
                        self.review_key(&mut form, letter);
                    }
                    KeyCode::Down if reviews => self.step_in_review(&mut form, 1),
                    KeyCode::Up if reviews => self.step_in_review(&mut form, -1),
                    KeyCode::Down if picks => form.picker.step(1),
                    KeyCode::Up if picks => form.picker.step(-1),
                    KeyCode::Tab => form.next_row(!shift),
                    KeyCode::BackTab => form.next_row(false),
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Agent) => {
                        let last = self.last_agent(&form);
                        form.turn(last.as_deref(), code == KeyCode::Right);
                    }
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Project) => {
                        self.turn_project(&mut form, code == KeyCode::Right);
                    }
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Method) => {
                        form.merge.turn(code == KeyCode::Right);
                    }
                    KeyCode::Left | KeyCode::Right if form.row == Some(Row::Priority) => {
                        form.schedule.turn(code == KeyCode::Right);
                    }
                    KeyCode::Char(' ' | '\u{3000}') if form.row == Some(Row::After) => {
                        form.schedule.open_list();
                    }
                    KeyCode::Char('x') if !self.given_up(&form).is_empty() => {
                        self.take_given_up_away(&mut form);
                    }
                    KeyCode::Char(letter) if let Some(other) = self.leads_to(&form, letter) => {
                        return self.act(other, "");
                    }
                    KeyCode::Char(' ') if form.row == Some(Row::Draft) => {
                        form.pull_request.draft = !form.pull_request.draft;
                    }
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ' | '\u{3000}')
                        if form.row == Some(Row::Talk) =>
                    {
                        form.talks = !form.talks;
                    }
                    // The drawing stops at the last reason.
                    KeyCode::Down if scrolls && !form.fix.edits => form.scroll += 1,
                    KeyCode::Up if scrolls && !form.fix.edits => {
                        form.scroll = form.scroll.saturating_sub(1);
                    }
                    _ => {
                        if let Some(field) = form.field_mut() {
                            let before = field.text().to_owned();
                            field.key(key);
                            if picks && before != form.picker.find.text() {
                                form.picker.at = 0;
                            }
                        }
                    }
                }
            }
        }
        self.form = Some(form);
    }

    /// Asks the daemon to do what the dialog is about. Only what the user has to
    /// fill in is checked here.
    fn confirm(&mut self, form: &mut Form) {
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
            Purpose::New if form.way == Way::Review => {
                form.ensure_agent(&self.spaces.shown().label)?;
                return self.request_for_review(form, project, agent().as_deref());
            }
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
                    Way::Write | Way::Pick | Way::Review => None,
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
            Action::RerunCi => Request::RerunCi { project, task },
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

    /// Refuses as long as the dialog has not shown the results of `task`, unless they
    /// cannot be read. `what` is what it shows of them.
    fn ensure_seen(&self, form: &Form, task: TaskId, what: &str) -> Result<(), String> {
        match self.known(task) {
            Known::Reading => Err(format!("The {what} are still being read.")),
            Known::Results(_)
                if form.shown != self.reading_of(task).map(|reading| reading.revision) =>
            {
                Err(format!(
                    "The {what} have just been read. Look at them first."
                ))
            }
            Known::Results(_) | Known::Failed(_) => Ok(()),
        }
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
            (Then::Plan { form }, Ok(Got::Response(plan)))
                if self
                    .form
                    .as_ref()
                    .is_some_and(|open| open.number == form && open.is_plan(&plan)) =>
            {
                if let Some(open) = self.form_numbered(form) {
                    open.take_plan(Ok(plan));
                }
                self.retry_instead();
            }
            (Then::Plan { form }, Err(error)) => {
                if let Some(open) = self.form_numbered(form) {
                    open.take_plan(Err(sentence(&one_line(&error))));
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
            (Then::Behind(about), got) => self.behind_answered(about, got),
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
            (Then::Kept { number }, got) => self.kept_answered(number, got),
            (Then::Lead(about), got) => self.lead_answered(about, got),
            (Then::LeadMay { form }, got) => self.lead_may_answered(form, got),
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
    fn was_done(
        &mut self,
        form: u64,
        project: &ProjectName,
        purpose: Purpose,
        response: &Response,
    ) {
        if let Response::TasksRefused { mistakes } = response {
            return self.was_refused(form, project, purpose, &why_none(mistakes));
        }
        let goes_on = self.can_be_pushed_after(project, purpose, response);
        if let Some(open) = self.form.take_if(|open| open.number == form) {
            self.go_on(open, response, goes_on);
        }
        let said = said(purpose, response, goes_on, &self.keys());
        if let (Purpose::Act(Action::Drop, task), Bottom::Message(text)) = (purpose, &said) {
            self.ask_behind(project.clone(), task, Wants::Offer(text.clone()));
        }
        self.tell_about(project, said);
    }

    /// Says why the daemon did not do what the dialog `form` asked for: in the dialog,
    /// if it is still open, or else at the bottom.
    fn was_refused(&mut self, form: u64, project: &ProjectName, purpose: Purpose, error: &str) {
        if let Some(mut open) = self.form.take_if(|open| open.number == form) {
            open.sending = false;
            open.error = Some(one_line(error));
            // A part of it may be done, such as the push, or something else may be
            // wrong by now.
            self.ask_for_plan(&mut open);
            open.run = self.last_run(&open);
            // The user has read that the task is not as before.
            let overview = open.task().and_then(|id| self.spaces.shown().live.task(id));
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
            // They may run, if only the answer was lost.
            Purpose::Act(Action::RerunCi, task) => format!("The checks of task {task} on GitHub"),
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
        let (purpose, place) = (open.purpose, open.place);
        let task = match response {
            Response::Task(task) => task,
            Response::TaskDecided { task, .. } => task.as_ref(),
            Response::TaskDropped(dropped) => dropped.task.as_ref(),
            Response::TasksRequested { tasks } => match tasks.first() {
                Some(first) => &first.task,
                None => return,
            },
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
                self.spaces.shown_mut().follow = Some((task.id, false));
                self.sync();
                return;
            }
            _ => {}
        }
        let project = &self.spaces.shown().project;
        let needs_you = self
            .told(project, task)
            .is_some_and(|task| needs_you(&task));
        if self.details.is_some() || goes_on || needs_you {
            return;
        }
        let (board, space) = (self.board(), self.spaces.shown().number);
        let done = Card {
            space,
            task: task.id,
        };
        let waiting = board.column(Group::NeedsYou).iter().copied();
        let others: Vec<Card> = waiting.filter(|&card| card != done).collect();
        if let Some(last) = others.len().checked_sub(1) {
            self.choose(others[place.min(last)]);
        }
    }

    /// Whether the user approved a task that can get a pull request now. The daemon may
    /// answer before the event of the approval comes.
    fn can_be_pushed_after(
        &self,
        project: &ProjectName,
        purpose: Purpose,
        response: &Response,
    ) -> bool {
        let (Purpose::Act(Action::Approve, _), Response::TaskDecided { task, .. }) =
            (purpose, response)
        else {
            return false;
        };
        self.told(project, task)
            .is_some_and(|overview| overview.commit_to_push().is_ok())
    }

    /// The task of `project` as it is when it is in the state that `task` says.
    fn told(&self, project: &ProjectName, task: &TaskReport) -> Option<Task> {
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
    pub(crate) fn tell_about(&mut self, project: &ProjectName, what: Bottom) {
        if self.spaces.shown_entry() == Entry::Project(project.clone()) {
            return self.tell(what);
        }
        let label = match self.spaces.by_project(project) {
            Some(space) => space.label.clone(),
            None => project.to_string(),
        };
        self.tell(match what {
            Bottom::Message(text) => Bottom::Message(format!("{label}: {text}")),
            Bottom::Done { text, .. } => Bottom::done(format!("{label}: {text}")),
            Bottom::Wrong(text) => Bottom::Wrong(format!("{label}: {text}")),
            other => other,
        });
    }

    /// Pasted text goes into the field that has the keys.
    pub(crate) fn paste_into_form(&mut self, pasted: &str) {
        if let Some(form) = self.form.as_mut().filter(|form| !form.sending)
            && let Some(field) = form.field_mut()
        {
            field.insert(pasted);
            form.picker.at = 0;
            form.error = None;
        }
    }

    /// Does something with the open dialog, which is closed if `work` returns true.
    fn change_form(&mut self, work: impl FnOnce(&mut Self, &mut Form) -> bool) {
        if let Some(mut form) = self.form.take()
            && !work(self, &mut form)
        {
            self.form = Some(form);
        }
    }

    /// Does what a click on a part of the open dialog does. Nothing changes while the
    /// daemon has not answered.
    pub(crate) fn click_in_form(&mut self, does: Does) {
        self.change_form(|app, form| {
            if form.sending {
                return false;
            }
            match does {
                Does::Tab(issues) => app.show_tab(form, issues),
                Does::Pick(at) => {
                    form.picker.at = at;
                    let marked = form.picker.chosen().map(|issue| issue.number);
                    match marked.filter(|_| !form.review.marked.is_empty()) {
                        Some(number) => app.mark(form, number),
                        None => return app.pick(form),
                    }
                }
                Does::Mark(number) => app.mark(form, number),
                Does::Planned(number) => form.review.choose(number),
                Does::Row(row) => {
                    form.row = Some(row);
                    if row == Row::After {
                        form.schedule.open_list();
                    }
                    form.pull_request.draft ^= row == Row::Draft;
                    form.talks ^= row == Row::Talk;
                }
                // They are in their rows.
                Does::Agent(agent) => {
                    form.row = Some(Row::Agent);
                    form.chosen = Some(agent);
                }
                Does::Method(method) => {
                    form.row = Some(Row::Method);
                    form.merge.chosen = Some(method);
                }
                Does::Priority(priority) => {
                    form.row = Some(Row::Priority);
                    form.schedule.priority = priority;
                }
                Does::InProject(number) => app.put_into(form, number),
                Does::After(task) => app.switch_after(form, task),
                _ => {}
            }
            false
        });
    }

    /// A click beside the open dialog closes it, unless it has something that the user
    /// wrote. From the list of tasks, it only goes back to the dialog.
    pub(crate) fn leave_dialog(&mut self) {
        if let Some(form) = self.form.as_mut().filter(|it| it.schedule.list.is_some()) {
            form.leave_list();
            return;
        }
        if self.behind.is_some() {
            return self.behind_key(KeyCode::Esc.into());
        }
        let (has_text, sending, error) = match (&mut self.form, &mut self.project_form) {
            (Some(form), _) => (form.has_text(), form.sending, &mut form.error),
            (None, Some(form)) => (form.has_text(), form.sending, &mut form.error),
            (None, None) => return self.leave_new_project(),
        };
        if !has_text {
            self.close_form();
            self.project_form = None;
        } else if !sending {
            *error = Some(KEPT.to_owned());
        }
    }

    /// The wheel over the open dialog moves its list, or its reasons.
    pub(crate) fn scroll_form(&mut self, steps: isize) {
        self.change_form(|app, form| {
            if form.schedule.list.is_some() {
                app.step_in_list(form, steps);
            } else if form.way == Way::Pick {
                form.picker.step(steps);
            } else if form.way == Way::Review {
                app.step_in_review(form, steps);
            } else {
                form.scroll = form.scroll.saturating_add_signed(steps.signum());
            }
            false
        });
    }
}

fn request_for_fix(
    form: &Form,
    project: ProjectName,
    task: TaskId,
    agent: Option<String>,
) -> Result<Request, String> {
    let plan = form.fix.plan.seen();
    let plan = plan.ok_or("What is wrong has just been read. Look at it first.")?;
    let text = form.text.text();
    if text.trim().is_empty() {
        return Err("The prompt is empty.".to_owned());
    }
    // The field does not keep every character as it was.
    let (prompt, as_of) = if text == form.first {
        (plan.prompt.clone(), plan.as_of)
    } else {
        (text.to_owned(), form.fix.as_of)
    };
    Ok(Request::FixTask {
        project,
        task,
        faults: plan.faults(),
        prompt,
        as_of,
        agent,
    })
}

fn request_for_pull_request(
    form: &Form,
    project: ProjectName,
    task: TaskId,
) -> Result<Request, String> {
    let plan = form.pull_request.plan.seen();
    let plan = plan.ok_or("GitHub has just answered. Look at it first.")?;
    let title = form.text.text().trim();
    if form.opens_one() && title.is_empty() {
        return Err("The title is empty.".to_owned());
    }
    Ok(Request::OpenPullRequest {
        project,
        task,
        target: plan.target.clone(),
        title: title.to_owned(),
        draft: form.pull_request.draft,
    })
}

fn request_for_merge(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let plan = form.merge.plan.seen();
    let plan = plan.ok_or("GitHub has just answered. Look at it first.")?;
    let method = plan.methods.get(form.merge.at());
    Ok(Request::MergePullRequest {
        project,
        task,
        target: plan.target.clone(),
        method: *method.ok_or("The repository allows no merge.")?,
    })
}

/// The issue exactly as the dialog shows it, to the repository that it names. Only
/// the spaces around the title go.
fn request_for_issue(form: &Form, project: ProjectName, task: TaskId) -> Result<Request, String> {
    let draft = form.issue.draft.seen();
    let draft = draft.ok_or("The issue has just been drafted. Look at it first.")?;
    let title = form.issue.title.text().trim();
    if title.is_empty() {
        return Err("The title is empty.".to_owned());
    }
    Ok(Request::OpenIssue {
        project,
        task,
        confirmed: IssueDraft {
            run: draft.run,
            repository: draft.repository.clone(),
            title: title.to_owned(),
            body: form.text.text().to_owned(),
        },
    })
}

/// `text` with a capital letter at its start.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

/// The limits in the field of a recheck: a gate in each line, its name and then its
/// limit. An empty field asks for a recheck of every gate.
fn more_time(text: &str) -> Result<Vec<GateLimit>, String> {
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    lines
        .map(|line| {
            let mut words = line.split_whitespace();
            let (Some(name), Some(given), None) = (words.next(), words.next(), words.next()) else {
                return Err(format!(
                    "Write a gate and its limit in each line, such as \"mutants 90m\", not {:?}.",
                    line.trim()
                ));
            };
            let timeout = limit::parse(given)
                .map_err(|error| sentence(&format!("{error}, in the line of {name}.")))?;
            Ok(GateLimit {
                name: name.to_owned(),
                timeout,
            })
        })
        .collect()
}

/// Why the `task` waits: because of its closed pull request, for the same files as one that runs, or
/// `for_what`.
fn why_it_waits(task: &TaskReport, for_what: &str) -> String {
    let same_files = task.turn.as_deref().and_then(Turn::same_files_hold);
    match (hold::by_closing(&task.reason), same_files) {
        // The others come first, and then a rule can still drop it.
        (Some((ClosedInQueue::Held, why)), _) if task.state == TaskState::Waiting => {
            format!("for {for_what}; {why}")
        }
        // It also says what else holds the task back.
        (Some((_, why)), _) => format!("because {why}"),
        (None, Some(hold)) => format!("because {hold}"),
        (None, None) => format!("for {for_what}"),
    }
}

/// What a task that does not run yet waits for.
pub(crate) fn what_it_waits_for(task: &TaskReport) -> &'static str {
    let turn = task.turn.as_deref();
    let conflict = turn.and_then(|turn| turn.open_conflict(&task.held_back_by));
    match task.state {
        TaskState::Waiting if conflict.is_some() => "you to solve a conflict",
        TaskState::Waiting => "other tasks",
        _ => hold::lacks(&task.reason).unwrap_or("a slot"),
    }
}

/// What follows after it was said that a conversation started for this `reason`: that a disk is
/// short, or nothing.
fn but_short(reason: &str) -> String {
    let warning = hold::warning(reason).map(one_line);
    warning.map_or_else(String::new, |warning| format!(" But {warning}."))
}

/// Where a task is that is not on the board anymore, for [`fill`].
pub(crate) const SHOWS_CLOSED: &str = "<closed> shows the closed tasks.";

/// What is said after a task was dropped, also if its teardown did not succeed or files are left.
fn said_of_drop(ended: &Ended<DropOutcome>, keys: &Keys) -> String {
    let id = ended.task.id;
    let where_it_is = fill(keys, SHOWS_CLOSED);
    let text = match &ended.outcome {
        DropOutcome::Cancelled => format!("Cancelled task {id}. {where_it_is}"),
        DropOutcome::WorktreeRemoved {
            saved: Some(commit),
        } => {
            let commit = commit.get(..12).unwrap_or(commit);
            format!("Dropped task {id}. Its uncommitted changes are in commit {commit}.")
        }
        _ => format!("Dropped task {id}. {where_it_is}"),
    };
    let problems = [&ended.teardown_failure, &ended.left].into_iter().flatten();
    problems.fold(text, |text, problem| {
        format!("{text} But {}.", one_line(problem))
    })
}

/// What is said after `task` was to stop.
fn said_of_stop(task: &TaskReport) -> Bottom {
    let id = task.id;
    match task.state {
        TaskState::Error => Bottom::done(format!("Stopped task {id}.")),
        // Something else needs a look, so only the conversation ended. Another stop ends the gates.
        TaskState::Verifying => Bottom::Message(format!(
            "Stopped the conversation about task {id}. Its gates come next."
        )),
        // It ended by itself, or it is as before a conversation in which nothing happened.
        state => Bottom::Message(format!("Task {id} has ended, and is {state}.")),
    }
}

/// What is said about an answer that does not belong to what was asked.
fn unexpected(response: &Response) -> Bottom {
    let error = nook_client::unexpected(response.clone());
    Bottom::Wrong(one_line(&error.to_string()))
}

/// What is said after the daemon did something. `goes_on` is whether an approved task
/// can get a pull request.
fn said(purpose: Purpose, response: &Response, goes_on: bool, keys: &Keys) -> Bottom {
    let (task, dropped) = match response {
        Response::ChecksRunAgain(answer) => return rerun_ci::said(purpose, answer),
        Response::Task(task) => (task, None),
        Response::TaskDecided { task, .. } => (task.as_ref(), None),
        Response::PullRequest { task, pull_request } => {
            let merges = fill(keys, "<merge> merges it once GitHub allows it.");
            let (id, number) = (task.id, pull_request.number);
            let text = format!("Task {id} is in pull request #{number}. {merges}");
            return Bottom::Message(text);
        }
        Response::TaskDropped(ended) => (ended.task.as_ref(), Some(said_of_drop(ended, keys))),
        Response::TasksRequested { tasks } => {
            let ids: Vec<String> = tasks.iter().map(|it| it.task.id.to_string()).collect();
            let tasks = if ids.len() == 1 { "task" } else { "tasks" };
            return Bottom::done(format!("Created {tasks} {}.", ids.join(", ")));
        }
        Response::IssueOpened(opened) => {
            let number = opened.issue.number;
            return Bottom::done(match purpose.task() {
                Some(task) => format!("Opened issue #{number} from the note of task {task}."),
                None => format!("Opened issue #{number}."),
            });
        }
        other => return unexpected(other),
    };
    let id = task.id;
    let is_pushed = matches!(response, Response::TaskDecided { is_pushed, .. } if *is_pushed);
    let waits = task.state.is_pending();
    let for_what = what_it_waits_for(task);
    let why = why_it_waits(task, for_what);
    let text = match purpose {
        // They have an answer of their own.
        Purpose::Issue(_) | Purpose::Act(Action::RerunCi, _) => return unexpected(response),
        Purpose::New if waits => {
            format!("Created task {id} on {}. It waits {why}.", task.branch)
        }
        Purpose::New => {
            let but = but_short(&task.reason);
            format!("Created task {id} on {}.{but}", task.branch)
        }
        Purpose::Act(Action::Approve, _) if is_pushed => {
            format!("Approved task {id}. Nook pushes it to a pull request. Nothing is merged.")
        }
        Purpose::Act(Action::Approve, _) if goes_on => {
            let opens = fill(keys, "<pull_request> opens a pull request.");
            format!("Approved task {id}. {opens} Nothing is merged.")
        }
        Purpose::Act(Action::Approve, _) => {
            format!("Approved task {id}. Nothing is merged. Merging stays with you.")
        }
        Purpose::Act(Action::Reject, _) => {
            let next = fill(keys, "<resume> resumes it, <retry> retries it.");
            format!("Rejected task {id}. {next}")
        }
        Purpose::Act(Action::Stop, _) => return said_of_stop(task),
        Purpose::Act(Action::Change, _) if waits => {
            format!("Changed task {id}. It waits {why}.")
        }
        Purpose::Act(Action::Change, _) => format!("Changed task {id}. It starts now."),
        Purpose::Act(Action::Fix, _) if waits => {
            format!("Task {id} waits for {for_what} and is then fixed.")
        }
        Purpose::Act(Action::Fix, _) => format!("The agent fixes task {id}."),
        Purpose::Act(Action::Resume, _) if waits => {
            format!("Task {id} waits for {for_what} and then goes on.")
        }
        Purpose::Act(Action::Resume, _) => format!("The agent of task {id} goes on."),
        Purpose::Act(Action::Retry, _) if waits => {
            format!("Task {id} waits for {for_what} and then runs again.")
        }
        Purpose::Act(Action::Retry, _) => format!("Task {id} runs again."),
        Purpose::Act(Action::Prompt, _) => prompt_form::said(task),
        Purpose::Act(Action::NoResume, _) => no_resume::said(id, keys),
        Purpose::Act(Action::PullRequest, _) => format!("Pushed task {id}."),
        Purpose::Act(Action::Merge, _) if task.state == TaskState::Merged => {
            let shows = fill(keys, SHOWS_CLOSED);
            format!("Merged and closed task {id}. {shows}")
        }
        // GitHub did not say so yet, or the task has something that was not pushed.
        Purpose::Act(Action::Merge, _) => {
            format!("Merged the pull request of task {id}. The task is still open.")
        }
        Purpose::Act(Action::Close, _) if task.state == TaskState::Passed => {
            let next = fill(keys, "<fix> does it again, <drop> drops it.");
            format!("Closed the pull request of task {id}. {next}")
        }
        Purpose::Act(Action::Close, _) => format!("Closed the pull request of task {id}."),
        Purpose::Act(Action::Update | Action::Recheck, _) => {
            format!("The gates of task {id} run again.")
        }
        Purpose::Act(Action::Drop, _) => {
            let shows = || fill(keys, SHOWS_CLOSED);
            dropped.unwrap_or_else(|| format!("Dropped task {id}. {}", shows()))
        }
    };
    match purpose {
        // They say what comes next, or which commit has the changes.
        Purpose::Act(
            Action::Approve | Action::Reject | Action::Merge | Action::Close | Action::Drop,
            _,
        ) => Bottom::Message(text),
        _ => Bottom::done(text),
    }
}

#[cfg(test)]
mod tests;
