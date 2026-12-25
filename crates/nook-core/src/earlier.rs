//! Keeping a task in step with the earlier ones whose changes it started from.
//!
//! An earlier task can get another commit after the later one has started. The later one
//! goes on, and [`Earlier`] tells what its branch has and what the earlier task has now.
//! Like what holds a task back, that is not recorded: it comes from the other tasks.
//!
//! An [`Update`] moves the branch to the newer changes, as if it had started from them. The
//! new start is found as for a task that starts now, see [`crate::start`]. If it was not made
//! on top of the old one, for example after a squash, Nook makes a commit with the files of
//! the new start and both as its parents. So git takes the old start as what a merge of it
//! and the branch have in common, and what was only in the old start goes away. The same
//! commit is what an agent merges if there is a conflict.
//!
//! The pull request of the later task waits for the merge of the earlier ones, because until
//! then it would show their changes too, see [`Task::too_early`].

pub(crate) mod event;
pub(crate) mod taken;

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::bases::is_ancestor;
use crate::git::git;
use crate::pull_request::{PullRequestState, Push, fetch, lacks_commit};
use crate::recheck;
use crate::start::{commit_tree, merge};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use event::{BuiltOn, Taken, Update, UpdateConflict};
use taken::keeps_changes_of;

/// An earlier task whose changes the branch of a task has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    pub task: TaskId,
    /// Its commit that the branch has. Once a person approves the task, it is the one that
    /// the earlier task had then, because they decided that the task is right with it.
    pub had: Option<String>,
    /// Its commit now, or `None` if it has changed nothing.
    pub now: Option<String>,
    /// The state that it was closed in, if it was. It is Merged only once GitHub has named the
    /// commit of the base branch that has the changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<TaskState>,
}

impl Earlier {
    /// Whether its pull request was merged.
    #[must_use]
    pub(crate) fn is_merged(&self) -> bool {
        self.closed == Some(TaskState::Merged)
    }

    /// Whether it has another commit than the one that is known.
    #[must_use]
    pub(crate) fn has_changed(&self) -> bool {
        self.now != self.had
    }

    /// Says how it changed, and names both commits.
    #[must_use]
    pub fn change(&self) -> String {
        let short = |commit: &Option<String>| match commit {
            Some(commit) => format!("commit {}", commit.get(..8).unwrap_or(commit)),
            None => "no changes".to_owned(),
        };
        format!(
            "task {} has {} now, and this one has its {}",
            self.task,
            short(&self.now),
            short(&self.had)
        )
    }
}

impl From<Taken> for Earlier {
    fn from(taken: Taken) -> Self {
        Self {
            task: taken.task,
            now: taken.commit.clone(),
            had: taken.commit,
            closed: None,
        }
    }
}

impl Task {
    /// The earlier tasks that have another commit than the one that this task has.
    pub(crate) fn changed_earlier(&self) -> impl Iterator<Item = &Earlier> {
        self.earlier.iter().filter(|earlier| earlier.has_changed())
    }

