//! Keeping a task in step with the earlier ones whose changes it started from.
//!
//! An earlier task can get another commit after the later one has started. The later one
//! goes on, and [`Earlier`] tells what its branch has and what the earlier task has now.
//! Like what holds a task back, that is not recorded: it comes from the other tasks.
//!
//! An [`Update`] moves the branch to the newer changes, as if it had started from them. The
//! new start is found as for a task that starts now, see [`crate::start`]. If it was not made
//! on top of the old one, Nook makes a commit with the files of the new start and both as its
//! parents. So git takes the old start as what a merge of it and the branch have in common,
//! and what was only in the old start goes away.

pub(crate) mod event;

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::bases::{Bases, heads, is_ancestor};
use crate::git::git;
use crate::start::{commit_tree, merge};
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;
use event::{BuiltOn, Taken, Update};

/// An earlier task whose changes the branch of a task has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    pub task: TaskId,
    /// Its commit that the branch has. Once a person approves the task, it is the one that
    /// the earlier task had then, because they decided that the task is right with it.
    pub had: Option<String>,
    /// Its commit now, or `None` if it has changed nothing.
    pub now: Option<String>,
}

impl Earlier {
    /// Whether it has another commit than the one that is known.
    #[must_use]
    pub fn has_changed(&self) -> bool {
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
        }
    }
}

impl Task {
    /// The earlier tasks that have another commit than the one that this task has.
    pub fn changed_earlier(&self) -> impl Iterator<Item = &Earlier> {
        self.earlier.iter().filter(|earlier| earlier.has_changed())
    }

    /// Whether an earlier task has changed since, so that a person has to look at the task.
    #[must_use]
    pub fn is_behind(&self) -> bool {
        self.changed_earlier().next().is_some()
    }

    /// How an earlier task changed, if one did, and the task has ended but is not closed.
    /// `None` if the reason of the state says it already, because the last run found it.
    #[must_use]
    pub fn about_earlier(&self) -> Option<String> {
        let is_open = self.state.is_finished() && !self.state.is_closed();
        { self.changed_earlier().next() }
            .map(Earlier::change)
            .filter(|about| is_open && !self.reason.contains(about))
    }
}

/// Finds out for each of `tasks` what the earlier ones that it has the changes of are now.
pub(crate) fn look(tasks: &mut BTreeMap<TaskId, Task>) {
    let now: BTreeMap<_, _> = { tasks.values() }
        .map(|task| (task.id, task.commit.clone()))
        .collect();
    for earlier in tasks.values_mut().flat_map(|task| &mut task.earlier) {
        if let Some(commit) = now.get(&earlier.task) {
            earlier.now.clone_from(commit);
        }
    }
}

/// What the branch of `task` is built on by now, if it has got newer changes of the earlier
/// tasks since `start`. That is so after an update, and if an agent merged them, also if that
/// merge is not committed yet.
pub(crate) fn taken_since(
    git: &TaskGit,
    task: &Task,
    history: &History,
    start: &str,
) -> Result<Option<BuiltOn>, Error> {
    let heads = heads(git)?;
    let has = |commit: &str| {
        for head in &heads {
            let is_in = ["merge-base", "--is-ancestor", commit, head];
            if git.git(is_in).succeeds()? {
                return Ok::<_, Error>(true);
            }
        }
        Ok(false)
    };
    if let Some(update) = &history.update
        && has(&update.built_on.start)?
    {
        return Ok(Some(update.built_on.clone()));
    }
    let mut starts = Bases::default();
    let mut of = Vec::new();
    for earlier in &task.earlier {
        let mut commit = earlier.had.clone();
        if let Some(now) = earlier.now.as_ref().filter(|_| earlier.has_changed())
            && has(now)?
        {
            commit = Some(now.clone());
            starts.add(commit.clone());
        }
        let task = earlier.task;
        of.push(Taken { task, commit });
    }
    if starts == Bases::default() {
        return Ok(None);
    }
    Ok(Some(BuiltOn {
        start: starts.merged(git, start)?,
        of,
        from_github: None,
    }))
}

/// Merges the changes in `built_on`, where the task `id` would start now, into its `commit`,
/// whose changes are compared with `old`. No branch moves. Returns `None` if the commit has
/// them all.
///
/// # Errors
///
/// Fails if they conflict with those of the task, and if git fails.
pub(crate) fn update(
    repo: &Path,
    id: TaskId,
    mut built_on: BuiltOn,
    commit: &str,
    old: &str,
) -> Result<Option<Update>, Error> {
    let tree = |commit: &str| {
        let tree = format!("{commit}^{{tree}}");
        let tree = git(repo, ["rev-parse", "--verify", &tree]).text()?;
        Ok::<_, Error>(tree.trim().to_owned())
    };
    let new = built_on.start.clone();
    let is_on_top = is_ancestor(repo, old, &new)?;
    let new_tree = tree(&new)?;
    if is_ancestor(repo, &new, commit)? && (is_on_top || new_tree == tree(old)?) {
        return Ok(None);
    }
    if !is_on_top {
        built_on.start = commit_tree(repo, id, &new_tree, [&new, old])?;
    }
    let merged = merge(repo, commit, &built_on.start)?;
    if !merged.files.is_empty() {
        let tasks = { built_on.of.iter() }.map(|of| format!("task {}", of.task));
        return Err(Error::other(format!(
            "the last changes of {} conflict with those of task {id} in {}, so it was not \
             updated",
            tasks.collect::<Vec<_>>().join(" and "),
            merged.files.join(", ")
        )));
    }
    let parents = [commit, built_on.start.as_str()];
    Ok(Some(Update {
        commit: commit.to_owned(),
        merged: commit_tree(repo, id, &merged.tree, parents)?,
        built_on,
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nook_test_support::{TempHome, TestRepo};

    use super::event::{BuiltOn, Taken, Update};
    use super::{Earlier, look, taken_since, update};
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
            repo.git(&["config", "user.name", "Dev"]);
            repo.git(&["config", "user.email", "dev@example.com"]);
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
            taken_since(&self.git(), task, history, &self.first).unwrap()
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

        fn update(&self, start: &str, commit: &str, old: &str) -> Option<Update> {
            update(self.repo.path(), id(2), self.built_on(start), commit, old).unwrap()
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
        history.update = Some(made.clone());
        let task = later(TaskState::Verifying, vec![]);

        assert_eq!(repo.taken(&task, &history), None);
        repo.repo.git(&["merge", "-q", "--ff-only", &made.merged]);
        assert_eq!(repo.taken(&task, &history), Some(made.built_on));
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
    fn an_update_that_conflicts_is_refused() {
        let repo = Fixture::new();
        let mine = repo.task("code", "ours\n");
        let mut built_on = repo.built_on(&repo.second);
        built_on.of.push(Taken {
            task: id(3),
            commit: None,
        });

        let refused = update(repo.repo.path(), id(2), built_on, &mine, &repo.first);

        let says = "the last changes of task 1 and task 3 conflict with those of task 2 in code, \
                    so it was not updated";
        assert_eq!(refused.unwrap_err().to_string(), says);
    }
}
