use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::records::task::TaskState;
use crate::records::task::samples::task;
use crate::run::earlier::Earlier;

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
    assert_eq!(newest(&[&gone, two, one], &[one]).as_deref(), Some(one));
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

/// Most tasks are like this.
#[test]
fn a_task_without_others_keeps_its_start_but_not_if_a_commit_since_then_is_lost() {
    let git = Fixture::new();
    let one = git.on(&git.base, "one");
    let two = git.on(&one, "two");
    let elsewhere = git.on(&git.base, "elsewhere");
    let lose = |commit: &str| {
        let (dir, file) = commit.split_at(2);
        let objects = git.repo.path().join(".git/objects");
        std::fs::remove_file(objects.join(dir).join(file)).unwrap();
    };
    let gone = "1".repeat(40);
    for (head, start) in [(&two, &git.base), (&elsewhere, &one), (&two, &gone)] {
        assert_eq!(git.taken(head, &built_on(start, &[]), &[], &[]), None);
    }

    git.repo.git(&["checkout", "-q", "--detach", &two]);
    lose(&one);

    let index = git.home.path().join("index");
    let worktree = TaskGit::open(git.repo.path(), index).unwrap();
    let (task, none) = (task(TaskState::Verifying), History::default());
    taken_since(&worktree, &task, &BTreeMap::new(), &none, &git.base).unwrap_err();
}

/// Most tasks are like this. Git could not even start in the worktree here.
#[test]
fn a_task_without_a_pull_request_has_merged_nothing_and_needs_no_git_to_know_it() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let start = repo.write("base", "x\n").commit("base");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    std::fs::remove_dir_all(repo.path()).unwrap();

    let mut bases = Bases::default();
    assert_eq!(bases.merged(&git, &start).unwrap(), start);
    bases.add(Some(start.clone()));
    bases.merged(&git, &start).unwrap_err();
}

/// The user can say only after the first run that the task needs another one.
#[test]
fn a_task_that_needed_no_other_one_is_built_on_an_update_only_once_it_has_that() {
    let git = Fixture::new();
    let c1 = git.on(&git.base, "c1");
    let mine = git.on(&git.base, "mine");
    let recorded = built_on(&git.base, &[]);
    let updated = built_on(&c1, &[(1, &c1)]);
    let (offered, now) = ([updated.clone()], [(1, &*c1)]);

    let head = git.merge(&[&mine, &c1]);
    assert_eq!(git.taken(&head, &recorded, &offered, &now), Some(updated));
    assert_eq!(git.taken(&mine, &recorded, &offered, &now), None);
    // Without an update, it is not built on what its agent merged by itself.
    assert_eq!(git.taken(&head, &recorded, &[], &now), None);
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
