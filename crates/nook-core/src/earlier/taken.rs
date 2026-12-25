//! Which of the recorded starts the branch of a task has, and which commits of the earlier tasks
//! belong to that one.
//!
//! Several starts can be recorded: one for each run that was about to make the branch, and one
//! for each update, whether the branch got it or not. There is one rule for all of them. The
//! [`newest`] start that the branch has counts, with exactly the tasks that were recorded with
//! it. History decides what is newer, and never the order in which the starts were recorded,
//! unless neither of two has the other.
//!
//! An agent can also merge a newer commit of an earlier task by itself. That is the start then,
//! but only if it has everything that the start had. Otherwise no commit has both, and the start
//! stays. Each task is at the newest of its commits whose changes the start has. So a task whose
//! newer commit the branch has and the start does not is still behind, and an update corrects
//! that.

use std::collections::BTreeMap;
use std::path::Path;

use super::event::{BuiltOn, Taken};
use crate::Error;
use crate::bases::{Bases, has_commit, heads, is_ancestor};
use crate::git::git;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::task_git::TaskGit;

/// What the branch of `task` is built on by now, if that is something else than what is recorded:
/// `start` and the earlier tasks of `task`. That is so after an update, and if an agent merged
/// newer changes, also if that merge is not committed yet. `commits` has the commit of every task
/// now.
pub(crate) fn taken_since(
    git: &TaskGit,
    task: &Task,
    commits: &BTreeMap<TaskId, Option<String>>,
    history: &History,
    start: &str,
) -> Result<Option<BuiltOn>, Error> {
    let repo = git.common_dir();
    let heads = git.git(["rev-parse"]).args(heads(git)?).text()?;
    let heads: Vec<&str> = heads.lines().collect();
    let recorded = task.built_on(start);
    let built_on: Vec<_> = std::iter::once(&recorded).chain(&history.offered).collect();
    let starts: Vec<_> = built_on.iter().map(|it| it.start.as_str()).collect();
    // A branch that the agent moved elsewhere has none of them.
    let built_on = built_on[newest(repo, &starts, &heads)?.unwrap_or_default()];

    let now = |taken: &Taken| commits.get(&taken.task).cloned().flatten();
    let mut merged = Bases::default();
    for now in built_on.of.iter().filter_map(now) {
        // One that the start has already may be a commit from before it.
        if is_in(repo, &now, &heads)? && !is_in(repo, &now, &[&built_on.start])? {
            merged.add(Some(now));
        }
    }
    let start = merged.merged(git, &built_on.start)?;
    let mut of = Vec::new();
    for taken in &built_on.of {
        let commit = commit_in(repo, &start, &built_on.start, taken, now(taken))?;
        let task = taken.task;
        of.push(Taken { task, commit });
    }
    let found = BuiltOn {
        start,
        of,
        from_github: built_on.from_github.clone(),
    };
    Ok(Some(found).filter(|found| *found != recorded))
}

/// The commit of a task that `start` has: the one that was `taken` with the start `before`, or
/// the one that the task has `now`, if that is newer.
fn commit_in(
    repo: &Path,
    start: &str,
    before: &str,
    taken: &Taken,
    now: Option<String>,
) -> Result<Option<String>, Error> {
    let Some(now) = now.filter(|now| Some(now) != taken.commit.as_ref()) else {
        return Ok(taken.commit.clone());
    };
    if !is_in(repo, &now, &[start])?
        || !keeps_changes_of(repo, start, &now, taken.commit.as_deref())?
    {
        return Ok(taken.commit.clone());
    }
    let mut known: Vec<&str> = taken.commit.as_deref().into_iter().chain([&*now]).collect();
    // The last one counts if neither was made on top of the other. If the start had both before,
    // it was made with the one that was taken, and the task went back to the other one.
    if is_in(repo, &now, &[before])? {
        known.reverse();
    }
    let newest = newest(repo, &known, &[start])?;
    // After a squash, the start has the changes and no commit of the task.
    Ok(newest.map_or(taken.commit.clone(), |newest| {
        Some(known[newest].to_owned())
    }))
}

