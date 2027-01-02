//! What an app asks before it does something, and what it says once that is done.
//!
//! For a fix, a pull request, and a merge, the daemon is asked first what would happen. The person
//! sees exactly that, and [`Machine::perform`] does nothing else.

use nook_client::by_hand::{decided_before, in_the_way, lost_commits, new_commits};
use nook_protocol::by_hand::{ByHand, WorktreeNow};
use nook_protocol::dependency::describe_stuck;
use nook_protocol::fix::{Fault, FixPlan};
use nook_protocol::hold;
use nook_protocol::limit::{self, GateLimit};
use nook_protocol::prompt::{Expected, NewPrompt, PromptEdit};
use nook_protocol::pull_request::{
    HoldChange, MergeHold, MergeMethod, MergePlan, Plan as PullRequestPlan, reviews_said,
};
use nook_protocol::queue::{Priority, Reschedule, Turn};
use nook_protocol::reason::thing::things_to_approve;
use nook_protocol::status::{TaskDetails, TaskReport};
use nook_protocol::task::{Task, TaskState};
use nook_protocol::worktree::DropOutcome;
use nook_words::{said_by_daemon, say};

use crate::Machine;
use crate::action::Do;
use crate::ask::{Answer, Failure};
use crate::clean::{everything, one_line, sentence};
use crate::snapshot::TaskKey;

mod merge_hold;

/// Every text is cleaned, but for that of the field, which goes back as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub by: Do,
    pub title: String,
    pub facts: Vec<Fact>,
    pub says: Vec<String>,
    /// What the person should not overlook.
    pub warns: Vec<String>,
    pub field: Option<Field>,
    pub choices: Vec<Choice>,
    /// The name of the button that does it.
    pub button: String,
    /// What the agent did goes with it.
    loses_work: bool,
    plan: Plan,
    about: About,
}

/// The task as the person saw it. An answer says nothing about what came after that.
#[derive(Debug, Clone, PartialEq, Eq)]
struct About {
    run: u32,
    commit: Option<String>,
    state: TaskState,
    /// A task can come back to a state.
    state_event: u64,
}

impl About {
    fn of(task: &Task) -> Self {
        Self {
            run: task.runs,
            commit: task.commit.clone(),
            state: task.state,
            state_event: task.state_event,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub text: String,
    pub is_needed: bool,
    pub is_one_line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    /// At least two.
    pub options: Vec<String>,
    pub chosen: usize,
    /// Only the one that is chosen is named, next to a quiet button for the others.
    is_folded: bool,
    what: Chooses,
}

/// What a person has made of a [`Choice`] so far. It counts for this question only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picked {
    pub chosen: usize,
    /// Every option is shown. Otherwise it is only the chosen one, with a button `Change`.
    pub is_open: bool,
}

impl Choice {
    /// Before the person does anything.
    #[must_use]
    pub fn begin(&self) -> Picked {
        self.pick(self.chosen)
    }

    /// The person wants to see the others.
    #[must_use]
    pub fn change(&self, now: Picked) -> Picked {
        Picked {
            is_open: true,
            ..now
        }
    }

