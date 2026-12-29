//! Which tasks would conflict if they were merged now, found while their agents still work.
//!
//! Nook merges the changes of each two tasks of a project, and those of each task with the base
//! branch, in memory. This says which of them are merged and what is claimed of the result. The
//! [look](look) itself starts Git, and the [scheduler](crate::scheduler) says when.
//!
//! What comes of it is a hint for people. It is only in the memory of the daemon, no event has it,
//! and nothing that Nook does relies on it. What could not be found out is said as that, and never
//! as if there was no conflict.

pub(crate) mod look;
#[cfg(test)]
pub(crate) mod samples;

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::earlier::event::UpdateConflict;
use crate::event::unix_millis;
use crate::pull_request::{Problem, PullRequestState, PullRequestStatus};
use crate::taken_in::{self, Turned};
use crate::task::{Task, TaskId, TaskState};

/// How many files of a conflict are named.
pub(crate) const MAX_FILES: usize = 10;

/// What was found in a project when Nook looked last. A client that follows the project gets it, and
/// [`FoundConflicts::of`] says what it means for a task as that is now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundConflicts {
    /// When that look began, or `None` if there was none since the daemon started.
    #[serde(rename = "looked_at_ms", with = "unix_millis::optional")]
    pub looked_at: Option<SystemTime>,
    /// The name of the base branch.
    pub base: String,
    /// The tasks whose changes were compared, ordered by ID.
    pub tasks: Vec<LookedTask>,
    /// Of two tasks, the one with the smaller ID is the first.
    pub conflicts: Vec<Conflict>,
    /// What could not be found out.
    pub not_known: Vec<NotKnown>,
}

/// A task whose changes were compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookedTask {
    pub task: TaskId,
    /// Its commit, or `None` if the files in its worktree were compared.
    pub commit: Option<String>,
}

/// Changes that cannot be merged with each other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub task: TaskId,
    /// The other task, or `None` for the base branch.
    pub with: Option<TaskId>,
    /// The first files in conflict.
    pub files: Vec<String>,
    /// How many more there are.
    pub more_files: usize,
}

/// That nobody knows whether there is a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotKnown {
    pub about: About,
    pub why: String,
}

/// What a [`NotKnown`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    /// Everything in the project.
    Project,
    /// A task with every other one and with the base branch.
    Task(TaskId),
    /// A task with the base branch.
    Base(TaskId),
    /// Two tasks with each other.
    Tasks(TaskId, TaskId),
}

/// What is known about the conflicts of one task now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskConflicts {
    /// When Nook looked last, or `None` if it has not since the daemon started.
    #[serde(rename = "looked_at_ms", with = "unix_millis::optional")]
    pub looked_at: Option<SystemTime>,
    /// Why Nook does not know everything, or `None` if it does. There can be more conflicts then
    /// than those in `with`.
    pub not_known: Option<String>,
    /// What the task conflicts with: the base branch first, and then the tasks, ordered by ID.
    pub with: Vec<ConflictWith>,
}

/// What a task conflicts with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictWith {
    /// The name of the base branch.
    pub base: String,
    /// The other task, or `None` if the conflict is with the base branch.
    pub task: Option<OtherTask>,
    /// The first files in conflict.
    pub files: Vec<String>,
    /// How many more there are.
    pub more_files: usize,
    /// When the conflict has to be solved.
    pub comes: Comes,
    /// How the other task has changed its mind since this one took it in, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turned: Option<Turned>,
}

/// The other task of a conflict, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherTask {
    pub id: TaskId,
    pub title: String,
    pub state: TaskState,
    /// The number of its pull request, if it has one.
    pub pull_request: Option<u64>,
    /// Whether GitHub merges that by itself once its checks have passed, as far as Nook knows.
    #[serde(default)]
    pub merges_by_itself: bool,
}