    /// Whether an earlier task has changed since, so that a person has to look at the task.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.changed_earlier().next().is_some() || self.update_conflict.is_some()
    }

    /// Whether the user has to bring new changes of an earlier task in: it has changed since, or
    /// Nook could not update the task after the merge and does not try that again.
    #[must_use]
    pub fn needs_update(&self) -> bool {
        self.is_behind() || { self.push_failed.as_ref() }.is_some_and(|failed| failed.in_update)
    }

    /// Whether an update can bring something in. After a squash only git can tell, so the
    /// merge of an earlier task is enough as long as there is no pull request.
    #[must_use]
    pub fn may_need_update(&self) -> bool {
        let is_merged = self.earlier.iter().any(Earlier::is_merged);
        self.is_behind() || is_merged && self.pull_request.is_none()
    }

    /// Why it is too early for a pull request of the task, if it is. One that is open
    /// already does not wait for a merge.
    #[must_use]
    pub fn too_early(&self) -> Option<String> {
        if let Some(changed) = self.changed_earlier().next() {
            return Some(changed.change());
        }
        if let Some(conflict) = &self.update_conflict {
            return Some(format!(
                "the last changes of {} conflict in {}",
                conflict.built_on.tasks(),
                conflict.files.join(", ")
            ));
        }
        let status = self.pull_request_status.as_ref();
        let is_open = status.map_or(self.pull_request.is_some(), |status| {
            status.state == PullRequestState::Open
        });
        if is_open {
            return None;
        }
        // One without a commit has nothing that could be merged.
        let waits_for: Vec<_> = { self.earlier.iter() }
            .filter(|earlier| !earlier.is_merged() && earlier.now.is_some())
            .map(|earlier| match earlier.closed {
                Some(state) => format!("task {} ({state})", earlier.task),
                None => format!("task {}", earlier.task),
            })
            .collect();
        (!waits_for.is_empty())
            .then(|| format!("it waits for the merge of {}", waits_for.join(" and ")))
    }

    /// What the user has to know about the earlier tasks, if the task has ended but is not
    /// closed: that one has changed since, or that the pull request waits for them. `None` if
    /// the reason of the state says it already, because the last run found it.
    #[must_use]
    pub fn about_earlier(&self) -> Option<String> {
        let is_open = self.state.is_finished() && !self.state.is_closed();
        { self.too_early() }
            .filter(|_| is_open && (self.is_behind() || lacks_commit(self)))
            .filter(|about| !self.reason.contains(about))
    }

    /// What is recorded about the changes of the earlier tasks that the branch has since `start`.
    pub(crate) fn built_on(&self, start: &str) -> BuiltOn {
        let of = { self.earlier.iter() }.map(|earlier| Taken {
            task: earlier.task,
            commit: earlier.had.clone(),
        });
        BuiltOn {
            start: start.to_owned(),
            of: of.collect(),
            from_github: None,
        }
    }

    /// Forgets a conflict with another commit of an earlier task than it has now.
    fn leave_old_conflict(&mut self) {
        let earlier = &self.earlier;
        let is_now =
            |of: &Taken| { earlier.iter() }.any(|it| (it.task, &it.now) == (of.task, &of.commit));
        self.update_conflict
            .take_if(|conflict| !conflict.built_on.of.iter().all(is_now));
    }
}

/// Finds out for each of `tasks` what the earlier ones that it has the changes of are now.
pub(crate) fn look(tasks: &mut BTreeMap<TaskId, Task>) {
    // Only those that another one started from, because this runs for almost every event.
    let now: BTreeMap<_, _> = { tasks.values() }
        .flat_map(|task| &task.earlier)
        .filter_map(|earlier| tasks.get(&earlier.task))
        .map(|task| (task.id, (task.commit.clone(), closed(task))))
        .collect();
    for task in tasks.values_mut() {
        for earlier in &mut task.earlier {
            if let Some((commit, closed)) = now.get(&earlier.task) {
                earlier.now.clone_from(commit);
                earlier.closed = *closed;
            }
        }
        task.leave_old_conflict();
    }
}

/// The state that `task` was closed in, see [`Earlier::closed`].
fn closed(task: &Task) -> Option<TaskState> {
    let status = task.pull_request_status.as_ref();
    let is_known = status.is_some_and(|status| status.state == PullRequestState::Merged);
    Some(task.state).filter(|state| match state {
        TaskState::Merged => is_known,
        state => state.is_closed(),
    })
}

/// What a merge of newer changes into the commit of a task gives.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Merged {
    /// The commit has all of them, and that is recorded.
    Nothing,
    /// The merge is the commit itself if it has all of them, but another start is recorded.
    To(Update),
    Conflict(UpdateConflict),
}

/// Merges the changes in `built_on`, where the task `id` would start now, into its `commit`,
/// which is recorded to be built on `recorded`. No branch moves.
///
/// # Errors
///
/// Fails if git fails.
pub(crate) fn update(
    repo: &Path,
    id: TaskId,
    mut built_on: BuiltOn,
    commit: &str,
    recorded: &BuiltOn,
) -> Result<Merged, Error> {
    let old = recorded.start.as_str();
    let tree = |commit: &str| {
        let tree = format!("{commit}^{{tree}}");
        let tree = git(repo, ["rev-parse", "--verify", &tree]).text()?;
        Ok::<_, Error>(tree.trim().to_owned())
    };
    let new = built_on.start.clone();
    let is_on_top = is_ancestor(repo, old, &new)?;
    let new_tree = tree(&new)?;
    if is_ancestor(repo, &new, commit)? && (is_on_top || new_tree == tree(old)?) {
        if built_on.of == recorded.of {
            return Ok(Merged::Nothing);
        }
        // The agent merged them before the earlier task had them as its commit.
        if !is_on_top {
            old.clone_into(&mut built_on.start);
        }
        ensure_kept(repo, id, &built_on, recorded)?;
        return Ok(Merged::To(Update {
            commit: commit.to_owned(),
            merged: commit.to_owned(),
            built_on,
        }));
    }
    if !is_on_top {
        built_on.start = commit_tree(repo, id, &new_tree, [&new, old])?;
    }
    let merged = merge(repo, commit, &built_on.start)?;
    if !merged.files.is_empty() {
        return Ok(Merged::Conflict(UpdateConflict {
            commit: commit.to_owned(),
            built_on,
            files: merged.files,
        }));
    }
    let parents = [commit, built_on.start.as_str()];
    Ok(Merged::To(Update {
        commit: commit.to_owned(),
        merged: commit_tree(repo, id, &merged.tree, parents)?,
        built_on,
    }))
}