/// Whether `start` has the changes of `commit`, which is in its history. That is not so if a merge
/// in between left them out, as an update does that takes away what an earlier task gave up.
/// `before` is a commit of the same task whose changes `start` has, if there is one.
pub(super) fn keeps_changes_of(
    repo: &Path,
    start: &str,
    commit: &str,
    before: Option<&str>,
) -> Result<bool, Error> {
    // With a path, Git follows only the parent of a merge that has the same files as the merge. It
    // leaves out a commit that changed nothing, so the last one that did stands for `commit`.
    let last = git(repo, ["rev-list", "-1", commit, "--", "."]).text()?;
    let kept = git(repo, ["rev-list", start, "--", "."]).text()?;
    if kept.lines().any(|kept| kept == last.trim()) {
        return Ok(true);
    }
    // Git also leaves out a commit whose changes the other parent of a merge had already, such as
    // from a cherry-pick. Then the files that it changed are the same.
    let Some(before) = before else {
        return Ok(false);
    };
    let differing = |one: &str, other: &str| {
        let args = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
        git(repo, args).args([one, other]).entries()
    };
    let changed = differing(before, commit)?;
    let others = differing(commit, start)?;
    Ok(!changed.iter().any(|path| others.contains(path)))
}

/// The place in `commits` of the newest one that one of `heads` has: none of the others that they
/// have was made on top of it. If that is so for several, it is the last of those.
///
/// # Errors
///
/// Fails if git fails.
pub(crate) fn newest(
    repo: &Path,
    commits: &[&str],
    heads: &[&str],
) -> Result<Option<usize>, Error> {
    let mut found = Vec::new();
    for commit in commits {
        if is_in(repo, commit, heads)? {
            found.push(commit);
        }
    }
    if found.is_empty() {
        return Ok(None);
    }
    let newest = git(repo, ["merge-base", "--independent"])
        .args(found)
        .text()?;
    let newest: Vec<&str> = newest.lines().collect();
    Ok(commits.iter().rposition(|commit| newest.contains(commit)))
}