impl OtherTask {
    pub(crate) fn of(task: &Task) -> Self {
        let status = task.pull_request_status.as_ref();
        Self {
            id: task.id,
            title: task.title(),
            state: task.state,
            pull_request: task.pull_request.as_ref().map(|open| open.number),
            merges_by_itself: status.is_some_and(PullRequestStatus::merges_by_itself),
        }
    }
}

/// When somebody has to solve a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comes {
    /// Once one of the two tasks is merged, for the other one.
    AfterAMerge,
    /// Once the agent has ended, if Nook takes the base branch in then, or else with the pull
    /// request.
    AfterTheAgent,
    /// After another run of the agent, or with the pull request.
    AfterAnotherRun,
    /// It is there, and a fix solves it.
    Now,
    /// The agent of the task solves it now, because Nook asked it to before the gates.
    BeingSolved,
    /// It is solved: this task took the other one in before its gates, and comes after it now.
    TakenIn,
}

/// What a task has that is not merged yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Changes<'a> {
    Nothing,
    /// The files in its worktree, because its agent works there or has left something there.
    InWorktree,
    /// This commit.
    In(&'a str),
}

impl<'a> Changes<'a> {
    pub(crate) fn of(task: &'a Task) -> Self {
        if task.state.is_closed() {
            return Self::Nothing;
        }
        if task.is_uncommitted {
            return Self::InWorktree;
        }
        let status = task.pull_request_status.as_ref();
        if status.is_some_and(|status| status.state == PullRequestState::Merged) {
            return Self::Nothing;
        }
        last_commit(task).map_or(Self::Nothing, |commit| Self::In(commit))
    }
}

/// The last commit of `task`. What was pushed is the same or older, and it is still there if a later
/// run took everything back.
fn last_commit(task: &Task) -> Option<&String> {
    let pushed = task.pull_request.as_ref().map(|open| &open.commit);
    task.commit.as_ref().or(pushed)
}

/// Whether one of two tasks has the changes of the other, because it comes after it, directly or
/// through others. There is nothing to compare then.
pub(crate) fn is_after(tasks: &BTreeMap<TaskId, Task>, one: TaskId, other: TaskId) -> bool {
    comes_after(tasks, one, other) || comes_after(tasks, other, one)
}

/// Whether the task `later` comes after `other`, directly or through others, or is the same.
pub(crate) fn comes_after(tasks: &BTreeMap<TaskId, Task>, later: TaskId, other: TaskId) -> bool {
    let mut seen = BTreeSet::from([later]);
    let mut next = vec![later];
    while let Some(id) = next.pop() {
        if let Some(task) = tasks.get(&id) {
            let earlier = task.earlier.iter().map(|earlier| earlier.task);
            let needs = task.needs().into_iter().chain(earlier);
            next.extend(needs.filter(|id| seen.insert(*id)));
        }
    }
    seen.contains(&other)
}

/// What says whether a task may have changed since the last look. No Git is needed for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Sign {
    /// Its agent works, in the run that began with this event. With it is since when it has done
    /// nothing. `None` if an operation goes on or it has told of none, so that it can do anything.
    Works(u64, Option<SystemTime>),
    /// Its agent does not work and has left something in the worktree, in or before this run. With it is
    /// since when it did nothing. `None` if it can have left something that still runs.
    Left(u64, Option<SystemTime>),
    /// It has this commit.
    Rests(String),
}

impl Sign {
    /// Whether a task that has the same sign later has changed nothing in between.
    pub(crate) fn holds(&self) -> bool {
        !matches!(self, Self::Works(_, None) | Self::Left(_, None))
    }
}

/// The signs of every task that has something.
pub(crate) type Signs = BTreeMap<TaskId, Sign>;

/// The signs of `tasks`. `rests_since` says since when an agent, and all that it has started, have done
/// nothing.
pub(crate) fn signs(
    tasks: &BTreeMap<TaskId, Task>,
    rests_since: impl Fn(&Task) -> Option<SystemTime>,
) -> Signs {
    let sign = |task: &Task| match Changes::of(task) {
        Changes::Nothing => None,
        Changes::InWorktree if task.state == TaskState::Running => {
            Some(Sign::Works(task.run_event, rests_since(task)))
        }
        Changes::InWorktree => Some(Sign::Left(task.run_event, rests_since(task))),
        Changes::In(commit) => Some(Sign::Rests(commit.to_owned())),
    };
    let signs = tasks
        .values()
        .filter_map(|task| Some((task.id, sign(task)?)));
    signs.collect()
}