/// Fails if the start of `built_on` has a commit of an earlier task that is not `recorded` for the
/// task `id`, but not its changes. Git merges no commit a second time, so an update cannot bring
/// them back.
fn ensure_kept(
    repo: &Path,
    id: TaskId,
    built_on: &BuiltOn,
    recorded: &BuiltOn,
) -> Result<(), Error> {
    for taken in &built_on.of {
        let before = { recorded.of.iter() }.find(|it| it.task == taken.task);
        let before = before.and_then(|before| before.commit.as_deref());
        let Some(commit) = { taken.commit.as_deref() }.filter(|now| Some(*now) != before) else {
            continue;
        };
        // After a squash, the start has the changes and not the commit.
        if is_ancestor(repo, commit, &built_on.start)?
            && !keeps_changes_of(repo, &built_on.start, commit, before)?
        {
            let earlier = taken.task;
            return Err(Error::other(format!(
                "task {id} has the last commit of task {earlier}, but an update took its changes \
                 away before, and Git does not merge them again; commit them anew in task {earlier}"
            )));
        }
    }
    Ok(())
}

impl Push<'_> {
    /// Whether the pull request would show changes of an earlier task that was merged as its
    /// own: the base branch on GitHub has them, but not the commit on which the branch is
    /// built. That is so after a squash and a rebase.
    pub(crate) fn shows_others(&self, store: &EventStore) -> Result<bool, Error> {
        let task = store.task(self.id)?;
        for earlier in task.earlier.iter().filter(|earlier| earlier.is_merged()) {
            let status = store.task(earlier.task)?.pull_request_status;
            let status = status.filter(|status| status.base == self.base);
            let Some(named) = status.and_then(|status| status.base_commit) else {
                continue;
            };
            fetch(self.repo, self.environment, &named)?;
            let history = store.history(self.id)?;
            let (commit, changes) = recheck::verified(self.id, &history)?;
            let has_only_its_own = is_ancestor(self.repo, &named, commit)?
                || is_ancestor(self.repo, &changes.base_commit, &named)?;
            if !has_only_its_own {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nook_test_support::{TempHome, TestRepo};

    use super::event::samples::sample_conflict;
    use super::event::{BuiltOn, Taken, Update, UpdateConflict};
    use super::taken::taken_since;
    use super::{Earlier, Merged, look, update};
    use crate::event::PushFailed;
    use crate::pull_request::event::samples::{sample_pull_request, sample_status};
    use crate::pull_request::{PullRequestState, PullRequestStatus};
    use crate::task::history::History;
    use crate::task::samples::task;
    use crate::task::{Task, TaskId, TaskState};
    use crate::task_git::TaskGit;

    fn id(number: u64) -> TaskId {
        TaskId::new(number).unwrap()
    }

    fn earlier(number: u64, had: Option<&str>, now: Option<&str>) -> Earlier {
        Earlier {
            task: id(number),
            had: had.map(str::to_owned),
            now: now.map(str::to_owned),
            closed: None,
        }
    }

    /// The task `number`, which has not changed and was closed in this state, if it was.
    fn closed(number: u64, closed: Option<TaskState>) -> Earlier {
        Earlier {
            closed,
            ..earlier(number, Some("c1"), Some("c1"))
        }
    }

    fn status(state: PullRequestState) -> PullRequestStatus {
        PullRequestStatus {
            state,
            ..sample_status()
        }
    }

    /// Task 2 in `state`, which has the changes of `earlier`.
    fn later(state: TaskState, earlier: Vec<Earlier>) -> Task {
        Task {
            id: id(2),
            earlier,
            reason: "every check passed".to_owned(),
            ..task(state)
        }
    }

    #[test]
    fn a_change_names_both_commits_short() {
        let said = |had, now| earlier(1, had, now).change();

        assert_eq!(
            said(Some("c1c1c1c1c1"), Some("c2")),
            "task 1 has commit c2 now, and this one has its commit c1c1c1c1"
        );
        assert_eq!(
            said(None, Some("c2c2c2c2c2")),
            "task 1 has commit c2c2c2c2 now, and this one has its no changes"
        );
    }

    #[test]
    fn a_task_is_behind_only_while_an_earlier_one_has_another_commit() {
        let same = earlier(1, Some("c1"), Some("c1"));
        let none = earlier(3, None, None);
        let changed = earlier(4, Some("c4"), None);

        assert!(!later(TaskState::Passed, Vec::new()).is_behind());
        assert!(!later(TaskState::Passed, vec![same.clone(), none.clone()]).is_behind());
        let task = later(TaskState::Passed, vec![same, none, changed]);
        assert!(task.is_behind());
        let found: Vec<_> = task.changed_earlier().map(|it| it.task).collect();
        assert_eq!(found, [id(4)]);
        let conflicts = Task {
            update_conflict: Some(Box::new(sample_conflict())),
            ..later(TaskState::Passed, vec![earlier(1, Some("c1"), Some("c1"))])
        };
        assert!(conflicts.is_behind());
    }

    #[test]
    fn a_task_needs_an_update_after_a_change_and_if_nook_could_not_make_one() {
        let failed = |in_update| Task {
            push_failed: Some(PushFailed {
                commit: "c1".to_owned(),
                detail: "git merge failed".to_owned(),
                in_update,
            }),
            ..later(TaskState::Passed, vec![closed(1, None)])
        };
        let changed = later(TaskState::Passed, vec![earlier(1, Some("c1"), Some("c2"))]);
        assert!(changed.needs_update());
        assert!(failed(true).needs_update());
        assert!(!failed(false).needs_update());
        assert!(!later(TaskState::Passed, vec![closed(1, None)]).needs_update());
    }

    #[test]
    fn an_update_can_bring_in_a_change_or_a_merge_but_not_a_merge_after_the_push() {
        let task = |earlier| later(TaskState::Passed, vec![earlier]);
        let pushed = |earlier| Task {
            pull_request: Some(sample_pull_request()),
            ..task(earlier)
        };
        let merged = || closed(1, Some(TaskState::Merged));
        let changed = || earlier(1, Some("c1"), Some("c2"));

        assert!(!task(closed(1, None)).may_need_update());
        assert!(!task(closed(1, Some(TaskState::Dropped))).may_need_update());
        assert!(task(merged()).may_need_update());
        assert!(!pushed(merged()).may_need_update());
        assert!(task(changed()).may_need_update());
        assert!(pushed(changed()).may_need_update());
    }

    #[test]
    fn a_pull_request_waits_for_every_earlier_task_that_is_not_merged() {
        let too_early = |earlier| later(TaskState::Passed, earlier).too_early();
        let merged = || closed(1, Some(TaskState::Merged));

        assert_eq!(too_early(Vec::new()), None);
        assert_eq!(too_early(vec![merged()]), None);
        // Nothing of it is ever merged.
        assert_eq!(too_early(vec![merged(), earlier(3, None, None)]), None);
        for (earlier, says) in [
            (
                vec![merged(), closed(3, None)],
                "it waits for the merge of task 3",
            ),
            (
                vec![closed(1, None), closed(3, Some(TaskState::Dropped))],
                "it waits for the merge of task 1 and task 3 (dropped)",
            ),
        ] {
            assert_eq!(too_early(earlier).as_deref(), Some(says));
        }
    }

    #[test]
    fn an_open_pull_request_waits_for_a_change_but_not_for_a_merge() {
        let task = |earlier, status| Task {
            pull_request: Some(sample_pull_request()),
            pull_request_status: status,
            ..later(TaskState::Passed, vec![earlier])
        };
        let waits = Some("it waits for the merge of task 1".to_owned());
        for (status, expected) in [
            (None, None),
            (Some(status(PullRequestState::Open)), None),
            (Some(status(PullRequestState::Closed)), waits),
        ] {
            assert_eq!(task(closed(1, None), status).too_early(), expected);
        }
        let changed = task(
            earlier(1, Some("c1"), Some("c2")),
            Some(status(PullRequestState::Open)),
        );
        let says = "task 1 has commit c2 now, and this one has its commit c1";
        assert_eq!(changed.too_early().as_deref(), Some(says));
        let conflicts = Task {
            update_conflict: Some(Box::new(sample_conflict())),
            ..task(closed(1, None), Some(status(PullRequestState::Open)))
        };
        let says = "the last changes of task 1 conflict in src/lib.rs";
        assert_eq!(conflicts.too_early().as_deref(), Some(says));
    }

    #[test]
    fn a_task_says_that_its_pull_request_waits_only_if_one_would_open() {
        let task = |state| Task {
            commit: Some("c2".to_owned()),
            ..later(state, vec![closed(1, None)])
        };
        let waits = Some("it waits for the merge of task 1".to_owned());
        assert_eq!(task(TaskState::Passed).about_earlier(), waits);
        assert_eq!(task(TaskState::NeedsReview).about_earlier(), None);
        let failed = PushFailed {
            commit: "c2".to_owned(),
            detail: "no remote".to_owned(),
            in_update: false,
        };
        let failed = Task {
            push_failed: Some(failed),
            ..task(TaskState::Passed)
        };
        assert_eq!(failed.about_earlier(), None);
    }

    #[test]
    fn a_task_that_has_ended_says_how_the_first_earlier_one_changed() {
        let changed = || {
            vec![
                earlier(1, Some("c1"), Some("c1")),
                earlier(3, Some("c3"), Some("c4")),
                earlier(5, Some("c5"), Some("c6")),
            ]
        };
        let about = "task 3 has commit c4 now, and this one has its commit c3".to_owned();
        for (state, says) in [
            (TaskState::Passed, true),
            (TaskState::NeedsReview, true),
            (TaskState::Failed, true),
            (TaskState::Error, true),
            (TaskState::Verifying, false),
            (TaskState::Running, false),
            (TaskState::Merged, false),
            (TaskState::Dropped, false),
        ] {
            let task = later(state, changed());
            assert_eq!(task.about_earlier(), says.then(|| about.clone()), "{state}");
        }
        let unchanged = vec![earlier(1, Some("c1"), Some("c1"))];
        assert_eq!(later(TaskState::Passed, unchanged).about_earlier(), None);
        let found = Task {
            reason: format!("signals: {about}"),
            ..later(TaskState::NeedsReview, changed())
        };
        assert_eq!(found.about_earlier(), None);
    }

    #[test]
    fn what_the_earlier_tasks_have_now_is_looked_up_in_the_others() {
        let first = Task {
            commit: Some("c2".to_owned()),
            ..task(TaskState::Passed)
        };
        let both = vec![earlier(1, Some("c1"), Some("c1")), earlier(9, None, None)];
        let mut tasks = BTreeMap::from([(id(1), first), (id(2), later(TaskState::Running, both))]);

        look(&mut tasks);

        let found = &tasks[&id(2)].earlier;
        assert_eq!(found[0], earlier(1, Some("c1"), Some("c2")));
        assert_eq!(
            found[1],
            earlier(9, None, None),
            "it is not one of the tasks"
        );
        let taken = Taken {
            task: id(1),
            commit: Some("c1".to_owned()),
        };
        assert_eq!(Earlier::from(taken), earlier(1, Some("c1"), Some("c1")));
    }

    #[test]
    fn an_earlier_task_is_merged_once_github_named_the_commit_that_has_its_changes() {
        use PullRequestState::{Merged, Open};
        for (state, on_github, expected) in [
            (TaskState::Passed, None, None),
            (TaskState::Passed, Some(Merged), None),
            (TaskState::Merged, Some(Open), None),
            (TaskState::Merged, Some(Merged), Some(TaskState::Merged)),
            (TaskState::Dropped, None, Some(TaskState::Dropped)),
            (TaskState::Cleaned, Some(Open), Some(TaskState::Cleaned)),
        ] {
            let first = Task {
                commit: Some("c1".to_owned()),
                pull_request_status: on_github.map(status),
                ..task(state)
            };
            let second = later(TaskState::Passed, vec![closed(1, None)]);
            let mut tasks = BTreeMap::from([(id(1), first), (id(2), second)]);

            look(&mut tasks);

            assert_eq!(tasks[&id(2)].earlier[0].closed, expected, "{state}");
        }
    }

    #[test]
    fn a_conflict_is_known_as_long_as_every_earlier_task_has_the_commit_that_it_is_with() {
        let mut conflict = sample_conflict();
        conflict.built_on.of.push(Taken {
            task: id(3),
            commit: None,
        });
        for (commit, is_known) in [("c2", true), ("c3", false)] {
            let first = Task {
                commit: Some(commit.to_owned()),
                ..task(TaskState::Passed)
            };
            let both = vec![earlier(1, Some("c1"), Some("c2")), earlier(3, None, None)];
            let second = Task {
                update_conflict: Some(Box::new(conflict.clone())),
                ..later(TaskState::Passed, both)
            };
            let mut tasks = BTreeMap::from([(id(1), first), (id(2), second)]);

            look(&mut tasks);

            let found = tasks[&id(2)].update_conflict.is_some();
            assert_eq!(found, is_known, "{commit}");
        }
    }

    /// A repository with the commit `base` on `main`, `first` of task 1 on top of it, and
    /// `second`, which task 1 has now, on top of that. HEAD is at `first`.
    struct Fixture {
        home: TempHome,
        repo: TestRepo,
        base: String,
        first: String,
        second: String,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            // An update makes a merge commit, which needs an author, also where Git has none.
            repo.set_user();
            let base = repo.write("code", "mine\n").commit("base");
            let first = repo.write("first", "1\n").commit("task 1");
            let second = repo.write("code", "better\n").commit("task 1 again");
            repo.git(&["checkout", "-q", &first]);
            Self {
                home,
                repo,
                base,
                first,
                second,
            }
        }

        /// The commit of task 2, which adds `file` on top of `first`.
        fn task(&self, file: &str, text: &str) -> String {
            self.repo
                .git(&["checkout", "-q", "-B", "nook/2", &self.first]);
            self.repo.write(file, text).commit("task 2")
        }

        fn git(&self) -> TaskGit {
            TaskGit::open(self.repo.path(), self.home.path().join("index")).unwrap()
        }

        fn taken(&self, task: &Task, history: &History) -> Option<BuiltOn> {
            let now = { task.earlier.iter() }.map(|it| (it.task, it.now.clone()));
            taken_since(&self.git(), task, &now.collect(), history, &self.first).unwrap()
        }

        fn built_on(&self, start: &str) -> BuiltOn {
            BuiltOn {
                start: start.to_owned(),
                of: vec![Taken {
                    task: id(1),
                    commit: Some(self.second.clone()),
                }],
                from_github: None,
            }
        }

        /// What was made, or `None` if there is nothing to bring in.
        fn update(&self, start: &str, commit: &str, old: &str) -> Option<Update> {
            self.update_from(start, commit, &self.built_on(old))
        }

        /// The same for a task that is recorded to be built on `recorded`.
        fn update_from(&self, start: &str, commit: &str, recorded: &BuiltOn) -> Option<Update> {
            let built_on = self.built_on(start);
            match update(self.repo.path(), id(2), built_on, commit, recorded).unwrap() {
                Merged::To(update) => Some(update),
                Merged::Nothing => None,
                Merged::Conflict(conflict) => panic!("{conflict:?}"),
            }
        }

        fn show(&self, commit: &str, args: &[&str]) -> String {
            let mut show = vec!["show", "-s", "--format=%P"];
            show.extend(args);
            show.push(commit);
            self.repo.git(&show)
        }

        fn files(&self, commit: &str) -> String {
            self.repo.git(&["ls-tree", "--name-only", commit])
        }

        fn file(&self, commit: &str, path: &str) -> String {
            self.repo.git(&["show", &format!("{commit}:{path}")])
        }
    }

    #[test]
    fn a_branch_has_taken_newer_changes_only_once_it_has_them() {
        let repo = Fixture::new();
        repo.task("added", "x\n");
        let history = History::default();
        let first = || earlier(1, Some(&repo.first), Some(&repo.first));
        let changed = || earlier(1, Some(&repo.first), Some(&repo.second));
        let other = earlier(3, Some(&repo.base), Some(&repo.base));
        let behind = later(TaskState::Running, vec![changed(), other.clone()]);

        assert_eq!(
            repo.taken(&later(TaskState::Running, vec![first()]), &history),
            None
        );
        assert_eq!(repo.taken(&behind, &history), None);

        repo.repo.git(&["merge", "-q", "--no-commit", &repo.second]);
        let has = |commit: &String| Taken {
            task: id(1),
            commit: Some(commit.clone()),
        };
        let expected = BuiltOn {
            start: repo.second.clone(),
            of: vec![
                has(&repo.second),
                Taken {
                    task: id(3),
                    commit: Some(repo.base.clone()),
                },
            ],
            from_github: None,
        };
        assert_eq!(repo.taken(&behind, &history), Some(expected.clone()));
        repo.repo.git(&["commit", "-q", "-m", "merge"]);
        assert_eq!(repo.taken(&behind, &history), Some(expected));
        // Once a person approved the task with it, it is what the branch started from.
        assert_eq!(
            repo.taken(&later(TaskState::Passed, vec![first()]), &history),
            None
        );
    }

    #[test]
    fn a_branch_has_taken_an_update_once_it_has_its_start() {
        let repo = Fixture::new();
        let mine = repo.task("added", "x\n");
        let made = repo.update(&repo.second, &mine, &repo.first).unwrap();
        let mut history = History::default();
        history.offered = vec![made.built_on.clone()];
        let task = later(TaskState::Verifying, vec![]);

        assert_eq!(repo.taken(&task, &history), None);
        repo.repo.git(&["merge", "-q", "--ff-only", &made.merged]);
        assert_eq!(repo.taken(&task, &history), Some(made.built_on));
    }

    /// It counts as long as the task is there, and Git removes what no branch has after weeks.
    #[test]
    fn an_unfinished_update_counts_once_the_branch_has_it_and_may_be_gone() {
        let repo = Fixture::new();
        let mine = repo.task("added", "x\n");
        let made = repo.update(&repo.second, &mine, &repo.first).unwrap();
        let mut gone = made.clone();
        gone.built_on.start = "1".repeat(40);
        let task = later(TaskState::Verifying, vec![]);
        let taken = |update: &Update| {
            let mut history = History::default();
            history.offered = vec![update.built_on.clone()];
            repo.taken(&task, &history)
        };

        assert_eq!(taken(&made), None);
        repo.repo.git(&["merge", "-q", "--ff-only", &made.merged]);
        assert_eq!(taken(&made), Some(made.built_on.clone()));
        assert_eq!(taken(&gone), None);
    }

    /// The update ended in an error, and then an agent merged what the first task has now.
    #[test]
    fn a_newer_commit_counts_and_not_an_unfinished_update_that_is_old() {
        let repo = Fixture::new();
        repo.repo.git(&["checkout", "-q", &repo.second]);
        let third = repo.repo.write("code", "best\n").commit("task 1 again");
        let mine = repo.task("added", "x\n");
        let mut old = repo.update(&repo.second, &mine, &repo.first).unwrap();
        old.built_on.from_github = Some(repo.base.clone());
        let mut history = History::default();
        history.offered = vec![old.built_on.clone()];
        let now = earlier(1, Some(&repo.first), Some(&third));
        let task = later(TaskState::Verifying, vec![now]);

        repo.repo.git(&["merge", "-q", "--ff-only", &old.merged]);
        assert_eq!(repo.taken(&task, &history), Some(old.built_on));
        repo.repo.git(&["merge", "-q", "-m", "newer", &third]);
        let expected = BuiltOn {
            start: third.clone(),
            of: vec![Taken {
                task: id(1),
                commit: Some(third),
            }],
            from_github: Some(repo.base.clone()),
        };
        assert_eq!(repo.taken(&task, &history), Some(expected));
    }

    #[test]
    fn an_update_on_top_of_the_old_start_merges_it_into_the_commit() {
        let repo = Fixture::new();
        let mine = repo.task("added", "x\n");

        let made = repo.update(&repo.second, &mine, &repo.first).unwrap();

        assert_eq!(made.commit, mine);
        assert_eq!(made.built_on, repo.built_on(&repo.second));
        let parents = format!("{mine} {}", repo.second);
        assert_eq!(repo.show(&made.merged, &[]), parents);
        assert_eq!(repo.files(&made.merged), "added\ncode\nfirst");
        assert_eq!(repo.file(&made.merged, "code"), "better");
        let message = repo.show(&made.merged, &["--format=%s"]);
        assert!(message.ends_with("Merge what task 2 needs"), "{message}");
        // The branch has it then.
        assert_eq!(repo.update(&repo.second, &made.merged, &repo.second), None);
        assert_eq!(repo.update(&repo.first, &mine, &repo.first), None);
        assert_eq!(repo.repo.git(&["rev-parse", "nook/2"]), mine);
    }

    /// The agent merged the newer changes before they were the commit of the earlier task.
    #[test]
    fn an_update_that_has_nothing_to_merge_corrects_what_is_recorded() {
        let repo = Fixture::new();
        repo.task("added", "x\n");
        repo.repo
            .git(&["merge", "-q", "-m", "by the agent", &repo.second]);
        let mine = repo.repo.head();
        let mut recorded = repo.built_on(&repo.first);
        recorded.of[0].commit = Some(repo.first.clone());

        let made = repo.update_from(&repo.second, &mine, &recorded).unwrap();
        assert_eq!((&made.commit, &made.merged), (&mine, &mine));
        assert_eq!(made.built_on, repo.built_on(&repo.second));
        assert_eq!(repo.update_from(&repo.second, &mine, &made.built_on), None);

        // The recorded start has the same files, and was not made before this one.
        let tree = format!("{}^{{tree}}", repo.second);
        let commit = ["commit-tree", &tree, "-p", &repo.second, "-m", "same files"];
        recorded.start = repo.repo.git(&commit);
        repo.repo.git(&["merge", "-q", "-m", "it", &recorded.start]);
        let mine = repo.repo.head();
        let made = repo.update_from(&repo.second, &mine, &recorded).unwrap();
        assert_eq!(made.merged, mine);
        assert_eq!(made.built_on, repo.built_on(&recorded.start));
    }

    /// Task 1 undid its last commit, an update took it away, and task 1 brought it back.
    #[test]
    fn an_update_does_not_record_a_commit_whose_changes_were_taken_away() {
        let repo = Fixture::new();
        let tree = format!("{}^{{tree}}", repo.first);
        let (first, second) = (&*repo.first, &*repo.second);
        let commit = [
            "commit-tree",
            &tree,
            "-p",
            first,
            "-p",
            second,
            "-m",
            "undone",
        ];
        let start = repo.repo.git(&commit);
        repo.repo.git(&["checkout", "-q", "--detach", &start]);
        let mine = repo.repo.write("added", "x\n").commit("mine");
        let mut recorded = repo.built_on(&start);
        recorded.of[0].commit = Some(repo.first.clone());

        let built_on = repo.built_on(&start);
        let refused = update(repo.repo.path(), id(2), built_on, &mine, &recorded);

        let says = "task 2 has the last commit of task 1, but an update took its changes away \
                    before, and Git does not merge them again; commit them anew in task 1";
        assert_eq!(refused.unwrap_err().to_string(), says);

        // What was recorded already is no news, also if that of another task is.
        let recorded = repo.built_on(&start);
        let mut built_on = repo.built_on(&start);
        built_on.of.push(Taken {
            task: id(3),
            commit: Some(repo.first.clone()),
        });
        let made = update(repo.repo.path(), id(2), built_on.clone(), &mine, &recorded);
        let Merged::To(made) = made.unwrap() else {
            panic!("the record changes");
        };
        assert_eq!(made.built_on, built_on);
    }

    #[test]
    fn an_update_from_another_start_leaves_out_what_was_only_in_the_old_one() {
        let repo = Fixture::new();
        let mine = repo.task("added", "x\n");
        repo.repo.git(&["checkout", "-q", &repo.base]);
        let other = repo.repo.write("code", "best\n").commit("task 1 anew");

        let made = repo.update(&other, &mine, &repo.first).unwrap();

        let start = &made.built_on.start;
        assert_eq!(repo.show(start, &[]), format!("{other} {}", repo.first));
        assert_eq!(repo.files(start), repo.files(&other));
        assert_eq!(repo.show(&made.merged, &[]), format!("{mine} {start}"));
        assert_eq!(repo.files(&made.merged), "added\ncode");
        assert_eq!(repo.file(&made.merged, "code"), "best");
        // Also then the branch has it once it has the merge.
        assert_eq!(repo.update(&other, &made.merged, start), None);
        assert!(repo.update(&other, &made.merged, &repo.first).is_some());
    }

    #[test]
    fn a_branch_has_the_changes_of_an_update_that_conflicted_once_an_agent_merged_it() {
        let repo = Fixture::new();
        let mine = repo.task("code", "ours\n");
        let mut built_on = repo.built_on(&repo.second);
        built_on.of.push(Taken {
            task: id(3),
            commit: None,
        });
        assert_eq!(built_on.tasks(), "task 1 and task 3");

        let found = update(
            repo.repo.path(),
            id(2),
            built_on.clone(),
            &mine,
            &repo.built_on(&repo.first),
        );

        let conflict = UpdateConflict {
            commit: mine,
            built_on: built_on.clone(),
            files: vec!["code".to_owned()],
        };
        assert_eq!(found.unwrap(), Merged::Conflict(conflict.clone()));
        let mut history = History::default();
        history.offered = vec![conflict.built_on];
        let task = later(TaskState::Running, vec![]);
        assert_eq!(repo.taken(&task, &history), None);
        repo.repo
            .git(&["merge", "-q", "-s", "ours", "-m", "solved", &repo.second]);
        assert_eq!(repo.taken(&task, &history), Some(built_on));
    }
}