/// Whether one of `heads` has `commit`.
fn is_in(repo: &Path, commit: &str, heads: &[&str]) -> Result<bool, Error> {
    // Git removes a merge that no branch has, such as that of an update long ago.
    if !has_commit(repo, commit)? {
        return Ok(false);
    }
    for head in heads {
        if is_ancestor(repo, commit, head)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::*;
    use crate::earlier::Earlier;
    use crate::task::TaskState;
    use crate::task::samples::task;

    /// A repository in which every commit adds a file.
    struct Fixture {
        home: TempHome,
        repo: TestRepo,
        base: String,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.set_user();
            let base = repo.write("base", "x\n").commit("base");
            Self { home, repo, base }
        }

        /// A commit on top of `parent` that adds the file `name`.
        fn on(&self, parent: &str, name: &str) -> String {
            self.repo.git(&["checkout", "-q", "--detach", parent]);
            self.repo.write(name, "x\n").commit(name)
        }

        /// A merge of `parents`, the first of which is checked out.
        fn merge(&self, parents: &[&str]) -> String {
            self.repo.git(&["checkout", "-q", "--detach", parents[0]]);
            let mut merge = vec!["merge", "-q", "--no-ff", "-m", "merge"];
            merge.extend(&parents[1..]);
            self.repo.git(&merge);
            self.repo.head()
        }

        /// A commit with the files of the first of `parents`.
        fn with_files_of_the_first(&self, parents: [&str; 2]) -> String {
            let tree = format!("{}^{{tree}}", parents[0]);
            let [first, second] = parents;
            let args = [
                "commit-tree",
                &tree,
                "-p",
                first,
                "-p",
                second,
                "-m",
                "both",
            ];
            self.repo.git(&args)
        }

        /// What the branch at `head` is built on, if it is recorded that it is built on
        /// `recorded`, that the starts in `offered` were made, and that the tasks are at `now`.
        fn taken(
            &self,
            head: &str,
            recorded: &BuiltOn,
            offered: &[BuiltOn],
            now: &[(u64, &str)],
        ) -> Option<BuiltOn> {
            self.repo.git(&["checkout", "-q", "--detach", head]);
            self.taken_here(recorded, offered, now)
        }

        /// The same for the branch as it is checked out.
        fn taken_here(
            &self,
            recorded: &BuiltOn,
            offered: &[BuiltOn],
            now: &[(u64, &str)],
        ) -> Option<BuiltOn> {
            let mut task = task(TaskState::Verifying);
            task.earlier = recorded.of.iter().cloned().map(Earlier::from).collect();
            let mut history = History::default();
            history.offered = offered.to_vec();
            let commits = { now.iter() }.map(|(task, commit)| (id(*task), some(commit)));
            let index = self.home.path().join("index");
            let git = TaskGit::open(self.repo.path(), index).unwrap();
            taken_since(&git, &task, &commits.collect(), &history, &recorded.start).unwrap()
        }
    }

    fn id(number: u64) -> TaskId {
        TaskId::new(number).unwrap()
    }

    /// The commit, or `None` for an empty string.
    fn some(commit: &str) -> Option<String> {
        (!commit.is_empty()).then(|| commit.to_owned())
    }

    fn built_on(start: &str, of: &[(u64, &str)]) -> BuiltOn {
        let of = of.iter().map(|(task, commit)| Taken {
            task: id(*task),
            commit: some(commit),
        });
        BuiltOn {
            start: start.to_owned(),
            of: of.collect(),
            from_github: None,
        }
    }

    #[test]
    fn the_newest_commit_is_the_one_that_has_the_others_whatever_their_order() {
        let git = Fixture::new();
        let one = git.on(&git.base, "one");
        let two = git.on(&one, "two");
        let other = git.on(&git.base, "other");
        let head = git.merge(&[&two, &other]);
        let gone = "1".repeat(40);
        let (base, one, two, other) = (&*git.base, &*one, &*two, &*other);
        let newest = |commits: &[&str], heads: &[&str]| {
            let found = newest(git.repo.path(), commits, heads).unwrap();
            found.map(|found| commits[found].to_owned())
        };

        for commits in [[base, one, two], [two, one, base], [one, two, base]] {
            assert_eq!(newest(&commits, &[&head]).as_deref(), Some(two));
        }
        // Neither has the other, and what is in between has a part of one of them.
        assert_eq!(newest(&[two, other], &[&head]).as_deref(), Some(other));
        assert_eq!(newest(&[other, two], &[&head]).as_deref(), Some(two));
        assert_eq!(newest(&[two, other, one], &[&head]).as_deref(), Some(other));
        // Only what the heads have counts.
        assert_eq!(newest(&[one, two, &gone], &[one]).as_deref(), Some(one));
        assert_eq!(newest(&[two, other], &[one, other]).as_deref(), Some(other));
        assert_eq!(newest(&[&gone, two], &[one]), None);
        assert_eq!(newest(&[], &[&head]), None);
    }

    /// What the last of several equal ones was made of is what the user wants now.
    #[test]
    fn the_last_one_counts_of_several_starts_at_the_same_commit() {
        let git = Fixture::new();
        let one = git.on(&git.base, "one");
        let commits = [&*one, &*one, &*git.base];

        let found = newest(git.repo.path(), &commits, &[&one]);

        assert_eq!(found.unwrap(), Some(1));
    }

    #[test]
    fn an_older_start_does_not_hide_a_newer_one_whatever_was_recorded_first() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let h1 = git.on(&c1, "h1");
        let h2 = git.on(&h1, "h2");
        let mine = git.on(&c1, "mine");
        let recorded = built_on(&c1, &[(1, &c1)]);
        let old = built_on(&h1, &[(1, &c1)]);
        let new = built_on(&h2, &[(1, &c1), (3, "")]);
        let now = [(1, &*c1)];

        let head = git.merge(&[&mine, &h2]);
        for offered in [[old.clone(), new.clone()], [new.clone(), old.clone()]] {
            let taken = git.taken(&head, &recorded, &offered, &now);
            assert_eq!(taken.as_ref(), Some(&new));
        }
        let offered = [new, old.clone()];
        let head = git.merge(&[&mine, &h1]);
        assert_eq!(git.taken(&head, &recorded, &offered, &now), Some(old));
        assert_eq!(git.taken(&mine, &recorded, &offered, &now), None);
    }

    /// The start is a merge that Nook made of the commits of two tasks.
    #[test]
    fn a_newer_commit_counts_only_if_the_start_has_it() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let c3 = git.on(&c2, "c3");
        let d1 = git.on(&git.base, "d1");
        let old = git.merge(&[&c1, &d1]);
        let start = git.merge(&[&c2, &d1]);
        let recorded = built_on(&old, &[(1, &c1), (3, &d1)]);
        let updated = built_on(&start, &[(1, &c2), (3, &d1)]);
        let now = [(1, &*c3), (3, &*d1)];
        let mine = git.on(&start, "mine");
        let head = git.merge(&[&mine, &c3]);

        // Neither names the commit that only the branch has.
        let offered = [updated.clone()];
        assert_eq!(git.taken(&head, &recorded, &offered, &now), Some(updated));
        let head = git.merge(&[&git.on(&old, "ours"), &c3]);
        assert_eq!(git.taken(&head, &recorded, &[], &now), None);
        // A commit of the other task that has all of the start, and the newer commit too.
        let d2 = git.merge(&[&start, &c3]);
        let head = git.merge(&[&mine, &d2]);
        let now = [(1, &*c3), (3, &*d2)];
        let expected = built_on(&d2, &[(1, &c3), (3, &d2)]);
        assert_eq!(git.taken(&head, &recorded, &offered, &now), Some(expected));
        // One that does not have the newer one, which the branch has all the same.
        let d2 = git.on(&start, "d2");
        let head = git.merge(&[&git.merge(&[&mine, &d2]), &c3]);
        let now = [(1, &*c3), (3, &*d2)];
        let expected = built_on(&d2, &[(1, &c2), (3, &d2)]);
        assert_eq!(git.taken(&head, &recorded, &offered, &now), Some(expected));
    }

    /// The agent merged what the task had meanwhile, which is not recorded with any start.
    #[test]
    fn a_commit_from_before_the_one_that_a_task_has_now_is_no_start() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let c3 = git.on(&c2, "c3");
        let recorded = built_on(&c1, &[(1, &c1)]);
        let head = git.merge(&[&git.on(&c1, "mine"), &c2]);

        assert_eq!(git.taken(&head, &recorded, &[], &[(1, &c3)]), None);
    }

    /// The user can have changed what the task needs before the update.
    #[test]
    fn exactly_the_tasks_of_the_update_count_also_if_the_agent_merged_more() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let d1 = git.on(&c1, "d1");
        let d2 = git.on(&d1, "d2");
        let mine = git.on(&c1, "mine");
        let recorded = built_on(&c1, &[(1, &c1)]);
        let mut both = built_on(&d1, &[(1, &c1), (3, &d1)]);
        both.from_github = Some(git.base.clone());
        let other = built_on(&d1, &[(3, &d1)]);
        let now = [(1, &*c1), (3, &*d2)];

        let head = git.merge(&[&mine, &d1]);
        for offered in [&both, &other] {
            let offered_alone = std::slice::from_ref(offered);
            let taken = git.taken(&head, &recorded, offered_alone, &now);
            assert_eq!(taken.as_ref(), Some(offered));
        }
        let head = git.merge(&[&mine, &d2]);
        let mut expected = built_on(&d2, &[(1, &c1), (3, &d2)]);
        expected.from_github = Some(git.base.clone());
        assert_eq!(git.taken(&head, &recorded, &[both], &now), Some(expected));
        let expected = built_on(&d2, &[(3, &d2)]);
        assert_eq!(git.taken(&head, &recorded, &[other], &now), Some(expected));
    }

    /// The base branch here had the newer commit before the task that made it had passed.
    #[test]
    fn a_start_that_had_a_newer_commit_all_along_says_so() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let start = git.on(&c2, "main");
        let mine = git.on(&start, "mine");
        let recorded = built_on(&start, &[(1, &c1), (3, "")]);

        let taken = git.taken(&mine, &recorded, &[], &[(1, &c2), (3, "")]);

        assert_eq!(taken, Some(built_on(&start, &[(1, &c2), (3, "")])));
    }

    /// The branch has what the task gave up, so it stays behind until an update takes that away.
    #[test]
    fn a_task_that_went_back_to_an_earlier_commit_is_not_taken_at_that_one() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let anew = git.on(&git.base, "anew");
        let both = git.with_files_of_the_first([&anew, &c1]);

        for recorded in [
            built_on(&c2, &[(1, &c2)]),
            built_on(&both, &[(1, &anew)]),
            built_on(&c1, &[(1, &c1)]),
        ] {
            let mine = git.on(&recorded.start, "mine");
            assert_eq!(git.taken(&mine, &recorded, &[], &[(1, &c1)]), None);
            assert_eq!(git.taken(&mine, &recorded, &[], &[(1, "")]), None);
        }
    }

    /// Task 1 undid its newer commit, which an update then took away, and brought it back.
    #[test]
    fn a_newer_commit_does_not_count_if_the_start_has_it_without_its_changes() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let without = git.with_files_of_the_first([&c1, &c2]);

        for start in [&without, &git.on(&without, "main")] {
            let recorded = built_on(start, &[(1, &c1)]);
            let mine = git.on(start, "mine");
            assert_eq!(git.taken(&mine, &recorded, &[], &[(1, &c2)]), None);
        }
    }

    /// Task 2 had the change of task 1 already when it merged the commit with it.
    #[test]
    fn a_newer_commit_counts_if_the_other_side_of_the_merge_had_the_same_changes() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let picked = git.on(&git.on(&c1, "d1"), "c2");
        let d2 = git.merge(&[&picked, &c2]);
        let recorded = built_on(&c1, &[(1, &c1), (3, &c1)]);
        let head = git.merge(&[&git.on(&c1, "mine"), &d2]);
        let now = [(1, &*c2), (3, &*d2)];

        let taken = git.taken(&head, &recorded, &[], &now);

        assert_eq!(taken, Some(built_on(&d2, &[(1, &c2), (3, &d2)])));
        // Nobody knows which files count if there was no commit of the task before.
        let recorded = built_on(&c1, &[(1, ""), (3, &c1)]);
        let taken = git.taken(&head, &recorded, &[], &now);
        assert_eq!(taken, Some(built_on(&d2, &[(1, ""), (3, &d2)])));
    }

    #[test]
    fn a_newer_commit_that_changes_nothing_counts() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let mine = git.on(&c1, "mine");
        git.repo.git(&["checkout", "-q", "--detach", &c1]);
        let empty = ["commit", "-q", "--allow-empty", "-m", "empty"];
        git.repo.git(&empty);
        let c2 = git.repo.head();
        let recorded = built_on(&c1, &[(1, &c1)]);

        let head = git.merge(&[&mine, &c2]);

        let expected = built_on(&c2, &[(1, &c2)]);
        assert_eq!(
            git.taken(&head, &recorded, &[], &[(1, &c2)]),
            Some(expected)
        );
    }

    /// Both commits of the task are in the start, and neither was made on top of the other.
    #[test]
    fn a_task_that_went_back_from_a_commit_made_anew_is_not_taken_at_the_old_one() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let anew = git.on(&git.base, "anew");
        let start = git.merge(&[&git.on(&c1, "d1"), &anew]);
        let recorded = built_on(&start, &[(1, &anew)]);
        let mine = git.on(&start, "mine");

        assert_eq!(git.taken(&mine, &recorded, &[], &[(1, &c1)]), None);
    }

    /// The agent put its branch to a commit from before every start.
    #[test]
    fn a_branch_that_has_no_start_keeps_what_is_recorded() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let recorded = built_on(&c1, &[(1, &c1)]);
        let offered = [built_on(&c2, &[(1, &c2)])];
        let mine = git.on(&git.base, "mine");

        assert_eq!(git.taken(&mine, &recorded, &offered, &[(1, &c2)]), None);
    }

    /// Task 3 was updated to the commit that task 1 made anew, and so has both commits of it.
    #[test]
    fn a_commit_that_was_made_anew_counts_once_the_start_has_it() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let d1 = git.on(&c1, "d1");
        let anew = git.on(&git.base, "anew");
        let d2 = git.merge(&[&d1, &git.with_files_of_the_first([&anew, &c1])]);
        let recorded = built_on(&d1, &[(1, &c1), (3, &d1)]);
        let head = git.merge(&[&git.on(&d1, "mine"), &d2]);

        let taken = git.taken(&head, &recorded, &[], &[(1, &anew), (3, &d2)]);

        assert_eq!(taken, Some(built_on(&d2, &[(1, &anew), (3, &d2)])));
    }

    /// A merge commit on GitHub has the same files as the commit that it merged.
    #[test]
    fn a_start_does_not_go_back_to_a_commit_that_it_has() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let start = git.merge(&[&git.base, &c1]);
        let recorded = built_on(&start, &[(1, &c1)]);
        let mine = git.on(&start, "mine");

        assert_eq!(git.taken(&mine, &recorded, &[], &[(1, &c1)]), None);
    }

    /// A person approved the task without the newer commit, and then the agent merged it.
    #[test]
    fn a_commit_that_was_approved_counts_as_the_start_once_the_branch_has_it() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let mine = git.on(&c1, "mine");
        let approved = built_on(&c1, &[(1, &c2)]);
        let now = [(1, &*c2)];

        assert_eq!(git.taken(&mine, &approved, &[], &now), None);
        let head = git.merge(&[&mine, &c2]);
        let expected = built_on(&c2, &[(1, &c2)]);
        assert_eq!(git.taken(&head, &approved, &[], &now), Some(expected));
    }

    /// The agent began a merge of the start, and Nook commits it.
    #[test]
    fn a_merge_that_is_not_committed_counts() {
        let git = Fixture::new();
        let c1 = git.on(&git.base, "c1");
        let c2 = git.on(&c1, "c2");
        let recorded = built_on(&c1, &[(1, &c1)]);
        let updated = built_on(&c2, &[(1, &c2)]);
        let mine = git.on(&c1, "mine");
        git.repo.git(&["merge", "-q", "--no-commit", &c2]);

        let offered = [updated.clone()];
        let taken = git.taken_here(&recorded, &offered, &[(1, &c2)]);

        assert_eq!(git.repo.head(), mine);
        assert_eq!(taken, Some(updated));
    }
}