/// Whether to look again: something has or may have changed since the look that found `last`.
/// `is_end` is whether that is because an agent has ended. Otherwise, one has to work.
pub(crate) fn is_due(last: Option<&Signs>, now: &Signs, is_end: bool) -> bool {
    let works = |sign: &Sign| matches!(sign, Sign::Works(..));
    let is_same = last == Some(now) && now.values().all(Sign::holds);
    (is_end || now.values().any(works)) && !is_same
}

/// The changes that a look compares, as commits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Side {
    pub(crate) commit: String,
    /// Where its own changes begin: what is before that is of the base branch or of an earlier task.
    /// There are two if it has something of both that these do not have of each other. None for the
    /// base branch itself, which begins somewhere else for each task.
    pub(crate) starts: Vec<String>,
}

/// What a look keeps for the next one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Merges {
    pub(crate) rules: Rules,
    /// The commits of each pair that was compared, and the files in conflict between them.
    pub(crate) files: BTreeMap<Pair, ([String; 2], Vec<String>)>,
    /// What the tasks had whose sign [holds](Sign::holds).
    pub(crate) sides: BTreeMap<TaskId, Kept>,
    pub(crate) turns: Turns,
}

/// What a task had while it had this sign.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) sign: Sign,
    /// What it had. If that was not committed, only the look had this commit.
    pub(crate) commit: String,
    /// The commits of the repository from which `commit` was made, or that one itself.
    pub(crate) parents: Vec<String>,
    /// The commit of the base branch for which `side` was found out.
    pub(crate) base: String,
    /// `None` if it had changed nothing.
    pub(crate) side: Option<Side>,
}

/// In which look each pair had its turn last, whatever came of it. Not every look gets to all of
/// them. So the one whose turn is the longest ago comes first, and one that fails each time does not
/// keep the others from theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Turns {
    /// The number of the last look.
    look: u64,
    /// A pair that is missing had none yet.
    last: BTreeMap<Pair, u64>,
}

impl Turns {
    /// `pairs` in the order of their turns. Those with the same number stay as they are.
    pub(crate) fn in_order(&self, mut pairs: Vec<Pair>) -> Vec<Pair> {
        pairs.sort_by_key(|pair| self.last.get(pair));
        pairs
    }

    /// The turns of `pairs` for the next look. The others are forgotten.
    pub(crate) fn next(&self, pairs: &[Pair]) -> Self {
        let last = { pairs.iter() }.filter_map(|pair| Some((*pair, *self.last.get(pair)?)));
        Self {
            look: self.look + 1,
            last: last.collect(),
        }
    }

    /// Keeps that `pair` has had its turn in this look.
    pub(crate) fn had(&mut self, pair: Pair) {
        self.last.insert(pair, self.look);
    }
}

/// What says how Git merges files, besides the files. Other rules can give another result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Rules {
    /// The commit of the base branch, whose `.gitattributes` count.
    pub(crate) base: String,
    /// The settings and attributes of the repository.
    pub(crate) settings: Vec<u8>,
}

/// What to compare: a task with another one, or with the base branch if there is none.
pub(crate) type Pair = (TaskId, Option<TaskId>);

/// Every pair of the tasks `ids`, which are in their order, those with the base branch first. A task and one that it comes after
/// are none.
pub(crate) fn pairs(tasks: &BTreeMap<TaskId, Task>, ids: &[TaskId]) -> Vec<Pair> {
    let mut pairs: Vec<_> = ids.iter().map(|&id| (id, None)).collect();
    let mut later = ids.iter();
    while let Some(&one) = later.next() {
        let others = later.clone().filter(|&&other| !is_after(tasks, one, other));
        pairs.extend(others.map(|&other| (one, Some(other))));
    }
    pairs
}

