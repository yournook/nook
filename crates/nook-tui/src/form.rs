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
use nook_core::pull_request::{MergeMethod, MergePlan, Plan};
use nook_core::queue::Turn;
use nook_core::scheduler::{NewTask, Work};
use nook_core::status::TaskReport;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::worktree::{DropOutcome, Ended};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::Action;
use crate::app::{App, Bottom, Group, Link};
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::behind::Wants;
use crate::card::needs_you;
use crate::field::Field;
use crate::group_task::ForGroup;
use crate::issues::{Picker, Way};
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
pub(crate) struct ForPullRequest {
    /// What would be done, or what is missing for it, once GitHub has answered.
    pub(crate) plan: Preview<Plan>,
    pub(crate) draft: bool,
}

/// What only the dialog for a merge has.
#[derive(Debug, Default)]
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
                prompt_form::why_not(overview)
            } else if action == Action::NoResume {
                no_resume::why_not(id)
            } else if is_fix {
                format!("Nothing is wrong with task {id} that its agent could fix.")
            } else if action == Action::Update && !overview.may_need_update() {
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
        let gates = results.details.did_not_finish().into_iter();
        let lines: Vec<String> = gates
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
            (Then::Disk { form }, Ok(Got::Response(Response::Tasks { disk, .. }))) => {
                self.disk_answered(form, Ok(disk));
            }
            (Then::Disk { form }, Err(error)) => self.disk_answered(form, Err(error)),
            (Then::DiskOf { project, task }, got) => self.disk_of_answered(&project, task, got),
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
        let said = said(purpose, response, goes_on);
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
            Response::Task(task) | Response::TaskDecided { task, .. } => task,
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
        if self.has_dialog() || matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_)) {
            self.later = Some(what);
        } else {
            self.bottom = what;
        }
    }

    /// Says what waited, if no dialog and no field is open and nothing else is said.
    pub(crate) fn say_what_waited(&mut self) {
        if self.bottom == Bottom::Keys
            && !self.has_dialog()
            && let Some(later) = self.later.take()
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

/// Why the new `task` waits: for the same files as one that runs, or `for_what`.
fn why_it_waits(task: &TaskReport, for_what: &str) -> String {
    let hold = task.turn.as_deref().and_then(Turn::same_files_hold);
    hold.map_or_else(
        || format!("for {for_what}"),
        |hold| format!("because {hold}"),
    )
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

/// What is said after a task was dropped, also if its teardown did not succeed or files are left.
fn said_of_drop(ended: &Ended<DropOutcome>) -> String {
    let id = ended.task.id;
    let text = match &ended.outcome {
        DropOutcome::Cancelled => format!("Cancelled task {id}. v shows the closed tasks."),
        DropOutcome::WorktreeRemoved {
            saved: Some(commit),
        } => {
            let commit = commit.get(..12).unwrap_or(commit);
            format!("Dropped task {id}. Its uncommitted changes are in commit {commit}.")
        }
        _ => format!("Dropped task {id}. v shows the closed tasks."),
    };
    let problems = [&ended.teardown_failure, &ended.left].into_iter().flatten();
    problems.fold(text, |text, problem| {
        format!("{text} But {}.", one_line(problem))
    })
}

/// What is said about an answer that does not belong to what was asked.
fn unexpected(response: &Response) -> Bottom {
    let error = nook_client::unexpected(response.clone());
    Bottom::Wrong(one_line(&error.to_string()))
}

/// What is said after the daemon did something. `goes_on` is whether an approved task
/// can get a pull request.
fn said(purpose: Purpose, response: &Response, goes_on: bool) -> Bottom {
    let (task, dropped) = match response {
        Response::ChecksRunAgain(answer) => return rerun_ci::said(purpose, answer),
        Response::Task(task) | Response::TaskDecided { task, .. } => (task, None),
        Response::PullRequest { task, pull_request } => {
            return Bottom::Message(format!(
                "Task {} is in pull request #{}. m merges it once GitHub allows it.",
                task.id, pull_request.number
            ));
        }
        Response::TaskDropped(ended) => (ended.task.as_ref(), Some(said_of_drop(ended))),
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
            format!("Approved task {id}. p opens a pull request. Nothing is merged.")
        }
        Purpose::Act(Action::Approve, _) => {
            format!("Approved task {id}. Nothing is merged. Merging stays with you.")
        }
        Purpose::Act(Action::Reject, _) => {
            format!("Rejected task {id}. t resumes it, T retries it.")
        }
        // It ended by itself, or it is as before a conversation in which nothing happened.
        Purpose::Act(Action::Stop, _) if task.state != TaskState::Error => {
            return Bottom::Message(format!("Task {id} has ended, and is {}.", task.state));
        }
        Purpose::Act(Action::Stop, _) => format!("Stopped task {id}."),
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
        Purpose::Act(Action::NoResume, _) => no_resume::said(id),
        Purpose::Act(Action::PullRequest, _) => format!("Pushed task {id}."),
        Purpose::Act(Action::Merge, _) if task.state == TaskState::Merged => {
            format!("Merged and closed task {id}. v shows the closed tasks.")
        }
        // GitHub did not say so yet, or the task has something that was not pushed.
        Purpose::Act(Action::Merge, _) => {
            format!("Merged the pull request of task {id}. The task is still open.")
        }
        Purpose::Act(Action::Close, _) if task.state == TaskState::Passed => {
            format!("Closed the pull request of task {id}. f does it again, D drops it.")
        }
        Purpose::Act(Action::Close, _) => format!("Closed the pull request of task {id}."),
        Purpose::Act(Action::Update | Action::Recheck, _) => {
            format!("The gates of task {id} run again.")
        }
        Purpose::Act(Action::Drop, _) => {
            dropped.unwrap_or_else(|| format!("Dropped task {id}. v shows the closed tasks."))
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
mod tests {
    use std::time::Duration;

    use crate::asker::{Got, Then};
    use crate::ui::Does;
    use nook_core::event::Verdict;
    use nook_core::fix::FixPlan;
    use nook_core::protocol::{Request, Response};
    use nook_core::pull_request::{
        MergeMethod, MergePlan, Plan, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    };
    use nook_core::queue::Priority;
    use nook_core::scheduler::{NewTask, Work};
    use nook_core::status::TaskReport;
    use nook_core::task::{Task, TaskState};
    use nook_core::usage::LimitKind;
    use nook_core::worktree::{DropOutcome, Ended};
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
    use ratatui::layout::Rect;

    use crate::action::Action;
    use crate::app::Link;
    use crate::app::{App, Bottom};
    use crate::asker::{Answer, Ask};
    use crate::fixtures::answers::{self, Asked};
    use crate::fixtures::*;
    use crate::parts::control;
    use crate::reader::{Read, Results};
    use crate::theme::Scheme;
    use nook_core::event::{IssueOpened, NoteIssue};
    use nook_core::note_issue::IssueDraft;

    const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

    fn click_on(app: &mut App, area: Rect) {
        click(app, (area.x, area.y));
    }

    /// A task in each state that allows something, with task 1 in `state` chosen. Its
    /// agent left a note.
    fn board(state: TaskState, size: (u16, u16)) -> App {
        let mut app = app(
            Scheme::Plain,
            vec![
                Task {
                    note: Some("The mailer can hang".to_owned()),
                    ..task(1, state, "why", 1)
                },
                task(2, TaskState::NeedsReview, "why", 1),
                task(3, TaskState::NeedsReview, "why", 1),
            ],
        );
        render(&mut app, size.0, size.1);
        app.spaces.shown_mut().select(id(1));
        app.settle_details();
        app
    }

    /// What the daemon was asked to do, without reading the agents.
    fn requests(app: &mut App) -> Vec<(u64, super::Purpose, Request)> {
        let asks = app.asks.drain(..).map(answers::asked);
        asks.filter_map(|asked| match asked {
            (form, Asked::Do(_, purpose, request)) => Some((form, purpose, *request)),
            _ => None,
        })
        .collect()
    }

    #[track_caller]
    fn nothing_sent(app: &mut App) {
        assert_eq!(requests(app), Vec::new());
    }

    #[track_caller]
    fn only_request(app: &mut App) -> (u64, super::Purpose, Request) {
        let mut all = requests(app);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    fn give_agents(app: &mut App, names: &[&str]) {
        let Some((form, Asked::Agents)) = app.asks.pop().map(answers::asked) else {
            panic!("the agents were not asked for");
        };
        let agents = names.iter().map(|&name| name.to_owned()).collect();
        app.answered(answers::agents(form, Ok(agents)));
    }

    /// The daemon did what was asked, and the task is like `task` now. Nook pushes nothing.
    fn done(
        app: &mut App,
        (form, purpose, request): (u64, super::Purpose, Request),
        task: TaskReport,
    ) {
        let response = match request {
            Request::DecideTask { .. } => Response::TaskDecided {
                task,
                is_pushed: false,
            },
            _ => Response::Task(task),
        };
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Ok(Box::new(response)),
        ));
    }

    /// Answers what a pull request would be, and draws it.
    #[track_caller]
    fn give_plan(app: &mut App, plan: Result<Box<Plan>, &str>) -> String {
        let Some((form, Asked::PullRequest(_, task))) = app.asks.pop().map(answers::asked) else {
            panic!("the daemon was not asked");
        };
        assert_eq!(task, id(1));
        let plan = plan.map_err(str::to_owned);
        app.answered(answers::plan(form, plan));
        screen(app, (120, 34))
    }

    /// Answers what would be fixed, and draws it.
    #[track_caller]
    fn give_fix_plan(app: &mut App, plan: Result<FixPlan, &str>) -> String {
        let Some((form, Asked::Fix(_, task))) = app.asks.pop().map(answers::asked) else {
            panic!("the daemon was not asked");
        };
        assert_eq!(task, id(1));
        let plan = plan.map(Box::new).map_err(str::to_owned);
        app.answered(answers::fix_plan(form, plan));
        screen(app, (120, 34))
    }

    /// A task whose pull request is as GitHub says in `status`, with the dialog for a
    /// fix open, and what would be fixed.
    fn fixing(status: PullRequestStatus) -> (App, FixPlan) {
        let mut app = app(Scheme::Plain, vec![with_status(1, status, 60)]);
        render(&mut app, 120, 34);
        let plan = fix_plan(&app);
        type_keys(&mut app, "f");
        (app, plan)
    }

    fn closed() -> PullRequestStatus {
        in_state(github(), PullRequestState::Closed)
    }

    fn failed_and_in_conflict() -> PullRequestStatus {
        conflicting(
            with_check(github(), "test", PullRequestCheckOutcome::Failed),
            Some(&["src/mailer.rs"]),
        )
    }

    #[test]
    fn the_text_for_a_fix_cannot_be_changed_before_it_is_known() {
        let (mut app, _) = fixing(failed_and_in_conflict());
        type_keys(&mut app, "e");
        assert!(!app.form.as_ref().unwrap().fix.edits);

        give_fix_plan(&mut app, Err("no answer"));
        type_keys(&mut app, "e");
        assert!(!app.form.as_ref().unwrap().fix.edits);
    }

    #[test]
    fn enter_alone_accepts_a_fix_once_the_user_saw_what_is_wrong() {
        let (mut app, plan) = fixing(failed_and_in_conflict());
        assert!(screen(&mut app, (120, 34)).contains("Looking at what is wrong…"));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(answers::all(&app.asks)[..], [(_, Asked::Fix(..))]));

        let Some((form, Asked::Fix(..))) = app.asks.pop().map(answers::asked) else {
            panic!("the daemon was not asked");
        };
        app.answered(answers::fix_plan(form, Ok(Box::new(plan.clone()))));
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);

        let shown = screen(&mut app, (120, 34));
        for part in [
            "Fix PR #40?",
            "Conflict with main",
            "src/mailer.rs",
            "CI failed: test",
            "test login_locks_after_5_attempts ... FAILED",
            "Then all gates run.",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let Request::FixTask {
            task,
            faults,
            prompt,
            agent,
            ..
        } = only_request(&mut app).2
        else {
            panic!("another request");
        };
        assert_eq!((task, agent), (id(1), None));
        assert_eq!(faults, plan.faults());
        assert_eq!(prompt, plan.prompt);
    }

    #[test]
    fn the_prompt_of_a_fix_can_be_changed_before_it_is_sent() {
        let (mut app, plan) = fixing(failed_and_in_conflict());
        give_fix_plan(&mut app, Ok(plan.clone()));
        type_keys(&mut app, "e");
        give_agents(&mut app, &["claude", "codex"]);
        type_keys(&mut app, "Keep it short, i.e. tiny.");
        screen(&mut app, (120, 34));
        press(&mut app, KeyCode::Enter);

        let Request::FixTask { prompt, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!(prompt, format!("{}Keep it short, i.e. tiny.", plan.prompt));
    }

    #[test]
    fn a_fix_that_is_not_needed_any_more_says_why_and_starts_nothing() {
        let (mut app, plan) = fixing(failed_and_in_conflict());
        give_fix_plan(&mut app, Ok(plan));
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        let why = "there is nothing left to fix about task 1, so no agent was started";
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err(why.to_owned()),
        ));

        let shown = give_fix_plan(&mut app, Err(why));

        assert!(shown.contains("There is nothing left to fix"), "{shown}");
        // Another enter only looks again.
        press(&mut app, KeyCode::Enter);
        assert!(matches!(answers::all(&app.asks)[..], [(_, Asked::Fix(..))]));
    }

    #[test]
    fn something_else_that_went_wrong_meanwhile_keeps_the_text_of_the_user() {
        let (mut app, mut plan) = fixing(failed_and_in_conflict());
        give_fix_plan(&mut app, Ok(plan.clone()));
        type_keys(&mut app, "eMine");
        app.asks.clear();
        screen(&mut app, (120, 34));
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("something else is wrong".to_owned()),
        ));
        plan.faults.remove(0);
        let knew = plan.as_of;
        plan.prompt = "Another prompt".to_owned();
        plan.as_of += 1;

        let shown = give_fix_plan(&mut app, Ok(plan.clone()));

        assert!(shown.contains("Mine"), "{shown}");
        assert!(
            shown.contains("You wrote this before something else went wrong."),
            "{shown}"
        );
        // What came between the two plans is not in the text.
        press(&mut app, KeyCode::Enter);
        let Request::FixTask { as_of, faults, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!((as_of, faults), (knew, plan.faults()));
    }

    #[test]
    fn a_fix_that_the_user_leaves_as_it_is_goes_with_what_its_last_plan_knew() {
        let (mut app, mut plan) = fixing(failed_and_in_conflict());
        give_fix_plan(&mut app, Ok(plan.clone()));
        for reverts in [false, true] {
            if reverts {
                type_keys(&mut app, "ex");
            }
            screen(&mut app, (120, 34));
            press(&mut app, KeyCode::Enter);
            let (form, purpose, request) = only_request(&mut app);
            if !reverts {
                let sent = matches!(request, Request::FixTask { as_of, .. } if as_of == plan.as_of);
                assert!(sent, "{request:?}");
            }
            app.answered(answers::done(
                form,
                app.spaces.shown().project.clone(),
                purpose,
                Err("something else is wrong".to_owned()),
            ));
            plan.as_of += 1;
            plan.prompt += "More.\n";
            give_fix_plan(&mut app, Ok(plan.clone()));
        }

        // The text is again the one of the plan before.
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Enter);
        let Request::FixTask { as_of, prompt, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!((as_of, prompt), (plan.as_of, plan.prompt));
    }

    #[test]
    fn the_dialog_for_a_fix_leads_to_a_conversation_and_to_dropping_a_closed_one() {
        let (mut app, mut plan) = fixing(closed());
        plan.ignored_comments = 2;
        let shown = give_fix_plan(&mut app, Ok(plan));
        assert!(shown.contains("2 comments are left out"), "{shown}");
        assert!(
            shown.contains("PR #40 was closed. Do task 1 again?"),
            "{shown}"
        );
        assert!(shown.contains("needs a new pull request"), "{shown}");
        type_keys(&mut app, "D");
        press(&mut app, KeyCode::Enter);
        let request = only_request(&mut app).2;
        assert!(matches!(request, Request::DropTask { .. }), "{request:?}");

        // Only a closed pull request can be dropped from here.
        let (mut app, plan) = fixing(failed_and_in_conflict());
        give_fix_plan(&mut app, Ok(plan));
        type_keys(&mut app, "D");
        let is_fix = |app: &App| {
            let form = app.form.as_ref();
            form.is_some_and(|form| matches!(form.purpose, super::Purpose::Act(Action::Fix, _)))
        };
        assert!(is_fix(&app));
        type_keys(&mut app, "i");
        assert!(app.form.is_none());
        assert!(
            matches!(app.asks.last(), Some(Ask { then: Then::Started { task, .. }, .. }) if *task == id(1))
        );
    }

    #[test]
    fn a_task_that_never_ran_is_said_to_be_cancelled_and_not_dropped() {
        for (outcome, expected) in [
            (DropOutcome::Cancelled, "Cancelled task 1."),
            (
                DropOutcome::WorktreeRemoved { saved: None },
                "Dropped task 1.",
            ),
        ] {
            let ended = Ended {
                task: Box::new(task(1, TaskState::Dropped, "why", 1).into()),
                worktree: "/w".into(),
                outcome,
                teardown_failure: None,
                left: None,
            };
            let expected = format!("{expected} v shows the closed tasks.");
            assert_eq!(super::said_of_drop(&ended), expected);
        }
    }

    /// Answers what would be merged, and draws it.
    #[track_caller]
    fn give_merge_plan(app: &mut App, plan: Result<Box<MergePlan>, &str>) -> String {
        let Some((form, Asked::Merge(_, task))) = app.asks.pop().map(answers::asked) else {
            panic!("the daemon was not asked");
        };
        assert_eq!(task, id(1));
        let plan = plan.map_err(str::to_owned);
        app.answered(answers::merge_plan(form, plan));
        screen(app, (120, 34))
    }

    /// Task 1, whose pull request can be merged, after `keys`.
    fn ready_to_merge(keys: &str) -> App {
        let mut app = app(Scheme::Plain, vec![with_status(1, github(), 60)]);
        render(&mut app, 120, 34);
        type_keys(&mut app, keys);
        app
    }

    /// The method that the dialog asks for.
    #[track_caller]
    fn method_sent(app: &mut App) -> MergeMethod {
        let Request::MergePullRequest { method, .. } = only_request(app).2 else {
            panic!("another request");
        };
        method
    }

    #[test]
    fn a_merge_is_sent_as_it_was_shown_and_closes_the_details() {
        for (state, said) in [
            (
                TaskState::Merged,
                "Merged and closed task 1. v shows the closed tasks.",
            ),
            (
                TaskState::Passed,
                "Merged the pull request of task 1. The task is still open.",
            ),
        ] {
            let mut app = ready_to_merge("");
            let overview = with_status(1, github(), 60);
            open(&mut app, results(&overview), &named);
            type_keys(&mut app, "m");
            assert!(screen(&mut app, (120, 34)).contains("Asking GitHub…"));
            press(&mut app, KeyCode::Enter);
            let [(form, Asked::Merge(..))] = answers::all(&app.asks)[..] else {
                panic!("{:?}", app.asks);
            };
            app.asks.clear();
            let plan = Ok(merge_plan());
            app.answered(answers::merge_plan(form, plan));
            press(&mut app, KeyCode::Enter);
            nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");

            let shown = screen(&mut app, (120, 34));
            for part in [
                "Merge pull request #40?",
                "Use the new logger in the mailer",
                "into    main of yournook/app",
                "commit  c0de",
                "checks  ✓ 3 checks passed",
                "review  approved by mika",
                "how      squash ",
                "A merge cannot be undone.",
                "Nook then closes task 1.",
            ] {
                assert!(shown.contains(part), "{part}: {shown}");
            }
            press(&mut app, KeyCode::Enter);
            let sent = only_request(&mut app);
            let expected = Request::MergePullRequest {
                project: app.spaces.shown().project.clone(),
                task: id(1),
                target: merge_plan().target,
                method: MergeMethod::Squash,
            };
            assert_eq!(sent.2, expected);
            assert!(screen(&mut app, (120, 34)).contains("Merging…"));

            done(&mut app, sent, task(1, state, "PR #40", 1).into());
            assert!(app.form.is_none());
            assert_eq!(app.details.is_none(), state == TaskState::Merged);
            assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
        }
    }

    #[test]
    fn a_merge_cannot_be_confirmed_before_it_was_shown() {
        let mut app = ready_to_merge("m");
        let shown = screen(&mut app, (120, 34));
        assert!(
            shown.contains("Merge the pull request of task 1?"),
            "{shown}"
        );
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.form.as_ref().unwrap().error, None);

        let Some((form, Asked::Merge(..))) = app.asks.pop().map(answers::asked) else {
            panic!("the daemon was not asked");
        };
        let plan = Ok(merge_plan());
        app.answered(answers::merge_plan(form, plan));
        // There is no room for the dialog.
        render(&mut app, 10, 4);
        press(&mut app, KeyCode::Enter);
        nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");
    }

    #[test]
    fn the_list_of_keys_names_the_pull_request_that_is_merged_or_closed() {
        let shown = screen(&mut ready_to_merge(" "), (120, 34));
        assert!(shown.contains("merge PR #40"), "{shown}");
        assert!(shown.contains("close PR #40"), "{shown}");
    }

    #[test]
    fn the_arrows_and_a_click_choose_how_it_is_merged() {
        use MergeMethod::{Merge, Rebase, Squash};
        for (keys, method) in [
            (&[KeyCode::Right][..], Merge),
            (&[KeyCode::Right, KeyCode::Right], Rebase),
            (&[KeyCode::Right, KeyCode::Right, KeyCode::Right], Squash),
            (&[KeyCode::Left], Rebase),
        ] {
            let mut app = ready_to_merge("m");
            let shown = give_merge_plan(&mut app, Ok(merge_plan()));
            assert!(shown.contains("how     "), "{shown}");
            assert!(shown.contains("← → another way"), "{shown}");
            for &key in keys {
                press(&mut app, key);
            }
            press(&mut app, KeyCode::Enter);
            assert_eq!(method_sent(&mut app), method, "{keys:?}");
        }

        let mut app = ready_to_merge("m");
        give_merge_plan(&mut app, Ok(merge_plan()));
        let area = app.hits.place(&Does::Method(Rebase)).unwrap();
        let (x, y) = (area.x + 1, area.y);
        click(&mut app, (x, y));
        press(&mut app, KeyCode::Enter);
        assert_eq!(method_sent(&mut app), Rebase);
    }

    #[test]
    fn the_only_way_to_merge_is_named_and_there_is_nothing_to_choose() {
        let mut app = ready_to_merge("m");
        let only = MergePlan {
            methods: vec![MergeMethod::Rebase],
            ..*merge_plan()
        };
        let shown = give_merge_plan(&mut app, Ok(Box::new(only)));
        assert!(shown.contains("how     rebase"), "{shown}");
        assert!(!shown.contains("squash"), "{shown}");
        assert!(!shown.contains("another way"), "{shown}");
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Enter);
        assert_eq!(method_sent(&mut app), MergeMethod::Rebase);
    }

    #[test]
    fn a_merge_that_is_refused_says_why_and_asks_github_again() {
        let mut app = ready_to_merge("m");
        give_merge_plan(&mut app, Ok(merge_plan()));
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("pull request #40 was not merged: a review is missing".to_owned()),
        ));

        // The way that the user chose stays.
        let shown = give_merge_plan(&mut app, Ok(merge_plan()));
        assert!(shown.contains("a review is missing"), "{shown}");
        press(&mut app, KeyCode::Enter);
        let (form, purpose, request) = only_request(&mut app);
        assert!(
            matches!(
                request,
                Request::MergePullRequest {
                    method: MergeMethod::Merge,
                    ..
                }
            ),
            "{request:?}"
        );

        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("it was not merged".to_owned()),
        ));
        let why = "pull request #40 cannot be merged now: its checks still run";
        let shown = give_merge_plan(&mut app, Err(why));
        for part in ["its checks still run", "Nothing was merged.", "try again"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        assert!(matches!(
            answers::all(&app.asks)[..],
            [(_, Asked::Merge(..))]
        ));
        nothing_sent(&mut app);
    }

    /// The request to close the pull request of task 1.
    fn close_with(app: &App, reason: Option<&str>) -> Request {
        Request::ClosePullRequest {
            project: app.spaces.shown().project.clone(),
            task: id(1),
            number: 40,
            reason: reason.map(str::to_owned),
        }
    }

    #[test]
    fn a_cancelled_merge_or_close_sends_nothing() {
        for keys in ["m", "XToo big"] {
            let mut app = ready_to_merge(keys);
            if keys == "m" {
                let shown = give_merge_plan(&mut app, Ok(merge_plan()));
                assert!(shown.contains("esc cancel"), "{shown}");
            }
            press(&mut app, KeyCode::Esc);
            assert!(app.form.is_none(), "{keys}");
            press(&mut app, KeyCode::Enter);
            nothing_sent(&mut app);
        }
    }

    #[test]
    fn the_reason_of_a_close_is_optional_and_a_command_can_bring_it() {
        for (typed, reason) in [("X", None), ("X  ", None), ("X Too big ", Some("Too big"))] {
            let mut app = ready_to_merge(typed);
            press(&mut app, KeyCode::Enter);
            assert_eq!(only_request(&mut app).2, close_with(&app, reason));
        }

        let mut app = ready_to_merge(":close-pr Too big");
        press(&mut app, KeyCode::Enter);
        assert_eq!(only_request(&mut app).2, close_with(&app, Some("Too big")));

        let mut app = ready_to_merge(":close-pr");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        assert!(screen(&mut app, (120, 34)).contains("Close pull request #40"));

        // Closing alone could mean the details.
        let mut app = ready_to_merge(":close");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.bottom, Bottom::Wrong("Not a command: close".to_owned()));
    }

    /// The button of the details whose key is `m`, if there is one.
    fn merge_button(app: &App) -> Option<Rect> {
        app.hits.button(KeyCode::Char('m'))
    }

    #[test]
    fn a_click_on_the_button_asks_before_it_merges() {
        for size in [(120, 34), (80, 24)] {
            let mut app = ready_to_merge("");
            open(&mut app, results(&with_status(1, github(), 60)), &named);
            screen(&mut app, size);
            let area = merge_button(&app).unwrap();
            click_on(&mut app, area);
            let shown = give_merge_plan(&mut app, Ok(merge_plan()));
            assert!(shown.contains("Merge pull request #40?"), "{shown}");
            nothing_sent(&mut app);
            press(&mut app, KeyCode::Enter);
            assert_eq!(method_sent(&mut app), MergeMethod::Squash);
        }
    }

    #[test]
    fn the_details_say_whether_the_pull_request_can_be_merged_and_the_button_why_not() {
        use PullRequestCheckOutcome::{Failed, Running};
        let running = with_check(github(), "lint", Running);
        for (status, state, why) in [
            (running, "PR #40 ▸ checks run", "its checks still run"),
            (
                with_check(github(), "test", Failed),
                "PR #40 CI failed: test",
                "CI failed: test",
            ),
            (
                conflicting(github(), None),
                "PR #40 conflicts with main",
                "conflicts with main",
            ),
        ] {
            for size in [(120, 34), (80, 24)] {
                for clicks in [true, false] {
                    let overview = with_status(1, status.clone(), 60);
                    let mut app = app(Scheme::Plain, vec![overview.clone()]);
                    render(&mut app, 120, 34);
                    open(&mut app, results(&overview), &named);
                    let shown = screen(&mut app, size);
                    assert!(shown.contains(state), "{shown}");
                    let names = if size.0 == 120 {
                        ["m Merge, not yet", "i Talk to the agent", "D drop"]
                    } else {
                        ["i talk", "m no merge   X close PR", "D drop"]
                    };
                    for name in names {
                        assert!(shown.contains(name), "{name}: {shown}");
                    }

                    if clicks {
                        let area = merge_button(&app).unwrap();
                        click_on(&mut app, area);
                    } else {
                        press(&mut app, KeyCode::Char('m'));
                    }
                    assert!(app.form.is_none());
                    assert!(app.asks.is_empty(), "{:?}", app.asks);
                    let said = format!("Pull request #40 cannot be merged now: {why}");
                    assert_eq!(app.bottom, Bottom::Wrong(said));
                }
            }
        }

        let mut ready = ready_to_merge("");
        open(&mut ready, results(&with_status(1, github(), 60)), &named);
        let shown = screen(&mut ready, (120, 34));
        assert!(shown.contains("PR #40 ✓ ready to merge"), "{shown}");
        assert!(shown.contains("m Merge "), "{shown}");
        assert!(!shown.contains("not yet"), "{shown}");

        // Without an open one, there is nothing to say about a merge.
        for overview in [
            task(1, TaskState::Passed, "why", 1),
            with_status(1, closed(), 1),
        ] {
            let mut app = app(Scheme::Plain, vec![overview.clone()]);
            render(&mut app, 120, 34);
            open(&mut app, results(&overview), &named);
            screen(&mut app, (120, 34));
            assert_eq!(merge_button(&app), None);
        }
    }

    #[test]
    fn a_pull_request_with_other_commits_is_not_merged_and_the_key_and_the_button_say_where() {
        let said = "Pull request #40 has commits that no gate checked, \
                    so merge it at https://github.com/yournook/app/pull/40";
        for (size, name) in [((120, 34), "m Merge, not here"), ((80, 24), "m no merge")] {
            for clicks in [true, false] {
                let overview = with_status(1, other_commits(), 60);
                let mut app = app(Scheme::Plain, vec![overview.clone()]);
                render(&mut app, 120, 34);
                open(&mut app, results(&overview), &named);
                let shown = screen(&mut app, size);
                assert!(shown.contains(name), "{shown}");

                if clicks {
                    let area = merge_button(&app).unwrap();
                    click_on(&mut app, area);
                } else {
                    press(&mut app, KeyCode::Char('m'));
                }

                assert!(app.form.is_none());
                assert!(app.asks.is_empty(), "{:?}", app.asks);
                nothing_sent(&mut app);
                assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
                // The reason has room in every size, and the whole page in a wide one.
                let shown = screen(&mut app, size);
                let seen = if size.0 == 120 { said } else { &said[..65] };
                assert!(shown.contains(seen), "{shown}");
            }
        }
    }

    #[test]
    fn a_pull_request_is_closed_without_a_question_and_the_task_stays() {
        let mut app = ready_to_merge("");
        open(&mut app, results(&with_status(1, github(), 60)), &named);
        type_keys(&mut app, "X");
        let shown = screen(&mut app, (120, 34));
        for part in [
            "Close pull request #40 ",
            "It is closed on GitHub and not merged.",
            "Why, if you want a comment there that says so",
            "enter close it",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        nothing_sent(&mut app);
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        assert_eq!(sent.2, close_with(&app, None));
        assert!(screen(&mut app, (120, 34)).contains("Closing…"));

        done(&mut app, sent, task(1, TaskState::Passed, "why", 1).into());
        assert!(app.details.is_some());
        let said = "Closed the pull request of task 1. f does it again, D drops it.";
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));

        // One that failed goes on with its own problem.
        type_keys(&mut app, "X");
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        done(&mut app, sent, task(1, TaskState::Failed, "why", 1).into());
        let said = "Closed the pull request of task 1.";
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
    }

    #[test]
    fn the_board_stays_at_the_task_whose_pull_request_was_ended() {
        for key in ["m", "X"] {
            let waits = task(2, TaskState::NeedsReview, "why", 1);
            let mut app = app(Scheme::Plain, vec![with_status(1, github(), 60), waits]);
            render(&mut app, 120, 34);
            app.spaces.shown_mut().select(id(1));
            app.settle_details();
            type_keys(&mut app, key);
            if key == "m" {
                give_merge_plan(&mut app, Ok(merge_plan()));
            }
            press(&mut app, KeyCode::Enter);
            let sent = only_request(&mut app);
            done(&mut app, sent, task(1, TaskState::Passed, "why", 1).into());
            assert_eq!(app.chosen(), Some(id(1)), "{key}");
        }
    }

    #[test]
    fn the_keys_say_why_there_is_nothing_to_merge_or_to_close() {
        let running = with_check(github(), "lint", PullRequestCheckOutcome::Running);
        let none = task(1, TaskState::Passed, "why", 1);
        for (overview, key, said) in [
            (
                with_status(1, running, 1),
                "m",
                "Pull request #40 cannot be merged now: its checks still run",
            ),
            (none.clone(), "m", "Task 1 has no open pull request"),
            (none, "X", "Task 1 has no open pull request"),
            (
                with_status(1, closed(), 1),
                "X",
                "Task 1 has no open pull request",
            ),
        ] {
            let mut app = app(Scheme::Plain, vec![overview]);
            render(&mut app, 120, 34);
            type_keys(&mut app, key);
            assert!(app.form.is_none());
            assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
        }
    }

    #[test]
    fn a_refusal_after_the_dialog_was_closed_is_about_the_pull_request() {
        let mut app = ready_to_merge("X");
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        press(&mut app, KeyCode::Esc);
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("no answer".to_owned()),
        ));
        let said = "The pull request of task 1 was not closed: no answer";
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    }

    #[test]
    fn a_pull_request_is_sent_as_it_was_shown_with_the_title_and_draft_of_the_user() {
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        assert!(screen(&mut app, (120, 34)).contains("Asking GitHub…"));
        press(&mut app, KeyCode::Enter);
        assert!(matches!(
            answers::all(&app.asks)[..],
            [(_, Asked::PullRequest(..))]
        ));

        let Some((form, Asked::PullRequest(..))) = app.asks.pop().map(answers::asked) else {
            panic!("the daemon was not asked");
        };
        app.answered(answers::plan(form, Ok(plan(1, None))));
        press(&mut app, KeyCode::Enter);
        nothing_sent_yet(&mut app, "GitHub has just answered. Look at it first.");
        screen(&mut app, (120, 34));

        type_keys(&mut app, " 2");
        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, " ");
        assert!(screen(&mut app, (120, 34)).contains("[x] Open it as a draft"));
        press(&mut app, KeyCode::Enter);

        let expected = Request::OpenPullRequest {
            project: app.spaces.shown().project.clone(),
            task: id(1),
            target: plan(1, None).target,
            title: "Use the new logger in the mailer 2".to_owned(),
            draft: true,
        };
        let sent = only_request(&mut app);
        assert_eq!(sent.2, expected);
        assert!(screen(&mut app, (120, 34)).contains("Pushing…"));

        let (form, purpose, _) = sent;
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Ok(Box::new(Response::PullRequest {
                task: Box::new(task(1, TaskState::Passed, "why", 1).into()),
                pull_request: Box::new(pull_request(1)),
            })),
        ));
        assert!(app.form.is_none());
        let said = "Task 1 is in pull request #40. m merges it once GitHub allows it.";
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
    }

    #[test]
    fn the_keys_stay_in_their_row_when_a_refused_pull_request_is_planned_again() {
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        give_plan(&mut app, Ok(plan(1, None)));
        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, " ");
        press(&mut app, KeyCode::Enter);
        answers::refuse_last(&mut app, "no answer");

        let shown = give_plan(&mut app, Ok(plan(1, None)));
        assert!(shown.contains("[x] Open it as a draft"), "{shown}");
        type_keys(&mut app, " ");
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("[ ] Open it as a draft"), "{shown}");
    }

    #[track_caller]
    fn nothing_sent_yet(app: &mut App, why: &str) {
        let error = app.form.as_ref().unwrap().error.as_deref();
        assert_eq!(error, Some(why));
        assert!(
            !app.asks
                .iter()
                .any(|ask| matches!(answers::of(ask), (_, Asked::Do(..))))
        );
    }

    #[test]
    fn the_text_of_a_pull_request_is_shown_to_its_end_also_if_it_is_one_long_line() {
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        let mut long = plan(1, None);
        long.body = format!("The start{}the end\n", " and more".repeat(7000));
        let shown = give_plan(&mut app, Ok(long));
        assert!(shown.contains("The start"), "{shown}");

        app.form.as_mut().unwrap().scroll = usize::MAX;
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("the end"), "{shown}");
    }

    #[test]
    fn a_pull_request_needs_a_title() {
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        give_plan(&mut app, Ok(plan(1, None)));
        app.event(Event::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )));
        press(&mut app, KeyCode::Enter);
        nothing_sent_yet(&mut app, "The title is empty.");
    }

    #[test]
    fn what_a_pull_request_lacks_is_shown_and_enter_asks_again() {
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        let shown = give_plan(&mut app, Err("the repository has no remote"));
        assert!(shown.contains("The repository has no remote"), "{shown}");
        assert!(shown.contains("try again"), "{shown}");

        press(&mut app, KeyCode::Enter);
        let shown = give_plan(&mut app, Ok(plan(1, None)));
        assert!(shown.contains("push and open"), "{shown}");
        nothing_sent(&mut app);
    }

    #[test]
    fn after_a_failure_the_text_of_the_user_stays_and_github_is_asked_again() {
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        give_plan(&mut app, Ok(plan(1, None)));
        type_keys(&mut app, "!");
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("nothing was forced".to_owned()),
        ));

        let shown = give_plan(&mut app, Ok(plan(1, None)));
        assert!(shown.contains("nothing was forced"), "{shown}");
        assert!(shown.contains("in the mailer!"), "{shown}");
    }

    #[test]
    fn a_push_to_an_open_pull_request_has_no_field() {
        let mut behind = plan(1, Some(40));
        behind.from_base = 1;
        let mut app = board(TaskState::Passed, (120, 34));
        type_keys(&mut app, "p");
        let shown = give_plan(&mut app, Ok(behind));

        assert!(shown.contains("Push task 1 to pull request #40?"));
        assert!(shown.contains("1 of them are not from the task"), "{shown}");
        assert!(!shown.contains("draft"), "{shown}");
        press(&mut app, KeyCode::Enter);
        let Request::OpenPullRequest { target, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!(target.pull_request, Some(40));
    }

    #[test]
    fn without_anything_to_push_the_key_says_why() {
        let passed = || task(1, TaskState::Passed, "why", 1);
        let unchanged = Task {
            commit: None,
            ..passed()
        };
        let pushed = Task {
            pull_request: Some(pull_request(1)),
            ..passed()
        };
        for (overview, says) in [
            (unchanged, "Task 1 changed nothing"),
            (
                pushed,
                "Pull request #40 already has every commit of task 1",
            ),
        ] {
            let mut app = app(Scheme::Plain, vec![overview]);
            assert!(!screen(&mut app, (120, 34)).contains("p pull request"));
            type_keys(&mut app, "p");
            assert!(app.form.is_none());
            let Bottom::Wrong(said) = &app.bottom else {
                panic!("nothing is said");
            };
            assert!(said.starts_with(says), "{said}");
        }
    }

    #[test]
    fn an_approved_task_with_changes_stays_chosen_for_its_pull_request() {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, "a");
        screen(&mut app, (120, 34));
        give_results(
            &mut app,
            results(&task(1, TaskState::NeedsReview, "why", 1)),
        );
        screen(&mut app, (120, 34));
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        let passed = task(1, TaskState::Passed, "approved by the user", 1);
        done(&mut app, sent, passed.clone().into());

        let said = "Approved task 1. p opens a pull request. Nothing is merged.";
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
        put(&mut app, passed);
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
        type_keys(&mut app, "p");
        give_plan(&mut app, Ok(plan(1, None)));
    }

    #[test]
    fn a_decision_names_the_run_that_was_shown() {
        let decided_run = |app: &mut App| {
            press(app, KeyCode::Enter);
            let (form, purpose, request) = only_request(app);
            match request {
                Request::DecideTask { run, .. } => (form, purpose, run),
                other => panic!("{other:?}"),
            }
        };
        let after = |runs| Task {
            runs,
            ..task(1, TaskState::NeedsReview, "why", 1)
        };
        let results_of = |runs| {
            let mut results = results(&after(runs));
            results.details.runs = runs;
            results
        };

        let mut app = app(Scheme::Plain, vec![after(1)]);
        render(&mut app, 120, 34);
        type_keys(&mut app, "a");
        give_results(&mut app, results_of(1));
        render(&mut app, 120, 34);
        assert_eq!(decided_run(&mut app).2, Some(1));
        press(&mut app, KeyCode::Esc);

        type_keys(&mut app, "rToo slow");
        // Another client had the gates run again.
        put(&mut app, after(2));
        let (form, purpose, run) = decided_run(&mut app);
        assert_eq!(run, Some(1));
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("task 1 ran again since you looked at it".to_owned()),
        ));
        // The user knows that now.
        assert_eq!(decided_run(&mut app).2, Some(2));
    }

    #[test]
    fn after_an_approval_the_message_asks_for_no_key_if_nook_pushes_the_task() {
        let task = task(1, TaskState::Passed, "approved by the user", 1);
        let approve = super::Purpose::Act(Action::Approve, id(1));
        for (is_pushed, says) in [
            (true, "Nook pushes it to a pull request."),
            (false, "p opens a pull request."),
        ] {
            let task = task.clone();
            let decided = Response::TaskDecided {
                task: task.into(),
                is_pushed,
            };
            let said = format!("Approved task 1. {says} Nothing is merged.");
            assert_eq!(super::said(approve, &decided, true), Bottom::Message(said));
        }
    }

    /// The task with a note, with its details open at `size`.
    fn noting(size: (u16, u16)) -> (App, Results) {
        let (overview, results) = with_a_note();
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, size.0, size.1);
        open(&mut app, results.clone(), &named);
        (app, results)
    }

    fn issue_61() -> NoteIssue {
        NoteIssue {
            number: 61,
            url: "https://github.com/yournook/app/issues/61".to_owned(),
        }
    }

    /// What the user wrote into the dialog for an issue: more in the title and the text.
    fn write_more(app: &mut App) {
        type_keys(app, " now");
        press(app, KeyCode::Tab);
        type_keys(app, "Mine.");
    }

    #[test]
    fn an_issue_goes_out_as_the_dialog_shows_it_with_the_title_of_the_user() {
        for size in SIZES {
            let (mut app, results) = noting(size);
            type_keys(&mut app, "I");
            assert!(screen(&mut app, size).contains("Drafting the issue from the note…"));
            let asked = answers::all(&app.asks)
                .into_iter()
                .find_map(|ask| match ask {
                    (_, Asked::Issue(_, task, run)) => Some((task, run)),
                    _ => None,
                });
            assert_eq!(asked, Some((id(11), Some(1))));
            let draft = note_draft(&results);
            give_draft(&mut app, Ok(draft.clone()));
            press(&mut app, KeyCode::Enter);
            let why = "The issue has just been drafted. Look at it first.";
            nothing_sent_yet(&mut app, why);

            let shown = screen(&mut app, size);
            for part in [
                "Open an issue from the note of task 11?",
                "in        yournook/app",
                "Anyone who can read yournook/app can read it.",
                "If the server closes the connection",
                "From a note that the agent of Nook task 11",
                "enter open issue",
            ] {
                assert!(shown.contains(part), "{size:?} {part}: {shown}");
            }
            let mut lines = shown.lines();
            let title = lines.find(|line| line.contains("title "));
            assert!(
                title.is_some_and(|line| line.contains("A retry can hang in the mailer")),
                "{shown}"
            );

            // The title is the first field, and the user writes another one.
            app.event(Event::Key(KeyEvent::new(
                KeyCode::Char('u'),
                KeyModifiers::CONTROL,
            )));
            type_keys(&mut app, "  Mailer retry hangs ");
            press(&mut app, KeyCode::Tab);
            type_keys(&mut app, "Also in 2.1.");
            let shown = screen(&mut app, size);
            assert!(shown.contains("Mailer retry hangs"), "{shown}");
            press(&mut app, KeyCode::Enter);

            let sent = only_request(&mut app);
            let expected = Request::OpenIssue {
                project: app.spaces.shown().project.clone(),
                task: id(11),
                confirmed: IssueDraft {
                    title: "Mailer retry hangs".to_owned(),
                    body: format!("{}Also in 2.1.", draft.body),
                    ..draft.clone()
                },
            };
            assert_eq!(sent.2, expected);
            assert!(screen(&mut app, size).contains("Opening the issue…"));

            let (form, purpose, _) = sent;
            let opened = IssueOpened {
                run: 1,
                issue: issue_61(),
            };
            app.answered(answers::done(
                form,
                app.spaces.shown().project.clone(),
                purpose,
                Ok(Box::new(Response::IssueOpened(opened))),
            ));
            assert!(app.form.is_none());
            let said = "Opened issue #61 from the note of task 11.";
            assert_eq!(app.bottom, Bottom::done(said));

            // Once the details know of it, it is beside the note, and not opened twice.
            let mut results = results.clone();
            results.details.agent_runs[0].issue = Some(issue_61());
            give_results(&mut app, results);
            let shown = screen(&mut app, size);
            assert!(shown.contains("issue #61"), "{shown}");
            type_keys(&mut app, "I");
            assert!(app.form.is_none());
            let twice = "Issue #61 was opened from this note already.";
            assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));
        }
    }

    #[test]
    fn what_stops_github_is_shown_in_the_dialog_and_what_the_user_wrote_stays() {
        let not_opened = "no issue was opened in yournook/app: ";
        for why in [
            "the GitHub CLI `gh` was not found; install it from https://cli.github.com and run \
             `gh auth login`",
            "you are not logged in to GitHub; run `gh auth login`",
            "GitHub did not answer as expected: Issues are disabled for this repo (HTTP 410)",
        ] {
            let (mut app, results) = noting((120, 34));
            type_keys(&mut app, "I");
            let draft = note_draft(&results);
            give_draft(&mut app, Ok(draft.clone()));
            screen(&mut app, (120, 34));
            write_more(&mut app);
            press(&mut app, KeyCode::Enter);
            let (form, purpose, _) = only_request(&mut app);
            let error = format!("{not_opened}{why}");
            app.answered(answers::done(
                form,
                app.spaces.shown().project.clone(),
                purpose,
                Err(error.clone()),
            ));

            // Nook drafts again, because the note may have an issue by now.
            give_draft(&mut app, Ok(draft.clone()));
            let shown = screen(&mut app, (120, 34));
            assert_eq!(app.form.as_ref().unwrap().error, Some(error), "{shown}");
            for part in [not_opened, "A retry can hang in the mailer now", "Mine."] {
                assert!(shown.contains(part), "{why}, {part}: {shown}");
            }
            press(&mut app, KeyCode::Enter);
            let Request::OpenIssue { confirmed, .. } = only_request(&mut app).2 else {
                panic!("another request");
            };
            assert_eq!(confirmed.title, "A retry can hang in the mailer now");
            assert_eq!(confirmed.body, format!("{}Mine.", draft.body));
        }
    }

    #[test]
    fn a_note_that_cannot_be_drafted_says_why_and_enter_drafts_again() {
        let (mut app, results) = noting((80, 24));
        type_keys(&mut app, "I");
        give_draft(&mut app, Err("the repository has no remote on GitHub"));
        let shown = screen(&mut app, (80, 24));
        for part in [
            "The repository has no remote on GitHub",
            "Nothing was sent to GitHub.",
            "enter try again",
        ] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(answers::all(&app.asks)[..], [(_, Asked::Issue(..))]),
            "{:?}",
            app.asks
        );
        give_draft(&mut app, Ok(note_draft(&results)));
        assert!(screen(&mut app, (80, 24)).contains("enter open issue"));
    }

    #[test]
    fn a_path_in_the_home_folder_is_pointed_out_and_can_still_be_sent() {
        let (mut app, results) = noting((80, 24));
        app.home = Some("/Users/mika".into());
        type_keys(&mut app, "I");
        give_draft(&mut app, Ok(note_draft(&results)));
        let warning = "! It names a path in your home folder: /Users/mika/app/log.txt.";
        assert!(!screen(&mut app, (80, 24)).contains("! It names a path"));

        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, "See /Users/mika/app/log.txt");
        let shown = screen(&mut app, (80, 24));
        assert!(shown.contains(warning), "{shown}");
        press(&mut app, KeyCode::Enter);
        let request = only_request(&mut app).2;
        assert!(matches!(request, Request::OpenIssue { .. }), "{request:?}");
    }

    #[test]
    fn the_key_for_an_issue_says_why_a_task_has_no_note_to_open_one_from() {
        let overview = task(1, TaskState::NeedsReview, "why", 1);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        give_results(&mut app, results(&overview));
        type_keys(&mut app, "I");
        assert!(app.form.is_none());
        let why = "The agent of task 1 left no note.";
        assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
        nothing_sent(&mut app);
    }

    /// The task with a note, whose agent ran twice. Issue #61 was opened from the note
    /// of the first run, and the note of the second one has none. Its details are open.
    fn noting_twice() -> App {
        let (overview, mut results) = with_a_note();
        let mut first = results.details.agent_runs[0].clone();
        first.note = Some(crate::fixtures::note("The old note"));
        first.issue = Some(issue_61());
        results.details.agent_runs[0].run = 2;
        results.details.signals[0].subject = Some(nook_core::event::Subject::Note { run: 2 });
        results.details.agent_runs.insert(0, first);
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        open(&mut app, results, &named);
        app
    }

    #[test]
    fn the_key_for_an_issue_is_about_the_note_that_is_chosen_or_else_any_without_one() {
        // The note of the first run is below the one of the second.
        let mut app = noting_twice();
        type_keys(&mut app, "j");
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("note of the agent  run 1"), "{shown}");
        type_keys(&mut app, "I");
        assert!(app.form.is_none(), "{shown}");
        let twice = "Issue #61 was opened from this note already.";
        assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));

        // Below the notes is the gate, which is no note, so the one without an issue is.
        let mut app = noting_twice();
        type_keys(&mut app, "jj");
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("log of test"), "{shown}");
        type_keys(&mut app, "I");
        let any_note = |ask: &Ask| matches!(answers::of(ask), (_, Asked::Issue(_, _, None)));
        assert!(app.asks.iter().any(any_note), "{:?}", app.asks);
        let shown = screen(&mut app, (120, 34));
        assert!(
            shown.contains("Drafting the issue from the note…"),
            "{shown}"
        );
    }

    #[test]
    fn the_key_for_an_issue_on_the_board_does_not_count_a_run_without_a_note() {
        let (overview, mut results) = with_a_note();
        results.details.agent_runs[0].issue = Some(issue_61());
        let mut again = results.details.agent_runs[0].clone();
        (again.run, again.note, again.issue) = (2, None, None);
        results.details.agent_runs.push(again);
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        give_results(&mut app, results);
        type_keys(&mut app, "I");
        assert!(app.form.is_none());
        let twice = "Issue #61 was opened from this note already.";
        assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));
    }

    /// Where a line with `what` is on the screen.
    fn row_of(shown: &str, what: &str) -> u16 {
        let at = shown.lines().position(|line| line.contains(what));
        let at = at.unwrap_or_else(|| panic!("no {what:?} on:\n{shown}"));
        u16::try_from(at).unwrap()
    }

    #[test]
    fn the_dialog_for_an_issue_has_no_fields_until_the_draft_is_there() {
        for draft in [None, Some("the repository has no remote on GitHub")] {
            let (mut app, _) = noting((120, 34));
            type_keys(&mut app, "I");
            if let Some(why) = draft {
                give_draft(&mut app, Err(why));
            }
            let says = match draft {
                None => "Drafting the issue from the note…",
                Some(_) => "Nothing was sent to GitHub.",
            };
            let shown = screen(&mut app, (120, 34));
            assert!(
                !shown.lines().any(|line| line.contains("│ title ")),
                "{shown}"
            );
            // Below what it says are only the row for an error and the buttons.
            let buttons = row_of(&shown, "esc cancel");
            assert_eq!(buttons - row_of(&shown, says), 3, "{shown}");
        }
    }

    #[test]
    fn enter_does_nothing_while_the_issue_is_drafted() {
        let (mut app, _) = noting((120, 34));
        type_keys(&mut app, "I");
        screen(&mut app, (120, 34));
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.form.as_ref().unwrap().error, None);
        let shown = screen(&mut app, (120, 34));
        assert!(
            shown.contains("Drafting the issue from the note…"),
            "{shown}"
        );
        assert!(
            matches!(answers::all(&app.asks)[..], [(_, Asked::Issue(..))]),
            "{:?}",
            app.asks
        );
    }

    #[test]
    fn a_draft_that_could_not_be_drawn_is_not_sent() {
        let (mut app, results) = noting((120, 34));
        type_keys(&mut app, "I");
        give_draft(&mut app, Ok(note_draft(&results)));
        render(&mut app, 12, 5);
        press(&mut app, KeyCode::Enter);
        nothing_sent_yet(
            &mut app,
            "The issue has just been drafted. Look at it first.",
        );
    }

    #[test]
    fn the_cursor_is_in_the_field_of_an_issue_that_has_the_keys() {
        let (mut app, results) = noting((120, 34));
        type_keys(&mut app, "I");
        give_draft(&mut app, Ok(note_draft(&results)));
        let cursor = |app: &mut App| {
            let mut terminal = crate::fixtures::render_at(app, crate::fixtures::now(), (120, 34));
            let at = terminal.get_cursor_position().unwrap();
            (at, text(terminal.backend().buffer()))
        };
        let (at, shown) = cursor(&mut app);
        assert_eq!(at.y, row_of(&shown, "│ title "), "{shown}");

        press(&mut app, KeyCode::Tab);
        let (at, shown) = cursor(&mut app);
        let text = app.hits.place(&Does::Row(super::Row::Text)).unwrap();
        assert!(text.contains(at), "{at:?} {text:?} {shown}");
    }

    #[test]
    fn a_draft_that_comes_again_leaves_the_keys_in_the_text() {
        let (mut app, results) = noting((120, 34));
        type_keys(&mut app, "I");
        let draft = note_draft(&results);
        give_draft(&mut app, Ok(draft.clone()));
        screen(&mut app, (120, 34));
        write_more(&mut app);
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("GitHub did not answer".to_owned()),
        ));
        give_draft(&mut app, Ok(draft.clone()));
        screen(&mut app, (120, 34));
        type_keys(&mut app, " More.");
        press(&mut app, KeyCode::Enter);
        let Request::OpenIssue { confirmed, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!(confirmed.title, "A retry can hang in the mailer now");
        assert_eq!(confirmed.body, format!("{}Mine. More.", draft.body));
    }

    #[test]
    fn the_text_of_an_issue_has_as_many_rows_as_it_needs() {
        // After 69 columns, the cursor is in a row of its own.
        let (x68, x69) = ("x".repeat(68), "x".repeat(69));
        let words = format!("{} yy zz", "x".repeat(67));
        let wide = [
            ("a\nb", 2),
            ("a\nb\n", 3),
            (&x68, 1),
            (&x69, 2),
            (&words, 2),
        ];
        let wide = wide.map(|(body, rows)| (body, rows, SIZES));
        // A dialog on a narrow screen has fewer columns: 49 of 60.
        let (x48, x49) = ("x".repeat(48), "x".repeat(49));
        let narrow = [(&x48, 1), (&x49, 2)];
        let narrow = narrow.map(|(body, rows)| (body.as_str(), rows, [(60, 24); 2]));
        for (body, rows, sizes) in wide.into_iter().chain(narrow) {
            for size in sizes {
                let (mut app, results) = noting(size);
                type_keys(&mut app, "I");
                let draft = IssueDraft {
                    body: body.to_owned(),
                    ..note_draft(&results)
                };
                give_draft(&mut app, Ok(draft));
                let shown = screen(&mut app, size);
                let text = app.hits.place(&Does::Row(super::Row::Text)).unwrap();
                assert_eq!(text.height, rows, "{body:?} {size:?}: {shown}");
                assert!(shown.contains(&body[body.len() - 1..]), "{shown}");
            }
        }
    }

    #[test]
    fn the_dialog_for_an_issue_keeps_its_frame_in_every_language() {
        for (language, line) in LANGUAGES {
            for size in SIZES {
                let (mut app, results) = noting(size);
                type_keys(&mut app, "I");
                let draft = IssueDraft {
                    title: line.repeat(4),
                    body: format!("{}\n\n{line}\n", line.repeat(9)),
                    ..note_draft(&results)
                };
                give_draft(&mut app, Ok(draft));
                let buffer = render(&mut app, size.0, size.1);
                let (frame, _) = app.hits.window();
                let right = frame.right() - 1;
                let edge = buffer[(right, frame.y + 1)].symbol().to_owned();
                assert_ne!(edge, " ");
                for y in frame.y + 1..frame.bottom() - 1 {
                    let symbol = buffer[(right, y)].symbol();
                    assert_eq!(
                        symbol,
                        edge,
                        "{language} {size:?} row {y}: {}",
                        text(&buffer)
                    );
                }
            }
        }
    }

    /// The key of each dialog, with a state that allows it.
    const DIALOGS: [(char, TaskState); 11] = [
        ('n', TaskState::Passed),
        ('a', TaskState::NeedsReview),
        ('r', TaskState::NeedsReview),
        ('s', TaskState::Running),
        ('f', TaskState::Failed),
        ('t', TaskState::Failed),
        ('T', TaskState::Failed),
        ('c', TaskState::Failed),
        ('p', TaskState::Passed),
        ('D', TaskState::Passed),
        ('I', TaskState::NeedsReview),
    ];

    #[test]
    fn a_cancelled_dialog_sends_nothing() {
        for size in SIZES {
            for (key, state) in DIALOGS {
                for way_out in ["esc", "the button", "the cross", "outside"] {
                    let mut app = board(state, size);
                    let before = screen(&mut app, size);
                    type_keys(&mut app, &key.to_string());
                    let shown = screen(&mut app, size);
                    assert!(shown.contains("esc cancel"), "{key}: {shown}");

                    let (frame, cross) = app.hits.window();
                    match way_out {
                        "esc" => press(&mut app, KeyCode::Esc),
                        "the button" => {
                            let button = app.hits.button(KeyCode::Esc);
                            click_on(&mut app, button.unwrap());
                        }
                        "the cross" => click_on(&mut app, cross),
                        _ => click(&mut app, (frame.x - 1, frame.y)),
                    }

                    assert!(app.form.is_none(), "{key} {way_out}");
                    nothing_sent(&mut app);
                    app.pointer = None;
                    assert_eq!(screen(&mut app, size), before, "{key} {way_out}");
                }
            }
        }
    }

    #[test]
    fn a_click_outside_does_not_close_a_dialog_with_text_and_escape_does() {
        for (keys, row) in [
            ("r", 0),
            ("n", 0),
            ("n\t\t\t", 3),
            ("n\t\t\t\t", 4),
            ("a", 0),
        ] {
            let mut app = board(TaskState::NeedsReview, (120, 34));
            for key in keys.chars() {
                let code = if key == '\t' {
                    KeyCode::Tab
                } else {
                    KeyCode::Char(key)
                };
                press(&mut app, code);
            }
            type_keys(&mut app, "keep me");
            render(&mut app, 120, 34);

            click(&mut app, (0, 0));

            let shown = screen(&mut app, (120, 34));
            assert!(shown.contains("keep me"), "{keys:?} {row}: {shown}");
            assert!(
                shown.contains("Still open, to keep what you wrote."),
                "{shown}"
            );
            press(&mut app, KeyCode::Esc);
            assert!(app.form.is_none());
            nothing_sent(&mut app);
        }
    }

    #[test]
    fn the_key_for_the_other_tab_does_nothing_in_a_dialog_without_tabs() {
        for key in ["r", "a", "D"] {
            let mut app = board(TaskState::NeedsReview, (120, 34));
            type_keys(&mut app, key);
            type_keys(&mut app, "keep me");
            let before = screen(&mut app, (120, 34));
            assert!(before.contains("keep me"), "{key}: {before}");

            app.event(Event::Key(control('t')));

            assert_eq!(screen(&mut app, (120, 34)), before, "{key}");
            assert!(
                !app.asks
                    .iter()
                    .any(|ask| matches!(answers::of(ask), (_, Asked::Issues)))
            );
        }
    }

    #[test]
    fn an_approval_from_the_list_waits_until_the_reasons_were_shown() {
        let size = (80, 24);
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, size.0, size.1);
        assert_eq!(app.wanted(), None, "the list has no box");

        press(&mut app, KeyCode::Char('a'));
        assert_eq!(app.wanted().unwrap().task, overview.id);
        press(&mut app, KeyCode::Enter);
        let shown = screen(&mut app, size);
        assert!(
            shown.contains("The reasons are still being read."),
            "{shown}"
        );
        nothing_sent(&mut app);

        give_results(&mut app, results);
        let shown = screen(&mut app, size);
        for line in [
            "Approve task 18 with all 4 reasons?",
            "● protected file changed  tests/login.rs",
            "● high risk",
            "● gate not passed         lint",
            "● no gate                 The task has no gate",
            "You have not looked at 4 of 4 (●).",
            "Nothing is merged.",
        ] {
            assert!(shown.contains(line), "{line}: {shown}");
        }

        type_keys(&mut app, " The tests were wrong ");
        press(&mut app, KeyCode::Enter);
        let (_, _, request) = only_request(&mut app);
        let expected = Request::DecideTask {
            project: "app".parse().unwrap(),
            task: overview.id,
            run: Some(1),
            verdict: Verdict::Approved {
                reason: Some("The tests were wrong".to_owned()),
            },
        };
        assert_eq!(request, expected);
    }

    #[test]
    fn reasons_that_are_out_of_date_or_could_not_be_read_are_not_approved() {
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        give_results(&mut app, results);
        press(&mut app, KeyCode::Char('a'));

        // Something happened to the task, and its results were not read again.
        put(&mut app, overview.clone());
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        assert!(screen(&mut app, (120, 34)).contains("still being read"));

        let revision = app.wanted().unwrap().revision;
        app.read(crate::reader::Read::Results {
            project: app.spaces.shown().project.clone(),
            task: overview.id,
            revision,
            results: Err("the daemon does not run".to_owned()),
        });
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        let shown = screen(&mut app, (120, 34));
        assert!(
            shown.contains("could not be read: the daemon does not run"),
            "{shown}"
        );
    }

    #[test]
    fn the_signals_that_were_looked_at_are_marked_in_the_approval() {
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        open(&mut app, results, &named);

        press(&mut app, KeyCode::Char('a'));

        let shown = screen(&mut app, (120, 34));
        assert!(
            shown.contains("○ protected file changed  tests/login.rs"),
            "{shown}"
        );
        assert!(
            shown.contains("You have not looked at 3 of 4 (●)."),
            "{shown}"
        );
    }

    #[test]
    fn every_reason_can_be_reached_when_there_are_more_than_rows() {
        let (overview, mut results) = several_signals();
        let one = results.details.signals[3].clone();
        results.details.signals = (0..30)
            .map(|number| nook_core::event::Signal {
                detail: format!("reason {number}."),
                ..one.clone()
            })
            .collect();
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 80, 24);
        press(&mut app, KeyCode::Char('a'));
        give_results(&mut app, results);

        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..30 {
            let shown = screen(&mut app, (80, 24));
            assert!(shown.contains("enter approve"), "{shown}");
            assert!(shown.contains("You have not looked at 30 of 30"), "{shown}");
            seen.extend((0..30).filter(|number| shown.contains(&format!("reason {number}."))));
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(seen.len(), 30);
        // It stops at the end, so one step back shows another first one.
        let last = screen(&mut app, (80, 24));
        press(&mut app, KeyCode::Up);
        assert_ne!(screen(&mut app, (80, 24)), last);
    }

    #[test]
    fn a_new_task_gets_the_pasted_prompt_unchanged_and_the_other_rows() {
        let mut app = board(TaskState::Passed, (120, 34));
        let prompt = "  Fix the login\n\n- keep the limit\n\tand the test\n";

        press(&mut app, KeyCode::Char('n'));
        give_agents(&mut app, &["claude", "codex"]);
        app.event(Event::Paste(prompt.to_owned()));
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, "fix/login");
        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, "src/** docs/*.md");
        press(&mut app, KeyCode::Enter);

        let asked = only_request(&mut app);
        let expected = Request::Run(NewTask {
            project: "app".parse().unwrap(),
            branch: Some("fix/login".to_owned()),
            agent: Some("codex".to_owned()),
            scope: vec!["src/**".parse().unwrap(), "docs/*.md".parse().unwrap()],
            work: Work::Prompt(prompt.to_owned()),
            issue: None,
            title: None,
            after: Vec::new(),
            priority: Priority::Normal,
        });
        assert_eq!(asked.2, expected);

        // It is chosen on the board as soon as it is known.
        let created = task(4, TaskState::Queued, "waits for a slot", 0);
        done(&mut app, asked, created.clone().into());
        assert!(app.form.is_none());
        put(&mut app, created);
        assert_eq!(app.spaces.shown().selected, Some(id(4)));
        assert_eq!(
            app.bottom,
            Bottom::done("Created task 4 on nook/4. It waits for a slot.")
        );
    }

    #[test]
    fn a_new_task_says_which_task_with_the_same_files_it_waits_for() {
        let mut app = board(TaskState::Passed, SIZES[0]);
        press(&mut app, KeyCode::Char('n'));
        type_keys(&mut app, "do it");
        press(&mut app, KeyCode::Enter);
        let asked = only_request(&mut app);
        done(&mut app, asked, crate::fixtures::same_files(4, 2).into());
        let says = "Created task 4 on nook/4. It waits because task 2 runs and may change the \
                    same files.";
        assert_eq!(app.bottom, Bottom::done(says));
    }

    #[test]
    fn a_changed_task_says_what_holds_it_back_now() {
        let said = |task: Task| {
            let purpose = super::Purpose::Act(Action::Change, id(4));
            super::said(purpose, &Response::Task(task.into()), false)
        };
        let lacked = |state, reason| task(4, state, reason, 0);
        for (task, waits) in [
            (
                crate::fixtures::same_files(4, 2),
                "because task 2 runs and may change the same files",
            ),
            (
                lacked(TaskState::Queued, "waiting for memory"),
                "for memory",
            ),
            // The daemon says so when there is enough memory again.
            (
                lacked(TaskState::Queued, "waiting for its turn"),
                "for a slot",
            ),
        ] {
            let says = format!("Changed task 4. It waits {waits}.");
            assert_eq!(said(task), Bottom::done(says));
        }
    }

    #[test]
    fn a_new_conversation_on_a_full_disk_says_so() {
        let reason = "a conversation needs no slot, although the disk of / has 1 GB free";
        let created = task(4, TaskState::Preparing, reason, 0);
        let said = super::said(super::Purpose::New, &Response::Task(created.into()), false);
        let says = "Created task 4 on nook/4. But the disk of / has 1 GB free.";
        assert_eq!(said, Bottom::done(says));
    }

    #[test]
    fn a_long_prompt_is_shown_between_words_and_sent_without_the_breaks() {
        for size in SIZES {
            let mut app = board(TaskState::Passed, size);
            press(&mut app, KeyCode::Char('n'));
            give_agents(&mut app, &["claude"]);
            type_keys(&mut app, LONG_PROMPT);
            let shown = screen(&mut app, size);
            for row in [
                "│  Show a warning on the billing page when the trial of a customer ends  ",
                "│  in 3 days. Link to docs/billing.md from it.  ",
            ] {
                assert!(shown.contains(row), "{row}: {shown}");
            }
            press(&mut app, KeyCode::Enter);
            let Request::Run(NewTask {
                work: Work::Prompt(prompt),
                ..
            }) = only_request(&mut app).2
            else {
                panic!("no task was started");
            };
            assert_eq!(prompt, LONG_PROMPT);
        }
    }

    #[test]
    fn a_new_task_can_begin_a_conversation_and_then_needs_no_prompt() {
        for by_mouse in [false, true] {
            let mut app = board(TaskState::Passed, (120, 34));
            press(&mut app, KeyCode::Char('n'));
            give_agents(&mut app, &["claude"]);
            if by_mouse {
                render(&mut app, 120, 34);
                let row = app.hits.place(&Does::Row(super::Row::Talk)).unwrap();
                click_on(&mut app, row);
            } else {
                for _ in 0..2 {
                    press(&mut app, KeyCode::Tab);
                }
                press(&mut app, KeyCode::Char(' '));
            }
            assert!(screen(&mut app, (120, 34)).contains("[x] Talk with the agent"));
            press(&mut app, KeyCode::Enter);

            let asked = only_request(&mut app);
            let expected = Request::Run(NewTask {
                project: "app".parse().unwrap(),
                branch: None,
                agent: Some("claude".to_owned()),
                scope: Vec::new(),
                work: Work::Conversation(None),
                issue: None,
                title: None,
                after: Vec::new(),
                priority: Priority::Normal,
            });
            assert_eq!(asked.2, expected);

            // The conversation opens as soon as the task is known.
            let mut created = task(4, TaskState::Queued, "waits for a slot", 0);
            created.interactive = true;
            done(&mut app, asked, created.clone().into());
            assert!(app.talk.is_none());
            put(&mut app, created);
            assert_eq!(app.talk.as_ref().map(|talk| talk.task), Some(id(4)));
        }
    }

    #[test]
    fn a_click_chooses_an_agent_and_a_row() {
        let mut app = board(TaskState::Passed, (120, 34));
        press(&mut app, KeyCode::Char('n'));
        give_agents(&mut app, &["claude", "codex"]);
        type_keys(&mut app, "Fix it");
        render(&mut app, 120, 34);
        let agent = app.hits.place(&Does::Agent("codex".to_owned())).unwrap();
        let branch = app.hits.place(&Does::Row(super::Row::Branch)).unwrap();

        click_on(&mut app, agent);
        click(&mut app, (branch.x + 10, branch.y));
        type_keys(&mut app, "b");
        press(&mut app, KeyCode::Enter);

        let Request::Run(NewTask { agent, branch, .. }) = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!(
            (agent.as_deref(), branch.as_deref()),
            (Some("codex"), Some("b"))
        );
    }

    #[test]
    fn what_the_user_has_to_fill_in_is_asked_for_before_anything_is_sent() {
        for (keys, says) in [
            ("n", "The prompt is empty."),
            ("r", "Say why, so that the next attempt can do better."),
        ] {
            let mut app = board(TaskState::NeedsReview, (120, 34));
            type_keys(&mut app, keys);
            type_keys(&mut app, " ");
            press(&mut app, KeyCode::Enter);
            nothing_sent(&mut app);
            assert!(screen(&mut app, (120, 34)).contains(says), "{keys}");
        }
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, "nFix it");
        for _ in 0..4 {
            press(&mut app, KeyCode::Tab);
        }
        type_keys(&mut app, "/src");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("must be relative to the root"), "{shown}");
    }

    #[test]
    fn a_retry_sends_only_what_the_user_adds_and_keeps_the_agent() {
        let overview = task(1, TaskState::Failed, "test: exit code 1", 1);
        let retry = |keys: &str| {
            let mut app = app(Scheme::Plain, vec![overview.clone()]);
            render(&mut app, 120, 34);
            let mut results = results(&overview);
            results.details.agent = Some("codex".to_owned());
            give_results(&mut app, results);
            type_keys(&mut app, "T");
            give_agents(&mut app, &["claude", "codex"]);
            app.asks.clear();
            type_keys(&mut app, keys);
            press(&mut app, KeyCode::Enter);
            match only_request(&mut app).2 {
                Request::RetryTask { prompt, agent, .. } => (prompt, agent),
                other => panic!("{other:?}"),
            }
        };

        let codex = Some("codex".to_owned());
        for nothing in ["", " "] {
            assert_eq!(retry(nothing), (None, codex.clone()));
        }
        assert_eq!(retry("Go on"), (Some("Go on".to_owned()), codex));
    }

    /// The details of [`did_not_finish`] after `keys`.
    fn more_time_after(keys: &str) -> App {
        let (overview, results) = did_not_finish();
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        open(&mut app, results, &named);
        type_keys(&mut app, keys);
        render(&mut app, 120, 34);
        app
    }

    fn more_time_of(app: &mut App) -> Vec<(String, u64)> {
        match only_request(app).2 {
            Request::RecheckTask { more_time, .. } => more_time
                .into_iter()
                .map(|gate| (gate.name, gate.timeout.as_secs()))
                .collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_gate_that_did_not_finish_gets_twice_its_limit_or_the_one_that_the_user_writes() {
        let mut app = more_time_after("c");
        let form = app.form.as_ref().unwrap();
        assert!(form.more_time);
        assert_eq!(form.text.text(), "mutants 90m");
        let shown = screen(&mut app, (120, 34));
        for line in [
            "Give task 21 more time?",
            "mutants did not finish in 45m.",
            "An empty field runs every gate again instead.",
        ] {
            assert!(shown.contains(line), "{line}: {shown}");
        }
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 90 * 60)]);

        let mut app = more_time_after("c");
        for _ in 0.."90m".len() {
            press(&mut app, KeyCode::Backspace);
        }
        type_keys(&mut app, "2h");
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 2 * 3600)]);
    }

    #[test]
    fn a_recheck_waits_until_it_is_known_which_gates_did_not_finish() {
        for size in SIZES {
            let (overview, results) = did_not_finish();
            let mut app = app(Scheme::Plain, vec![overview]);
            render(&mut app, size.0, size.1);
            type_keys(&mut app, "c");
            let shown = screen(&mut app, size);
            assert!(shown.contains("Reading which gates"), "{shown}");
            press(&mut app, KeyCode::Enter);
            nothing_sent(&mut app);

            give_results(&mut app, results);
            press(&mut app, KeyCode::Enter);
            nothing_sent(&mut app);
            let shown = screen(&mut app, size);
            assert!(shown.contains("mutants 90m"), "{shown}");

            press(&mut app, KeyCode::Enter);
            assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 90 * 60)]);
        }
    }

    #[test]
    fn a_recheck_says_if_it_cannot_be_known_which_gates_did_not_finish() {
        let mut app = app(Scheme::Plain, vec![did_not_finish().0]);
        render(&mut app, 80, 24);
        type_keys(&mut app, "c");
        let wanted = app.wanted().unwrap();
        app.read(Read::Results {
            project: wanted.project,
            task: wanted.task,
            revision: wanted.revision,
            results: Err("no space left".to_owned()),
        });
        let shown = screen(&mut app, (80, 24));
        assert!(shown.contains("no space left"), "{shown}");
        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), []);
    }

    #[test]
    fn an_empty_field_rechecks_every_gate_and_a_wrong_limit_is_refused() {
        let mut app = more_time_after("c");
        for _ in 0.."mutants 90m".len() {
            press(&mut app, KeyCode::Backspace);
        }
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), []);

        for (typed, error) in [
            ("soon", "Invalid duration \"soon\""),
            ("90m more", "Write a gate and its limit in each line"),
        ] {
            let mut app = more_time_after("c");
            for _ in 0.."90m".len() {
                press(&mut app, KeyCode::Backspace);
            }
            type_keys(&mut app, typed);
            app.asks.clear();
            press(&mut app, KeyCode::Enter);
            let form = app.form.as_ref().unwrap();
            let shown = form.error.as_deref().unwrap_or_default();
            assert!(shown.starts_with(error), "{shown}");
            nothing_sent(&mut app);
        }
    }

    #[test]
    fn the_question_of_an_approval_says_which_gate_did_not_finish() {
        let (overview, mut results) = did_not_finish();
        let overview = Task {
            state: TaskState::NeedsReview,
            reason: "why".to_owned(),
            ..overview
        };
        for check in &mut results.details.checks {
            check.result.on_fail = nook_core::config::OnFail::Review;
        }
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        open(&mut app, results, &named);

        type_keys(&mut app, "a");

        let shown = screen(&mut app, (120, 34));
        for line in [
            "mutants did not finish in 45m.",
            "It was not checked to its end. c gives it more time.",
        ] {
            assert!(shown.contains(line), "{line}: {shown}");
        }
    }

    #[test]
    fn a_task_whose_gates_finished_is_checked_again_without_a_question_about_time() {
        let mut app = board(TaskState::Failed, (120, 34));
        give_results(&mut app, results(&task(1, TaskState::Failed, "why", 1)));
        type_keys(&mut app, "c");
        render(&mut app, 120, 34);
        let form = app.form.as_ref().unwrap();
        assert!(!form.more_time);
        assert_eq!(form.rows(), []);
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), []);
    }

    #[test]
    fn only_the_question_of_a_recheck_offers_the_gates_that_did_not_finish() {
        let mut app = more_time_after("D");
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("Drop task 21?"), "{shown}");
        assert!(!shown.contains("mutants 90m"), "{shown}");
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::DropTask { note, .. } => assert_eq!(note, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_refusal_is_shown_in_the_dialog_and_nothing_else_happens() {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, "rToo slow");
        press(&mut app, KeyCode::Enter);
        // A second enter and more text do not count while the daemon is asked.
        press(&mut app, KeyCode::Enter);
        type_keys(&mut app, "x");
        let (form, purpose, _) = only_request(&mut app);

        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("task 1 is passed".to_owned()),
        ));

        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("task 1 is passed"), "{shown}");
        assert!(shown.contains(" Too slow "), "{shown}");
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
        nothing_sent(&mut app);
    }

    #[test]
    fn what_the_user_can_do_next_stays_and_what_is_only_confirmed_goes_away() {
        let answer = |purpose, state| {
            let response = Response::Task(task(1, state, "why", 1).into());
            super::said(purpose, &response, false)
        };
        let act = |action| super::Purpose::Act(action, id(1));
        let ended = TaskState::Error;
        for (purpose, state, said) in [
            (super::Purpose::New, ended, "Created task 1 on nook/1."),
            (act(Action::Stop), ended, "Stopped task 1."),
            (act(Action::Fix), ended, "The agent fixes task 1."),
            (act(Action::Resume), ended, "The agent of task 1 goes on."),
            (act(Action::Retry), ended, "Task 1 runs again."),
            (act(Action::PullRequest), ended, "Pushed task 1."),
            (
                act(Action::Recheck),
                ended,
                "The gates of task 1 run again.",
            ),
        ] {
            assert_eq!(answer(purpose, state), Bottom::done(said));
        }
        for (action, said) in [
            (
                Action::Approve,
                "Approved task 1. Nothing is merged. Merging stays with you.",
            ),
            (
                Action::Reject,
                "Rejected task 1. t resumes it, T retries it.",
            ),
            (Action::Drop, "Dropped task 1. v shows the closed tasks."),
        ] {
            let stays = Bottom::Message(said.to_owned());
            assert_eq!(answer(act(action), ended), stays);
        }
        // Such as after a conversation in which nothing happened.
        let as_before = Bottom::Message("Task 1 has ended, and is failed.".to_owned());
        assert_eq!(answer(act(Action::Stop), TaskState::Failed), as_before);
    }

    #[test]
    fn a_run_that_does_not_start_yet_says_what_it_waits_for() {
        let (disk, memory) = ("waiting for space on the disk", "waiting for memory");
        for (state, reason, what) in [
            (TaskState::Queued, "why", "a slot"),
            (TaskState::Queued, disk, "space on the disk"),
            (TaskState::Queued, memory, "memory"),
            (TaskState::Waiting, memory, "other tasks"),
        ] {
            let response = Response::Task(task(1, state, reason, 1).into());
            for (action, then) in [
                (Action::Fix, "is then fixed"),
                (Action::Resume, "then goes on"),
                (Action::Retry, "then runs again"),
            ] {
                let purpose = super::Purpose::Act(action, id(1));
                assert_eq!(
                    super::said(purpose, &response, false),
                    Bottom::done(format!("Task 1 waits for {what} and {then}."))
                );
            }
        }

        // Nothing starts it but the user.
        let conflicted = crate::fixtures::conflicted(1).into();
        assert_eq!(
            crate::prompt_form::said(&conflicted),
            "Changed what task 1 is asked. It still waits for you to solve a conflict."
        );
    }

    #[test]
    fn an_answer_after_the_dialog_was_closed_is_still_said() {
        for result in [Ok(()), Err("it has ended".to_owned())] {
            let mut app = board(TaskState::Running, (120, 34));
            press(&mut app, KeyCode::Char('s'));
            press(&mut app, KeyCode::Enter);
            let (form, purpose, _) = only_request(&mut app);
            press(&mut app, KeyCode::Esc);
            type_keys(&mut app, "/abc");

            let stopped = task(1, TaskState::Error, "stopped", 0);
            let result = result.map(|()| Box::new(Response::Task(stopped.into())));
            let expected = match &result {
                Ok(_) => Bottom::done("Stopped task 1."),
                Err(_) => Bottom::Wrong("Task 1 was not stopped: it has ended".to_owned()),
            };
            app.answered(answers::done(
                form,
                app.spaces.shown().project.clone(),
                purpose,
                result,
            ));

            assert!(matches!(app.bottom, Bottom::Find(_)), "the field stays");
            press(&mut app, KeyCode::Esc);
            assert_eq!(app.bottom, expected);
        }
    }

    /// Decides about the chosen task and gives the answer before or after the event.
    fn decide(app: &mut App, keys: &str, now: &Task, event_first: bool) {
        type_keys(app, keys);
        press(app, KeyCode::Enter);
        let asked = only_request(app);
        if event_first {
            put(app, now.clone());
        }
        done(app, asked, now.clone().into());
        if !event_first {
            put(app, now.clone());
        }
    }

    #[test]
    fn after_an_action_the_board_goes_to_the_next_task_and_the_details_stay() {
        for event_first in [true, false] {
            // Task 3 is the first and 1 the last of those that need the user.
            let mut app = board(TaskState::NeedsReview, (120, 34));
            let checking = task(3, TaskState::Verifying, "checks", 0);
            app.spaces.shown_mut().select(id(3));
            app.settle_details();
            type_keys(&mut app, "c");
            give_results(
                &mut app,
                results(&task(3, TaskState::NeedsReview, "why", 1)),
            );
            render(&mut app, 120, 34);
            decide(&mut app, "", &checking, event_first);
            assert_eq!(app.spaces.shown().selected, Some(id(2)), "{event_first}");
            assert_eq!(app.bottom, Bottom::done("The gates of task 3 run again."));

            // A rejected task still needs the user.
            let mut rejected = task(2, TaskState::Failed, "no", 0);
            rejected.previous_state = Some(TaskState::NeedsReview);
            decide(&mut app, "rno", &rejected, event_first);
            assert_eq!(app.spaces.shown().selected, Some(id(2)), "{event_first}");

            press(&mut app, KeyCode::Enter);
            let queued = Task {
                previous_state: Some(TaskState::Failed),
                ..task(2, TaskState::Queued, "waits", 0)
            };
            decide(&mut app, "T", &queued, event_first);
            assert_eq!(app.details.as_ref().unwrap().task, id(2));
            assert!(screen(&mut app, (120, 34)).contains("· queued"));
        }
    }

    #[test]
    fn a_command_does_the_same_as_the_key() {
        for (key, state) in DIALOGS {
            let name = match key {
                'n' => "new",
                'I' => "issue",
                key => Action::of_key(key, None).unwrap().name(),
            };
            let mut by_key = board(state, (120, 34));
            press(&mut by_key, KeyCode::Char(key));
            let mut by_command = board(state, (120, 34));
            type_keys(&mut by_command, &format!(":{name}"));
            press(&mut by_command, KeyCode::Enter);

            let shown = screen(&mut by_command, (120, 34));
            assert_eq!(shown, screen(&mut by_key, (120, 34)), "{name}");
            assert!(by_command.form.is_some(), "{name}");
        }
    }

    #[test]
    fn a_command_can_bring_its_text() {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, ":reject　Too slow");
        press(&mut app, KeyCode::Enter);
        let Request::DecideTask { verdict, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        let reason = "Too slow".to_owned();
        assert_eq!(verdict, Verdict::Rejected { reason });

        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, ":new Fix it");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        assert!(screen(&mut app, (120, 34)).contains("Fix it"));

        // Not the number of another task.
        let mut app = board(TaskState::Running, (120, 34));
        type_keys(&mut app, ":stop 3");
        press(&mut app, KeyCode::Enter);
        assert!(app.form.is_none());
        assert!(matches!(app.bottom, Bottom::Wrong(_)));
    }

    #[test]
    fn text_that_came_with_a_command_is_kept_after_a_click_outside() {
        for command in [":new", ":approve", ":resume", ":retry"] {
            let state = if command == ":retry" {
                TaskState::Failed
            } else {
                TaskState::NeedsReview
            };
            let mut app = board(state, (120, 34));
            type_keys(&mut app, &format!("{command} keep me"));
            press(&mut app, KeyCode::Enter);
            render(&mut app, 120, 34);
            click(&mut app, (0, 0));
            assert!(screen(&mut app, (120, 34)).contains("keep me"), "{command}");
        }
        // Also while the daemon is asked, because it can refuse.
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, ":reject keep me");
        press(&mut app, KeyCode::Enter);
        render(&mut app, 120, 34);
        click(&mut app, (0, 0));
        assert!(screen(&mut app, (120, 34)).contains("keep me"));
    }

    #[test]
    fn a_command_is_not_about_a_task_that_was_chosen_while_it_was_typed() {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, ":reject Too slow");
        put(&mut app, task(1, TaskState::Cleaned, "gone", 0));
        assert_ne!(app.spaces.shown().selected, Some(id(1)));
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        assert!(matches!(app.bottom, Bottom::Wrong(_)));

        for name in ["talk", "issue"] {
            let mut app = board(TaskState::NeedsReview, (120, 34));
            type_keys(&mut app, &format!(":{name}"));
            put(&mut app, task(1, TaskState::Cleaned, "gone", 0));
            press(&mut app, KeyCode::Enter);
            assert!(app.form.is_none() && app.talk.is_none(), "{name}");
            assert!(app.asks.is_empty(), "{name}: {:?}", app.asks);
            let why =
                format!("Another task was chosen meanwhile. Nothing happened. Type :{name} again.");
            assert_eq!(app.bottom, Bottom::Wrong(why));
        }
    }

    #[test]
    fn the_command_for_an_issue_takes_no_text() {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, ":issue now");
        press(&mut app, KeyCode::Enter);
        assert!(app.form.is_none());
        assert_eq!(
            app.bottom,
            Bottom::Wrong("Not a command: issue now".to_owned())
        );
    }

    #[test]
    fn an_approval_is_not_confirmed_before_the_reasons_were_drawn() {
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        give_results(&mut app, results.clone());
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);

        // The same after they were read again for another event.
        render(&mut app, 120, 34);
        put(&mut app, overview);
        app.settle_details();
        give_results(&mut app, results);
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        render(&mut app, 120, 34);
        press(&mut app, KeyCode::Enter);
        only_request(&mut app);
    }

    #[test]
    fn details_do_not_take_over_reasons_that_could_not_be_read_again() {
        let (overview, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        give_results(&mut app, results);
        put(&mut app, overview.clone());
        app.settle_details();
        let revision = app.wanted().unwrap().revision;
        app.read(crate::reader::Read::Results {
            project: app.spaces.shown().project.clone(),
            task: overview.id,
            revision,
            results: Err("the daemon does not run".to_owned()),
        });

        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('a'));
        render(&mut app, 120, 34);
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
    }

    #[test]
    fn a_retry_of_a_task_without_a_prompt_needs_none() {
        for previous_state in [None, Some(TaskState::NeedsReview)] {
            let mut overview = task(1, TaskState::Failed, "no", 1);
            overview.prompt = None;
            overview.previous_state = previous_state;
            let mut app = app(Scheme::Plain, vec![overview]);
            render(&mut app, 120, 34);
            type_keys(&mut app, "T");
            press(&mut app, KeyCode::Enter);
            let request = only_request(&mut app).2;
            assert!(matches!(request, Request::RetryTask { prompt: None, .. }));
        }
    }

    #[test]
    fn a_retry_after_a_rejection_adds_the_reason() {
        let mut overview = task(1, TaskState::Failed, "too slow", 1);
        overview.previous_state = Some(TaskState::NeedsReview);
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, "T!");
        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::RetryTask { prompt, .. } => {
                let added = "The last attempt was rejected: too slow!";
                assert_eq!(prompt.as_deref(), Some(added));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn dropping_a_rejected_task_does_not_repeat_the_rejection() {
        let mut overview = task(1, TaskState::Failed, "too slow", 1);
        overview.previous_state = Some(TaskState::NeedsReview);
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, "D");
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("Drop task 1?"), "{shown}");
        assert!(!shown.contains("The last attempt was rejected"), "{shown}");

        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::DropTask { note, .. } => assert_eq!(note, None),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_retry_after_a_usage_limit_says_when_it_ends_and_that_the_changes_are_there() {
        let hours = Duration::from_hours;
        let warning = "The usage limit ends 11:00. A run before that stops again.";
        let over = "The usage limit is not reached anymore, so the agent can go on.";
        for (after, says, not) in [(hours(2), warning, over), (hours(3), over, warning)] {
            let stopped = at_limit(1, LimitKind::FiveHours, hours(3));
            let mut app = app(Scheme::Plain, vec![stopped]);
            render(&mut app, 80, 24);
            type_keys(&mut app, "T");
            let terminal = render_at(&mut app, now() + after, (80, 24));
            let shown = text(terminal.backend().buffer());
            assert!(shown.contains(says) && !shown.contains(not), "{shown}");

            press(&mut app, KeyCode::Enter);
            match only_request(&mut app).2 {
                Request::RetryTask { prompt, .. } => {
                    assert_eq!(prompt.as_deref(), Some(crate::resume::AFTER_LIMIT));
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn with_several_accounts_a_resume_and_a_retry_say_whose_limit_it_is() {
        let default = nook_core::config::Kind::of_template().into();
        let hours = Duration::from_hours;
        let other = "The usage limit of default ends 11:00, and a resume before that stops again. \
                     A new conversation uses work.";
        let same = "The usage limit of default ends 11:00. A run before that stops again, unless \
                    it is a new conversation and you choose another account with u.";
        let one = "The usage limit ends 11:00. A run before that stops again.";
        let over = "The usage limit is not reached anymore, so the agent can go on.";
        let decided = "The usage limit ends 11:00. A run before that stops again, also in a new \
                       conversation, because A_KEY decides about the login.";
        let named = "The usage limit of work ends 11:00. A new conversation uses the login that \
                     A_KEY names.";
        let overridden = |mut accounts: nook_core::account::AccountList| {
            accounts.overrides.push(nook_core::account::Override {
                kind: nook_core::config::Kind::of_template(),
                variable: "A_KEY".to_owned(),
                projects: None,
                is_from_shell: true,
            });
            accounts
        };
        let none = None;
        for (accounts, own, after, says) in [
            (with_work(work()), none, hours(0), other),
            (with_work(default), none, hours(0), same),
            (no_added_account(), none, hours(0), one),
            (with_work(work()), none, hours(3), over),
            (overridden(with_work(work())), none, hours(0), decided),
            (overridden(with_work(work())), work().id, hours(0), named),
            // Without a choice, there is nothing to decide in place of.
            (overridden(no_added_account()), none, hours(0), one),
        ] {
            for key in ["t", "T"] {
                let mut stopped = at_limit(1, LimitKind::FiveHours, hours(3));
                stopped.stopped_at_limit.as_mut().unwrap().account = own;
                let mut app = app(Scheme::Plain, vec![stopped]);
                app.accounts = accounts.clone();
                render(&mut app, 80, 24);
                type_keys(&mut app, key);
                if key == "t" {
                    give_resume(&mut app, None);
                }
                let terminal = render_at(&mut app, now() + after, (80, 24));
                let shown = text(terminal.backend().buffer());
                let inside = shown.lines().filter_map(|line| line.split('│').nth(1));
                let words: Vec<&str> = inside.flat_map(str::split_whitespace).collect();
                assert!(words.join(" ").contains(says), "{says}\n{shown}");
            }
        }
    }

    #[test]
    fn only_a_retry_after_a_usage_limit_says_something_about_it() {
        let failed = task(1, TaskState::Error, "the agent exited with code 1", 1);
        let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
        for (overview, key) in [(failed, "T"), (stopped, "D")] {
            let mut app = app(Scheme::Plain, vec![overview]);
            render(&mut app, 120, 34);
            type_keys(&mut app, key);
            let form = app.form.take().unwrap();
            assert_eq!(form.first, "");
            app.form = Some(form);
            let shown = screen(&mut app, (120, 34));
            assert!(!shown.contains("The usage limit"), "{shown}");
        }
    }

    #[test]
    fn the_dialog_for_a_retry_says_what_the_agent_gets_with_and_without_a_text() {
        for (prompt, without) in [
            (Some("Fix it"), "An empty field gives it the first prompt"),
            (None, "With an empty field, you talk on the terminal."),
        ] {
            let mut overview = task(1, TaskState::Failed, "no", 1);
            overview.prompt = prompt.map(str::to_owned);
            let mut app = app(Scheme::Plain, vec![overview]);
            render(&mut app, 80, 24);
            type_keys(&mut app, "T");
            let shown = screen(&mut app, (80, 24));
            for says in [
                "What the agent changed so far is kept.",
                "A new conversation starts, so it remembers nothing.",
                "It gets what you asked before, then what you write.",
                without,
            ] {
                assert!(shown.contains(says), "{says}\n{shown}");
            }
        }
    }

    #[test]
    fn taking_back_the_question_about_leaving_keeps_the_dialog() {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, "nkeep me");
        let leave = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        app.event(Event::Key(leave));
        press(&mut app, KeyCode::Esc);
        assert!(screen(&mut app, (120, 34)).contains("keep me"));
        press(&mut app, KeyCode::Esc);
        assert!(app.form.is_none());
    }

    #[test]
    fn an_enter_that_is_held_does_not_confirm() {
        let mut app = board(TaskState::Running, (120, 34));
        type_keys(&mut app, ":stop");
        press(&mut app, KeyCode::Enter);
        let mut held = KeyEvent::from(KeyCode::Enter);
        held.kind = KeyEventKind::Repeat;
        app.event(Event::Key(held));
        nothing_sent(&mut app);
        assert!(app.form.is_some());
    }

    #[test]
    fn an_answer_waits_until_another_dialog_is_closed() {
        let mut app = board(TaskState::Running, (120, 34));
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        press(&mut app, KeyCode::Esc);
        type_keys(&mut app, "nabc");
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err("it has ended".to_owned()),
        ));
        type_keys(&mut app, "def");
        press(&mut app, KeyCode::Esc);
        let expected = "Task 1 was not stopped: it has ended".to_owned();
        assert_eq!(app.bottom, Bottom::Wrong(expected));
    }

    #[test]
    fn a_retry_that_waits_is_not_said_to_have_never_run() {
        let mut waiting = task(1, TaskState::Queued, "waits", 1);
        for (previous, title) in [
            (None, "Cancel task 1?"),
            (Some(TaskState::Failed), "Drop task 1?"),
        ] {
            waiting.previous_state = previous;
            waiting.runs = 1 + u32::from(previous.is_some());
            let mut app = app(Scheme::Plain, vec![waiting.clone()]);
            render(&mut app, 120, 34);
            press(&mut app, KeyCode::Char('D'));
            let shown = screen(&mut app, (120, 34));
            assert!(shown.contains(title), "{shown}");
            let removes = shown.contains("The worktree is removed.");
            assert_eq!(removes, previous.is_some(), "{shown}");
        }
    }

    #[test]
    fn a_dialog_on_a_screen_of_any_size_does_not_panic() {
        let (overview, results) = several_signals();
        for (width, height) in [(1, 1), (10, 5), (30, 8), (80, 12), (300, 100)] {
            for key in ['n', 'a', 'r', 'c', 'D', ' '] {
                let mut app = app(Scheme::Dark, vec![overview.clone()]);
                render(&mut app, width, height);
                press(&mut app, KeyCode::Char(key));
                give_results(&mut app, results.clone());
                render(&mut app, width, height);
                press(&mut app, KeyCode::Enter);
                render(&mut app, width, height);
            }
        }
    }

    /// The dialog of [`dialogs`] that has this name, on a screen of `size`, drawn.
    fn dialog(name: &str, size: (u16, u16)) -> App {
        let mut all = dialogs();
        let at = all.iter().position(|(it, _)| *it == name);
        let mut app = all.remove(at.expect("a dialog of that name")).1(size);
        render(&mut app, size.0, size.1);
        app
    }

    /// Where `text` is on the screen.
    #[track_caller]
    fn place_of(app: &mut App, size: (u16, u16), text: &str) -> (u16, u16) {
        let shown = screen(app, size);
        let rows = shown.lines().zip(0..);
        let mut found = rows.filter_map(|(row, y)| Some((row.find(text)?, y)));
        let (at, y) = found.next().unwrap_or_else(|| panic!("{text}: {shown}"));
        let x = crate::text::width(&shown.lines().nth(usize::from(y)).unwrap()[..at]);
        (u16::try_from(x).unwrap(), y)
    }

    /// What was asked, with the numbers of the dialogs that asked.
    fn asked_all(app: &mut App) -> Vec<(u64, Asked)> {
        app.asks.drain(..).map(answers::asked).collect()
    }

    #[test]
    fn what_came_again_from_github_or_the_daemon_is_not_sent_before_it_was_drawn() {
        let size = (120, 34);
        for name in ["pull-request", "merge", "fix", "issue", "resume"] {
            let mut app = dialog(name, size);
            press(&mut app, KeyCode::Enter);
            answers::refuse_last(&mut app, "it is not done");
            // It asks again, and the answer comes before the dialog was drawn.
            let (form, again) = asked_all(&mut app).pop().expect("it asks again");
            app.answered(answers::granted(&app, form, again));
            press(&mut app, KeyCode::Enter);
            assert_eq!(asked_all(&mut app), [], "{name}");
            assert!(
                app.form.as_ref().is_some_and(|form| !form.sending),
                "{name}"
            );

            render(&mut app, size.0, size.1);
            press(&mut app, KeyCode::Enter);
            let sent = asked_all(&mut app);
            assert!(matches!(sent[..], [(_, Asked::Do(..))]), "{name}: {sent:?}");
        }
    }

    #[test]
    fn nothing_that_the_user_does_changes_a_dialog_while_the_daemon_has_not_answered() {
        let size = (120, 34);
        let rows = [
            ("new-task-text", "Talk with the agent"),
            ("pull-request", "Open it as a draft"),
            ("merge", "rebase"),
            ("add-project-path", "~/work/x"),
            ("add-project", "~/blog/api"),
        ];
        for (name, row) in rows {
            let mut app = dialog(name, size);
            let row = place_of(&mut app, size, row);
            press(&mut app, KeyCode::Enter);
            let sent = asked_all(&mut app);
            assert_eq!(sent.len(), 1, "{name}: {sent:?}");
            let before = screen(&mut app, size);

            app.event(Event::Paste("pasted".to_owned()));
            type_keys(&mut app, "typed");
            click(&mut app, row);
            if app.has_dialog_text() {
                // Beside it, which would close it without a text.
                click(&mut app, (0, size.1 - 1));
            }
            press(&mut app, KeyCode::Enter);

            assert_eq!(screen(&mut app, size), before, "{name}");
            assert_eq!(asked_all(&mut app), [], "{name}");
            if name.starts_with("add-project") {
                // What is sent once the daemon has refused is still what was chosen.
                let (form, asked) = sent.into_iter().next().unwrap();
                let chosen = format!("{asked:?}");
                app.answered(answers::refused(form, asked, "no"));
                press(&mut app, KeyCode::Enter);
                let again = asked_all(&mut app);
                assert!(
                    matches!(&again[..], [(_, it)] if format!("{it:?}") == chosen),
                    "{name}: {again:?}"
                );
            }
        }
    }

    #[test]
    fn an_answer_for_a_dialog_that_was_closed_changes_nothing_in_the_one_that_is_open() {
        let size = (120, 34);
        for (name, key) in [
            ("new-task-asking", "n"),
            ("pull-request-asking", "p"),
            ("merge-asking", "m"),
            ("fix-asking", "f"),
            ("resume-asking", "t"),
            ("issue-asking", "I"),
            ("new-task-issues", "n\u{14}"),
            ("add-project-asking", "n"),
            ("stop", "s"),
            ("rename-project", "e"),
        ] {
            let mut app = dialog(name, size);
            if name == "new-task-issues" {
                // It asks for the issues again.
                app.form.as_mut().unwrap().picker.listing = None;
                app.event(Event::Key(control('t')));
                app.event(Event::Key(control('t')));
            }
            if matches!(name, "stop" | "rename-project") {
                type_keys(&mut app, " 2");
                press(&mut app, KeyCode::Enter);
            }
            let earlier = asked_all(&mut app);
            assert!(!earlier.is_empty(), "{name}");
            press(&mut app, KeyCode::Esc);
            for key in key.chars() {
                match key {
                    '\u{14}' => app.event(Event::Key(control('t'))),
                    key => press(&mut app, KeyCode::Char(key)),
                }
            }
            app.asks.clear();
            let before = screen(&mut app, size);
            assert!(app.has_dialog(), "{name}");

            for (form, asked) in earlier {
                app.answered(answers::granted(&app, form, asked));
            }
            assert_eq!(screen(&mut app, size), before, "{name}");
            assert!(app.has_dialog(), "{name}");
        }
    }

    #[test]
    fn a_project_is_not_removed_while_the_daemon_runs_another_version() {
        let size = (120, 34);
        let mut app = dialog("remove-project", size);
        app.spaces.shown_mut().link = Link::OtherVersion;
        press(&mut app, KeyCode::Enter);
        assert_eq!(asked_all(&mut app), []);
        assert!(screen(&mut app, size).contains("The daemon runs another version"));
    }

    #[test]
    fn an_answer_of_another_kind_than_was_asked_for_is_said_as_an_error() {
        let size = (120, 34);
        let mut app = dialog("pull-request-asking", size);
        let (form, _) = asked_all(&mut app).pop().expect("the plan is asked for");
        app.answered(answers::merge_plan(form, Ok(merge_plan())));
        let shown = screen(&mut app, size);
        assert!(
            shown.contains("The daemon gave an unexpected answer"),
            "{shown}"
        );
        press(&mut app, KeyCode::Enter);
        assert_eq!(requests(&mut app), []);

        let mut app = dialog("pull-request", size);
        press(&mut app, KeyCode::Esc);
        for got in [
            Got::Nothing,
            Got::Response(Response::RefreshRequested),
            Got::Response(Response::Accounts(no_added_account())),
        ] {
            app.answered(Answer {
                then: Then::Tried,
                got: Ok(got),
            });
            assert!(!matches!(app.bottom, Bottom::Wrong(_)), "{:?}", app.bottom);
        }
        app.answered(Answer {
            then: Then::Tried,
            got: Ok(Got::Repositories(Vec::new())),
        });
        let Bottom::Wrong(said) = &app.bottom else {
            panic!("{:?}", app.bottom);
        };
        assert!(
            said.starts_with("Nook got another answer than it asked for"),
            "{said}"
        );
    }
}