    /// The person takes one of the options.
    #[must_use]
    pub fn pick(&self, chosen: usize) -> Picked {
        Picked {
            chosen,
            is_open: !self.is_folded,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chooses {
    Agent,
    Method,
    Draft,
    Priority,
    MoreTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    Nothing,
    /// The run that the person saw.
    Run(u32),
    Fix(Box<FixPlan>),
    PullRequest(Box<PullRequestPlan>),
    Merge(Box<MergePlan>),
    /// What held the task back when the person was asked.
    Release(Vec<MergeHold>),
    Close(u64),
    Prompt(Expected),
    Recheck {
        more_time: Vec<GateLimit>,
        seen: Option<String>,
    },
}

/// What the person wrote and chose, with one number for each of [`Question::choices`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Given {
    pub text: String,
    pub chosen: Vec<usize>,
}

/// How many commits a dialog names, as the one of the terminal interface does.
const MOST_NEW: usize = 4;
const MOST_LOST: usize = 3;

impl Question {
    fn new(task: &Task, by: Do, title: String, button: &str) -> Self {
        Self {
            by,
            title,
            facts: Vec::new(),
            says: Vec::new(),
            warns: Vec::new(),
            field: None,
            choices: Vec::new(),
            button: button.to_owned(),
            loses_work: false,
            plan: Plan::Nothing,
            about: About::of(task),
        }
    }

    /// Whether the task is still what the person was asked about.
    #[must_use]
    pub fn is_about(&self, now: &Task) -> bool {
        self.about == About::of(now)
    }

    /// Whether it throws work away or stops it, so that the button which does it has neither the
    /// keys at first nor the color of one that takes the task on.
    #[must_use]
    pub fn is_harsh(&self) -> bool {
        self.loses_work || self.by.is_harsh()
    }

    fn says(mut self, lines: &[&str]) -> Self {
        self.says.extend(lines.iter().map(|&line| line.to_owned()));
        self
    }

    fn fact(&mut self, name: &str, value: &str) {
        self.facts.push(Fact {
            name: name.to_owned(),
            value: one_line(value),
        });
    }

    fn field(mut self, label: &str, text: &str) -> Self {
        self.field = Some(Field {
            label: label.to_owned(),
            text: text.to_owned(),
            is_needed: false,
            is_one_line: false,
        });
        self
    }

    fn needs_text(mut self) -> Self {
        if let Some(field) = &mut self.field {
            field.is_needed = true;
        }
        self
    }

    /// One option is no choice.
    fn choice(&mut self, what: Chooses, label: &str, options: Vec<String>, chosen: usize) {
        if options.len() > 1 {
            self.choices.push(Choice {
                label: label.to_owned(),
                options,
                chosen,
                is_folded: what == Chooses::Method,
                what,
            });
        }
    }

    fn chosen(&self, what: Chooses, given: &Given) -> Option<(&Choice, usize)> {
        let at = self.choices.iter().position(|it| it.what == what)?;
        let choice = &self.choices[at];
        Some((
            choice,
            given.chosen.get(at).copied().unwrap_or(choice.chosen),
        ))
    }

    /// `None` for the same as before.
    fn agent(&self, given: &Given) -> Option<String> {
        let (choice, at) = self.chosen(Chooses::Agent, given)?;
        choice.options.get(at).filter(|_| at > 0).cloned()
    }
}

impl Machine {
    /// What to ask before `by` is done. `left` is how many of the reasons were not looked at. It
    /// can ask the daemon, which can ask GitHub.
    pub fn question(
        &self,
        key: &TaskKey,
        task: &Task,
        details: &TaskDetails,
        left: usize,
        by: Do,
    ) -> Answer<Question> {
        let mut question = match by {
            Do::Approve => approve(task, details, left),
            Do::Change => change(task),
            Do::Fix => fix(task, self.plan_fix(key)?),
            Do::EditPrompt => edit_prompt(task)?,
            Do::Recheck => recheck(task, details),
            Do::OpenPullRequest => pull_request(task, self.plan_pull_request(key)?),
            Do::Merge => merge(task, self.plan_merge(key)?),
            Do::HoldMerge => merge_hold::hold(task),
            Do::LetNookMerge => merge_hold::release(task),
            Do::ClosePullRequest => close(task)?,
            Do::Drop => give_up(task),
            _ => simple(task, details, by),
        };
        // The person read the details, and they can be older than the task.
        question.about.run = details.runs;
        if matches!(by, Do::Retry | Do::Fix | Do::Change) {
            // Without an answer, the agent stays the same.
            let agents = self.agents(&key.of_project()).unwrap_or_default();
            if agents.len() > 1 {
                let options = std::iter::once(say!("The same as before").to_owned()).chain(agents);
                question.choice(Chooses::Agent, say!("Agent"), options.collect(), 0);
            }
        }
        Ok(question)
    }

    /// Does what the `question` said. Returns what to say about it. Nothing is done if the task has
    /// gone on since it was asked, see [`Failure::asks_anew`].
    pub fn perform(&self, key: &TaskKey, question: &Question, given: &Given) -> Answer<String> {
        let id = key.task;
        let text = given.text.as_str();
        if question.field.as_ref().is_some_and(|it| it.is_needed) && text.trim().is_empty() {
            return Err(Failure::new(match question.by {
                Do::Reject => say!("Say why, so that the next attempt can do better."),
                Do::OpenPullRequest => say!("The title is empty."),
                _ => say!("The text is empty."),
            }));
        }
        let snapshot = self.snapshot();
        // What is not known here, the daemon knows.
        if snapshot
            .task(key)
            .is_some_and(|now| !question.is_about(now))
        {
            return Err(Failure::gone_on());
        }
        let (run, agent) = (question.about.run, question.agent(given));
        Ok(match (&question.plan, question.by) {
            (Plan::Run(run), Do::Approve) => {
                if self.approve(key, *run, text)?.is_pushed {
                    say!(
                        "Approved task {id}. nook pushes it to a pull request. Nothing is merged.",
                        id
                    )
                } else {
                    say!(
                        "Approved task {id}. Nothing is merged. Merging stays with you.",
                        id
                    )
                }
            }
            (Plan::Run(run), _) => {
                self.reject(key, *run, text)?;
                say!("Rejected task {id}. You can resume or retry it.", id)
            }
            (Plan::Fix(plan), _) => {
                let task = self.fix(key, run, plan, text, agent)?;
                match why_it_is_pending(&task) {
                    Some(why) => say!("{why} Then the agent fixes task {id}.", why, id),
                    None => say!("The agent fixes task {id}.", id),
                }
            }
            (Plan::PullRequest(plan), _) => {
                let is_draft =
                    { question.chosen(Chooses::Draft, given) }.is_some_and(|it| it.1 == 1);
                let open = self.open_pull_request(key, plan, text, is_draft)?;
                say!(
                    "Task {id} is in pull request #{number}.",
                    id,
                    number = open.number
                )
            }
            (Plan::Merge(plan), _) => {
                let at = question.chosen(Chooses::Method, given).map_or(0, |it| it.1);
                let task = self.merge(key, plan, plan.methods.get(at).copied())?;
                if task.state == TaskState::Merged {
                    say!("Merged and closed task {id}.", id)
                } else if plan.target.into_queue {
                    say!(
                        "Put the pull request of task {id} into the merge queue. nook closes the \
                         task once GitHub has merged it.",
                        id
                    )
                } else {
                    say!(
                        "Merged the pull request of task {id}. The task is still open.",
                        id
                    )
                }
            }
            (Plan::Release(shown), _) => {
                let task = self.let_nook_merge(key, run, shown)?;
                merge_hold::said(HoldChange::Release, &task)
            }
            (Plan::Close(number), _) => {
                self.close_pull_request(key, run, *number, text)?;
                say!("Closed the pull request of task {id}.", id)
            }
            (Plan::Prompt(expects), _) => {
                let new = NewPrompt {
                    text: text.to_owned(),
                    expects: Some(expects.clone()),
                };
                match self.edit_prompt(key, run, new)?.took_text() {
                    PromptEdit::Change => say!("Changed what task {id} is asked.", id),
                    PromptEdit::Add => say!("The next run of task {id} gets your text.", id),
                }
            }
            (Plan::Recheck { more_time, seen }, _) => {
                let more_time = match question.chosen(Chooses::MoreTime, given) {
                    Some((_, 0)) => more_time.clone(),
                    _ => Vec::new(),
                };
                self.recheck(key, run, more_time, seen.clone())?;
                say!("The gates of task {id} run again.", id)
            }
            (Plan::Nothing, _) => self.perform_simple(key, question, given, agent)?,
        })
    }

    fn perform_simple(
        &self,
        key: &TaskKey,
        question: &Question,
        given: &Given,
        agent: Option<String>,
    ) -> Answer<String> {
        let (id, run, text) = (key.task, question.about.run, given.text.as_str());
        Ok(match question.by {
            Do::Talk => {
                self.start_conversation(key, run)?;
                say!("Talking about task {id}.", id)
            }
            Do::Stop => {
                self.stop(key, run)?;
                say!("Stopping task {id}.", id)
            }
            Do::Change => {
                let priority = question.chosen(Chooses::Priority, given);
                let priority = priority.filter(|(choice, at)| choice.chosen != *at);
                let change = Reschedule {
                    priority: priority.and_then(|(_, at)| PRIORITIES.get(at).copied()),
                    agent,
                    after: Vec::new(),
                    not_after: Vec::new(),
                };
                if change.priority.is_none() && change.agent.is_none() {
                    return Err(Failure::new(say!("Nothing is changed yet.")));
                }
                let task = self.change(key, run, change)?;
                if task.state.is_pending() {
                    say!("Changed task {id}. {why}", id, why = why_it_waits(&task))
                } else {
                    say!("Changed task {id}. It starts now.", id)
                }
            }
            Do::Resume => match why_it_is_pending(&self.resume(key, run, text)?) {
                Some(why) => say!("{why} Then the agent of task {id} goes on.", why, id),
                None => say!("The agent of task {id} goes on.", id),
            },
            Do::Retry => match why_it_is_pending(&self.retry(key, run, text, agent)?) {
                Some(why) => say!("{why} Then task {id} runs again.", why, id),
                None => say!("Task {id} runs again.", id),
            },
            Do::DeclineResume => {
                self.decline_resume(key, run)?;
                say!("nook does not resume task {id} by itself.", id)
            }
            Do::HoldMerge => merge_hold::said(HoldChange::Hold, &self.hold_merge(key)?),
            Do::Update => {
                self.update(key, run)?;
                say!("The gates of task {id} run again.", id)
            }
            Do::Clean => {
                let ended = self.clean(key, run)?;
                let left = ended.teardown_failure.iter().chain(&ended.left);
                but(say!("Cleaned up task {id}.", id), left)
            }
            Do::Drop => {
                let ended = self.drop_task(key, run, text)?;
                let said = match &ended.outcome {
                    DropOutcome::Cancelled => say!("Cancelled task {id}.", id),
                    DropOutcome::WorktreeRemoved {
                        saved: Some(commit),
                    } => say!(
                        "Dropped task {id}. Its uncommitted changes are in commit {commit}.",
                        id,
                        commit = short(commit)
                    ),
                    _ => say!("Dropped task {id}.", id),
                };
                but(said, ended.teardown_failure.iter().chain(&ended.left))
            }
            // Each of them has a plan, without which it is not asked.
            Do::Approve
            | Do::Reject
            | Do::Fix
            | Do::EditPrompt
            | Do::Recheck
            | Do::OpenPullRequest
            | Do::Merge
            | Do::LetNookMerge
            | Do::ClosePullRequest => return Err(Failure::new(say!("Open the task again."))),
        })
    }
}

fn why_it_is_pending(task: &TaskReport) -> Option<String> {
    task.state.is_pending().then(|| why_it_waits(task))
}

/// A sentence, such as `It waits for a slot.`
fn why_it_waits(task: &TaskReport) -> String {
    let same_files = task.turn.as_deref().and_then(Turn::same_files_hold);
    if let Some(hold) = same_files {
        return say!("It waits because {why}.", why = one_line(&hold.to_string()));
    }
    if task.state == TaskState::Waiting {
        return say!("It waits for other tasks.").to_owned();
    }
    match hold::lacks(&task.reason) {
        Some(hold::DISK) => say!("It waits for space on the disk.").to_owned(),
        Some(_) => say!("It waits for memory.").to_owned(),
        None => say!("It waits for a slot.").to_owned(),
    }
}

/// What a new task says once it is there.
#[must_use]
pub fn created(task: &TaskReport) -> String {
    let (id, branch) = (task.id, one_line(&task.branch));
    if task.state == TaskState::Waiting && !task.blocked_by.is_empty() {
        let why = describe_stuck(&task.held_back_by, &task.blocked_by, &[]);
        say!(
            "Created task {id} on {branch}. {why}.",
            id,
            branch,
            why = sentence(&one_line(&why))
        )
    } else if task.state.is_pending() {
        say!(
            "Created task {id} on {branch}. {why}",
            id,
            branch,
            why = why_it_waits(task)
        )
    } else {
        say!("Created task {id} on {branch}.", id, branch)
    }
}

fn but<'a>(said: String, problems: impl Iterator<Item = &'a String>) -> String {
    problems.fold(said, |said, problem| {
        let problem = one_line(&said_by_daemon(problem));
        say!("{said} But {problem}.", said, problem)
    })
}

fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// Those that need nothing from the daemon first.
fn simple(task: &Task, details: &TaskDetails, by: Do) -> Question {
    let id = task.id;
    let new = |title: String, button: &str| Question::new(task, by, title, button);
    match by {
        Do::Talk => new(say!("Talk to the agent of task {id}?", id), say!("Talk")).says(&[
            say!("The agent goes on in its conversation, and waits for what you type."),
            say!("The gates run once the conversation ends."),
        ]),
        Do::Reject => {
            let question = new(say!("Reject task {id}", id), say!("Reject"))
                .says(&[say!(
                    "What is wrong? You can resume it or talk about it afterwards."
                )])
                .field(say!("What is wrong?"), "");
            let question = match task.open_notes().len() {
                0 => question.needs_text(),
                count => question.says(&[&say!(
                    one "{count} note on a line goes along.",
                    many "{count} notes on lines go along.",
                    count = count
                )]),
            };
            Question {
                plan: Plan::Run(details.runs),
                ..question
            }
        }
        Do::Stop => new(say!("Stop task {id}?", id), say!("Stop")).says(&[say!(
            "Every process of the task is stopped. The worktree stays."
        )]),
        Do::Resume => new(say!("Resume task {id}?", id), say!("Resume"))
            .says(&[say!(
                "The agent goes on in its conversation. Then all gates run."
            )])
            .field(say!("What the agent is told, if you want to say more"), ""),
        Do::Retry => new(say!("Retry task {id}?", id), say!("Retry"))
            .says(&[say!(
                "The agent starts anew on the same branch. Then all gates run."
            )])
            .field(
                say!("What to add to the prompt, if you want to say more"),
                &task.text_for_retry(),
            ),
        Do::DeclineResume => new(
            say!("Keep task {id} from resuming?", id),
            say!("Do not resume"),
        )
        .says(&[say!(
            "It waits for you then. You can resume it at any time."
        )]),
        Do::Update => new(
            say!("Bring the new changes into task {id}?", id),
            say!("Update"),
        )
        .says(&[say!(
            "What the tasks that it needs have now is merged into its branch, and the gates run \
             again. The agent does not run."
        )]),
        Do::Clean => new(say!("Clean up task {id}?", id), say!("Clean up")).says(&[say!(
            "The worktree is removed, and the branch too if it is merged. The logs are kept."
        )]),
        other => new(other.name(task, 0), say!("Go on")),
    }
}

fn unfinished(details: &TaskDetails) -> Vec<String> {
    let run = details.checked_run();
    let checks = details.checks.iter().filter(|check| check.run == run);
    let unfinished = checks.filter_map(|check| {
        let why = check.result.did_not_finish()?;
        let name = one_line(&check.result.name);
        Some(say!("{name} {why}.", as "of a gate that did not finish", name, why))
    });
    unfinished.collect()
}

fn approve(task: &Task, details: &TaskDetails, left: usize) -> Question {
    let (id, count) = (task.id, things_to_approve(&details.signals).len());
    let title = say!("Approve task {id}?", id);
    let mut question = Question::new(task, Do::Approve, title, &Do::Approve.name(task, count));
    question.plan = Plan::Run(details.runs);
    match (count, left) {
        (0, _) => {}
        (_, 0) => question = question.says(&[say!("You have looked at everything.")]),
        _ => {
            let warning = say!("You have not looked at {left} of {count}.", left, count);
            question.warns.push(warning);
        }
    }
    let unfinished = unfinished(details);
    if !unfinished.is_empty() {
        question.warns.extend(unfinished);
        let more = say!("It was not checked to its end. Check it again with more time.");
        question.warns.push(more.to_owned());
    }
    question
        .says(&[say!("Nothing is merged. Merging stays with you.")])
        .field(say!("Note, if you want to keep one"), "")
}

const PRIORITIES: [Priority; 3] = [Priority::Low, Priority::Normal, Priority::Urgent];

fn change(task: &Task) -> Question {
    let title = say!("Change when task {id} starts", id = task.id);
    let mut question = Question::new(task, Do::Change, title, say!("Change"));
    let now = { PRIORITIES.iter() }.position(|it| *it == task.priority);
    let names = PRIORITIES.map(|it| sentence(&it.to_string())).to_vec();
    question.choice(Chooses::Priority, say!("Priority"), names, now.unwrap_or(1));
    question
}

fn fix(task: &Task, plan: FixPlan) -> Question {
    let is_closed = plan.faults().contains(&Fault::Closed);
    let title = match plan.pull_request {
        Some(number) if is_closed => {
            say!(
                "PR #{number} was closed. Do task {id} again?",
                number,
                id = task.id
            )
        }
        Some(number) => say!("Fix PR #{number}?", number),
        None => say!("Fix task {id}?", id = task.id),
    };
    let mut question = Question::new(task, Do::Fix, title, say!("Fix"));
    for report in &plan.faults {
        let details = report.details.iter().map(|it| one_line(it));
        question.facts.push(Fact {
            name: sentence(&one_line(&report.fault.to_string())),
            value: details.collect::<Vec<_>>().join("\n"),
        });
    }
    let does = if is_closed {
        say!(
            "The agent does the task again in another way. Then all gates run. The result needs a new \
         pull request."
        )
    } else if plan.faults.len() > 1 {
        say!("The agent fixes all of it in one run. Then all gates run.")
    } else {
        say!("The agent fixes it. Then all gates run.")
    };
    question.says.push(does.to_owned());
    if plan.ignored_comments > 0 {
        let left = say!(
            one "{count} comment is left out, from people outside the repository.",
            many "{count} comments are left out, from people outside the repository.",
            count = plan.ignored_comments
        );
        question.warns.push(left);
    }
    let question = question
        .field(say!("What the agent is told"), &plan.prompt)
        .needs_text();
    Question {
        plan: Plan::Fix(Box::new(plan)),
        ..question
    }
}

fn edit_prompt(task: &Task) -> Answer<Question> {
    let id = task.id;
    let too_late = || Failure::new(task.refuse_prompt().to_string());
    let (question, expects) = match task.prompt_edit().ok_or_else(too_late)? {
        PromptEdit::Change => {
            let title = say!("Change what task {id} is asked", id);
            let asked = task.prompt.clone();
            let question = Question::new(task, Do::EditPrompt, title, say!("Change")).says(&[
                say!("The agent has not started, and gets this text instead. The task keeps its place \
                 in the queue."),
            ]);
            let question = question.field(say!("Prompt"), asked.as_deref().unwrap_or_default());
            (question, Expected::Unstarted(asked))
        }
        PromptEdit::Add => {
            let title = if task.resumes_after_limit() {
                say!("Add to what task {id} is told when it resumes", id)
            } else {
                say!("Add to the next retry of task {id}", id)
            };
            let question = Question::new(task, Do::EditPrompt, title, say!("Add"))
                .says(&[say!(
                    "nook starts the task by itself. Its agent then gets your text."
                )])
                .field(say!("What to add"), "")
                .needs_text();
            (question, Expected::AutoRetry)
        }
    };
    Ok(Question {
        plan: Plan::Prompt(expects),
        ..question
    })
}

fn recheck(task: &Task, details: &TaskDetails) -> Question {
    let id = task.id;
    let title = say!("Check task {id} again?", id);
    let mut question = Question::new(task, Do::Recheck, title, say!("Check again"));
    if let Some(found) = &details.task.by_hand {
        question.title = say!("Check task {id} as its branch is now?", id);
        question = take_over(question, found, details.worktree_now.as_ref());
        question.plan = Plan::Recheck {
            more_time: Vec::new(),
            seen: Some(found.commit.clone()),
        };
        return question;
    }
    let more_time = details.did_not_finish();
    if more_time.is_empty() {
        let does = say!("The gates run again on the same commit. The agent does not run.");
        question.says.push(does.to_owned());
    } else {
        question.title = say!("Give task {id} more time?", id);
        question.warns = unfinished(details);
        question = question.says(&[say!(
            "With more time, only these run again, and go on from where they stopped if they can. \
             The other gates keep their results. nook.toml stays."
        )]);
        let limits = more_time.iter().map(|it| {
            let (name, limit) = (one_line(&it.name), limit::show(it.timeout));
            format!("{name} {limit}")
        });
        let more = nook_words::list(limits);
        let options = vec![
            say!("More: {limits}", limits = more),
            say!("Every gate as before").to_owned(),
        ];
        question.choice(Chooses::MoreTime, say!("Time limits"), options, 0);
    }
    question.plan = Plan::Recheck {
        more_time,
        seen: None,
    };
    question
}

/// What the person added to the branch, and what it does not have anymore.
fn take_over(mut question: Question, found: &ByHand, now: Option<&WorktreeNow>) -> Question {
    let text = |lines: &[String]| everything(&lines.join("\n"));
    let what = say!("{what}.", as "a sentence", what = sentence(&found.describe()));
    question = question.says(&[
        &what,
        say!("The gates run on the branch as it is. The agent does not run."),
        decided_before(),
    ]);
    let new = new_commits(found, MOST_NEW);
    if !new.is_empty() {
        question.facts.push(Fact {
            name: say!("New in the branch").to_owned(),
            value: text(&new),
        });
    }
    question.loses_work = found.is_rewritten();
    if question.loses_work {
        question.warns.push(text(&lost_commits(found, MOST_LOST)));
    }
    let in_the_way = now.map_or_default(in_the_way);
    question
        .warns
        .extend(in_the_way.iter().map(|what| one_line(what)));
    question
}

fn pull_request(task: &Task, plan: PullRequestPlan) -> Question {
    let (id, target) = (task.id, &plan.target);
    let (title, button) = match target.pull_request {
        Some(number) => (
            say!("Push task {id} to pull request #{number}?", id, number),
            say!("Push"),
        ),
        None if target.early.is_some() => (
            say!("Open a pull request for task {id} all the same?", id),
            say!("Open it"),
        ),
        None => (
            say!("Open a pull request for task {id}?", id),
            say!("Open it"),
        ),
    };
    let mut question = Question::new(task, Do::OpenPullRequest, title, button);
    let (branch, repository) = (&plan.branch, &target.repository);
    let push = if plan.commits == 0 {
        say!(
            "{branch} to {repository}, which has every commit already",
            branch,
            repository
        )
    } else {
        say!(
            one "{branch} to {repository}, {count} commit",
            many "{branch} to {repository}, {count} commits",
            count = plan.commits,
            branch,
            repository
        )
    };
    question.fact(say!("Push"), &push);
    let into = match target.pull_request {
        Some(number) => format!("#{number} {}", plan.title),
        None => target.base.clone(),
    };
    question.fact(say!("Into"), &into);
    if plan.from_base > 0 {
        question.warns.push(say!(
            one "{count} of them is not from the task. It is on your {base} only.",
            many "{count} of them are not from the task. They are on your {base} only.",
            count = plan.from_base,
            base = one_line(&target.base)
        ));
    }
    if let Some(early) = &target.early {
        let early = say!(
            "It is too early: {why}.",
            why = one_line(&said_by_daemon(early))
        );
        question.warns.push(early);
    }
    question = question.says(&[say!("Nothing is forced, and nothing is merged.")]);
    if target.pull_request.is_none() {
        question.facts.push(Fact {
            name: say!("nook writes into it").to_owned(),
            value: everything(plan.body.trim_end()),
        });
        question.field = Some(Field {
            label: say!("Title").to_owned(),
            text: plan.title.clone(),
            is_needed: true,
            is_one_line: true,
        });
        let options = vec![
            say!("Ready for review").to_owned(),
            say!("Draft").to_owned(),
        ];
        question.choice(Chooses::Draft, say!("Open it as"), options, 0);
    }
    question.plan = Plan::PullRequest(Box::new(plan));
    question
}

fn method_name(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Merge => say!("As a merge commit"),
        MergeMethod::Squash => say!("Squashed into one commit"),
        MergeMethod::Rebase => say!("Rebased, without a merge commit"),
    }
}

fn merge(task: &Task, plan: MergePlan) -> Question {
    let target = &plan.target;
    let title = if target.into_queue {
        say!(
            "Put pull request #{number} into the merge queue?",
            number = target.number
        )
    } else {
        say!("Merge pull request #{number}?", number = target.number)
    };
    let mut question = Question::new(task, Do::Merge, title, say!("Merge"));
    question.fact(say!("Title"), &plan.title);
    let (base, repository) = (&target.base, &target.repository);
    let into = if target.into_queue {
        say!(
            "the merge queue of {base} of {repository}",
            base,
            repository
        )
    } else {
        say!("{base} of {repository}", base, repository)
    };
    question.fact(say!("Into"), &into);
    question.fact(say!("Commit"), short(&target.commit));
    question.fact(say!("Checks"), &plan.checks_said());
    question.fact(say!("Review"), &sentence(&reviews_said(&plan.reviews)));
    if let [only] = plan.methods[..] {
        question.fact(say!("How"), method_name(only));
    }
    if target.into_queue {
        question = question.says(&[say!(
            "GitHub merges it once it has passed there, as the settings of the queue say."
        )]);
    }
    question
        .warns
        .push(say!("A merge cannot be undone.").to_owned());
    question.says.push(say!(
        "nook then closes task {id}. It removes the worktree and deletes the branch on the computer. \
         The logs are kept.",
        id = task.id
    ));
    let names = plan.methods.iter().map(|&it| method_name(it).to_owned());
    question.choice(Chooses::Method, say!("How"), names.collect(), 0);
    question.plan = Plan::Merge(Box::new(plan));
    question
}

fn close(task: &Task) -> Answer<Question> {
    let open = task.pull_request_to_close();
    let open = open.map_err(|error| Failure::new(error.to_string()))?;
    let title = say!("Close pull request #{number}?", number = open.number);
    let question = Question::new(task, Do::ClosePullRequest, title, say!("Close it"))
        .says(&[say!(
            "It is closed on GitHub and not merged. The task, its worktree, and its branches stay."
        )])
        .field(say!("Why, if you want a comment there that says so"), "");
    Ok(Question {
        plan: Plan::Close(open.number),
        ..question
    })
}

fn give_up(task: &Task) -> Question {
    let id = task.id;
    let question = if task.never_ran() {
        Question::new(
            task,
            Do::Drop,
            say!("Cancel task {id}?", id),
            say!("Cancel the task"),
        )
        .says(&[say!("It has never run, so there is nothing to remove.")])
    } else {
        let kept = say!(
            "The worktree is removed. The branch {branch} and the logs are kept.",
            branch = one_line(&task.branch)
        );
        Question::new(task, Do::Drop, say!("Drop task {id}?", id), say!("Drop")).says(&[
            &kept,
            say!(
                "Uncommitted changes are committed to the branch. Ignored files, such as build \
             output, are deleted."
            ),
        ])
    };
    question.field(say!("Why, if you want to keep a note"), "")
}

#[cfg(test)]
mod tests;