impl Conflict {
    /// That `pair` has these `files` in conflict. `None` if there are none.
    pub(crate) fn new((task, with): Pair, files: &[String]) -> Option<Self> {
        let named = files.iter().take(MAX_FILES).cloned();
        (!files.is_empty()).then(|| Self {
            task,
            with,
            files: named.collect(),
            more_files: files.len().saturating_sub(MAX_FILES),
        })
    }
}

impl FoundConflicts {
    /// What a look that began `now` says if it could not even begin to compare.
    pub(crate) fn failed(now: SystemTime, why: String) -> Self {
        Self {
            looked_at: Some(now),
            not_known: vec![NotKnown {
                about: About::Project,
                why,
            }],
            ..Self::default()
        }
    }

    /// What is known about the conflicts of the task `id` now, or `None` if it has nothing that is
    /// not merged. `tasks` are those of the project.
    ///
    /// Only what still holds is claimed: a task that was merged or dropped since conflicts with
    /// nothing, and nobody knows what one conflicts with that has got another commit since.
    #[must_use]
    pub fn of(&self, id: TaskId, tasks: &BTreeMap<TaskId, Task>) -> Option<TaskConflicts> {
        let task = tasks.get(&id)?;
        if Changes::of(task) == Changes::Nothing {
            return None;
        }
        let others = Others { of: id, tasks };
        let mut with = Vec::new();
        if self.has_looked_at(task) {
            with.extend(self.conflicts.iter().filter_map(|found| {
                let other = match (found.task == id, found.with) {
                    (true, None) => return Some(self.conflict_with(task, None, found)),
                    (true, Some(other)) => other,
                    (false, other) => other.filter(|&other| other == id).map(|_| found.task)?,
                };
                let other = others.get(other).filter(|it| self.has_looked_at(it))?;
                Some(self.conflict_with(task, Some(other), found))
            }));
        }
        with.extend(taken_in::shown(task, tasks, &self.base));
        with.sort_by_key(|with| with.task.as_ref().map(|other| other.id));
        Some(TaskConflicts {
            looked_at: self.looked_at,
            not_known: self.why_not_known(task, &others),
            with,
        })
    }

    /// The same of every task that has something.
    pub(crate) fn of_all(&self, tasks: &BTreeMap<TaskId, Task>) -> BTreeMap<TaskId, TaskConflicts> {
        let known = tasks
            .keys()
            .filter_map(|&id| Some((id, self.of(id, tasks)?)));
        known.collect()
    }

    /// Why nobody knows whether `task` conflicts with something else among the `others` and the
    /// base branch. `None` if that is known.
    fn why_not_known(&self, task: &Task, others: &Others<'_>) -> Option<String> {
        if self.looked_at.is_none() {
            return Some("Nook has not looked since its daemon started".to_owned());
        }
        let mut failed = self.not_known.iter();
        if let Some(why) = failed.find_map(|it| it.said_to(task.id, others)) {
            return Some(why);
        }
        if !self.has_looked_at(task) {
            return Some("Nook has not looked at its last changes yet".to_owned());
        }
        // Asked first, because whether one comes after the other takes the longest to find out.
        let unseen = { others.tasks.values() }.filter(|other| {
            // A new task whose agent has just begun has changed nothing yet.
            let is_new = other.state == TaskState::Running && other.commit.is_none();
            !is_new && !self.has_looked_at(other)
        });
        let other = { unseen }
            .find_map(|other| others.get(other.id))
            .map(|other| other.id)?;
        Some(format!(
            "Nook has not looked at the last changes of task {other} yet"
        ))
    }

    /// Whether what was found is about the changes that `task` has now. Those of an agent count as
    /// the same until the next look, also right after it has ended.
    fn has_looked_at(&self, task: &Task) -> bool {
        let looked = self.tasks.binary_search_by_key(&task.id, |it| it.task);
        let Ok(looked) = looked.map(|at| &self.tasks[at]) else {
            return false;
        };
        match (&looked.commit, last_commit(task)) {
            (Some(looked), Some(commit)) => looked == commit,
            _ => true,
        }
    }

    fn conflict_with(&self, task: &Task, other: Option<&Task>, found: &Conflict) -> ConflictWith {
        ConflictWith {
            base: self.base.clone(),
            comes: match other {
                Some(_) => Comes::AfterAMerge,
                None => comes_from_base(task),
            },
            task: other.map(OtherTask::of),
            files: found.files.clone(),
            more_files: found.more_files,
            turned: None,
        }
    }
}

/// The tasks that can conflict with the task `of`.
struct Others<'a> {
    of: TaskId,
    /// All tasks of the project.
    tasks: &'a BTreeMap<TaskId, Task>,
}

impl<'a> Others<'a> {
    /// The task `id`, if it is one of them.
    fn get(&self, id: TaskId) -> Option<&'a Task> {
        let has_changes = |task: &&Task| Changes::of(task) != Changes::Nothing;
        let task = self.tasks.get(&id).filter(has_changes)?;
        // Nobody needs an own case for `of`, which comes after itself.
        (!is_after(self.tasks, self.of, id)).then_some(task)
    }
}

impl NotKnown {
    /// What it says to somebody who asks about the task `id`, if it is about that and one of
    /// `others` or the base branch.
    fn said_to(&self, id: TaskId, others: &Others<'_>) -> Option<String> {
        let about = match self.about {
            About::Project => None,
            About::Task(task) | About::Base(task) if task == id => None,
            About::Tasks(one, other) if other == id => Some(one),
            About::Tasks(one, other) if one == id => Some(other),
            About::Task(other) => Some(other),
            About::Base(_) | About::Tasks(..) => return None,
        };
        match about {
            None => Some(self.why.clone()),
            Some(other) => {
                others.get(other)?;
                Some(format!("task {other}: {}", self.why))
            }
        }
    }
}

/// When the conflict of `task` with the base branch has to be solved.
fn comes_from_base(task: &Task) -> Comes {
    let is_with_base = |conflict: &UpdateConflict| conflict.base.is_some();
    if task.solves_conflict_with().is_some_and(is_with_base) {
        return Comes::BeingSolved;
    }
    if matches!(task.state, TaskState::Preparing | TaskState::Running) {
        return Comes::AfterTheAgent;
    }
    let problems = task.pull_request_problems();
    let is_conflict = |problem: &Problem| matches!(problem, Problem::Conflict(_));
    let is_found =
        task.base_conflict().is_some_and(is_with_base) || problems.iter().any(is_conflict);
    if is_found && task.can_be_fixed() {
        Comes::Now
    } else {
        Comes::AfterAnotherRun
    }
}

impl TaskConflicts {
    /// The hint on a card, such as `conflicts with 23 and 25`. `None` if no conflict is known. Of the
    /// tasks, only those count with which the conflict is still to come: one that was taken in is
    /// solved, or the card says more about it.
    #[must_use]
    pub fn hint(&self) -> Option<String> {
        let base = self.with.iter().filter(|with| with.task.is_none());
        let base = base.map(|with| with.base.clone());
        let to_come = { self.with.iter() }.filter(|with| with.comes == Comes::AfterAMerge);
        let tasks = to_come.filter_map(|with| with.task.as_ref());
        let mut tasks: Vec<_> = tasks.map(|other| other.id.to_string()).collect();
        if tasks.len() > 2 {
            tasks = vec![format!("{} tasks", tasks.len())];
        }
        let names: Vec<_> = base.chain(tasks).collect();
        let (last, first) = names.split_last()?;
        Some(if first.is_empty() {
            format!("conflicts with {last}")
        } else {
            format!("conflicts with {} and {last}", first.join(", "))
        })
    }
}

#[cfg(test)]
mod tests;
