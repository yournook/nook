//! What Git says about real worktrees. Each test says why it needs Git; what is compared and claimed
//! is tested without it in `../tests.rs`.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt as _;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use nook_test_support::{TempHome, TestRepo, write_executable};
use rustix::fs::OFlags;

use super::*;
use crate::config;
use crate::conflicts::Sign;
use crate::git::limit::{Limit, limited};
use crate::prepared::event::{MadeBySetup, WorktreePrepared};
use crate::spawn;
use crate::task::{TaskState, samples};
use crate::task_git::fixture::ALLOW_FILES;

/// Long enough for any Git that does not hang.
const LONG: Duration = Duration::from_secs(60);

fn id(id: u64) -> TaskId {
    TaskId::new(id).unwrap()
}

/// A repository whose file `a` has 20 lines, and a worktree for each task.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("a", lines(&[])).write(".gitignore", "*.log\n");
        repo.commit("initial commit");
        Self { home, repo }
    }

    fn path(&self, task: u64) -> PathBuf {
        self.home.path().join(format!("w{task}"))
    }

    /// The worktree of a new `task`, whose branch starts `from` a commit.
    fn begin(&self, task: u64, from: &str) -> TestRepo {
        let (path, branch) = (self.path(task), format!("nook/{task}"));
        let add = ["worktree", "add", "--quiet", "-b", &branch];
        let place = [path.to_str().unwrap(), from];
        self.repo.git(&[&add[..], &place].concat());
        TestRepo::at(path)
    }

    /// The task as one whose agent works.
    fn works(&self, task: u64) -> Subject {
        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: LONG,
            copy: vec!["copied".into()],
            shared: Vec::new(),
        };
        Subject {
            start: Some(self.start(task)),
            changes: Own::Worktree {
                path: self.path(task),
                branch: format!("nook/{task}"),
                left_out: LeftOut::new(&config, None),
            },
        }
    }

    /// The commit of `main` that the branch of `task` has.
    fn start(&self, task: u64) -> String {
        let branch = format!("nook/{task}");
        self.repo
            .git(&["merge-base", "main", &branch])
            .trim()
            .to_owned()
    }

    fn look(&self, subjects: Vec<(u64, Subject)>) -> Seen {
        let tasks = subjects.iter().map(|(task, _)| *task);
        let tasks = tasks.map(|task| Task {
            id: id(task),
            ..samples::task(TaskState::Running)
        });
        self.look_at(
            &tasks.collect::<Vec<_>>(),
            subjects,
            &Merges::default(),
            LONG,
        )
    }

    /// Looks at `tasks` as the scheduler does, with agents that can have changed anything since the
    /// last look.
    fn look_at(
        &self,
        tasks: &[Task],
        subjects: Vec<(u64, Subject)>,
        last: &Merges,
        each: Duration,
    ) -> Seen {
        let limits = Limits {
            each,
            all: 10 * LONG,
            room: ROOM,
        };
        self.look_within(tasks, subjects, last, &Signs::new(), limits)
    }

    /// Looks at running tasks, whose agents did something last at the second `operations`, with
    /// `room` for so many bytes.
    fn look_again<const N: usize>(
        &self,
        operations: [(u64, Option<u64>); N],
        last: &Merges,
        room: u64,
    ) -> Seen {
        let tasks = operations.map(|(task, _)| Task {
            id: id(task),
            ..samples::task(TaskState::Running)
        });
        let signs = operations.map(|(task, second)| {
            let at = second.map(|second| UNIX_EPOCH + Duration::from_secs(second));
            (id(task), Sign::Works(1, at))
        });
        let subjects = operations.map(|(task, _)| (task, self.works(task)));
        let limits = Limits {
            each: LONG,
            all: 10 * LONG,
            room,
        };
        self.look_within(&tasks, subjects.into(), last, &signs.into(), limits)
    }

    fn look_within(
        &self,
        tasks: &[Task],
        subjects: Vec<(u64, Subject)>,
        last: &Merges,
        signs: &Signs,
        limits: Limits,
    ) -> Seen {
        let dir = self.home.path().join("look");
        fs::create_dir(&dir).unwrap();
        let limit = Limit {
            each: limits.each,
            until: Instant::now() + limits.all,
            stop: Arc::default(),
            printed: dir.clone(),
        };
        let tasks = tasks.iter().map(|task| (task.id, task.clone())).collect();
        let subjects = subjects
            .into_iter()
            .map(|(task, subject)| (id(task), Ok(subject)));
        let look = Look {
            repo: &self.repo.path().join(".git"),
            dir: &dir,
            base: "main",
            tasks: &tasks,
            subjects: subjects.collect(),
            signs,
            room: limits.room,
        };
        let (found, _) = limited(limit, || look.run(UNIX_EPOCH, last));
        fs::remove_dir_all(&dir).unwrap();
        let (found, merges) = found.unwrap();
        Seen { found, merges }
    }
}

/// What one look may use.
#[derive(Clone, Copy)]
struct Limits {
    /// For one Git.
    each: Duration,
    /// For all of them.
    all: Duration,
    /// How many bytes it may write.
    room: u64,
}

struct Seen {
    found: FoundConflicts,
    merges: Merges,
}

impl Seen {
    /// The tasks and files of each conflict, with 0 for the base branch.
    fn conflicts(&self) -> Vec<(u64, u64, String)> {
        let conflicts = self.found.conflicts.iter();
        let number = |id: TaskId| id.to_string().parse().unwrap();
        let named = conflicts.map(|found| {
            let with = found.with.map_or(0, number);
            (number(found.task), with, found.files.join(" "))
        });
        named.collect()
    }

    fn why_not_known(&self, about: About) -> &str {
        let mut not_known = self.found.not_known.iter();
        let found = not_known.find(|it| it.about == about);
        &found.unwrap_or_else(|| panic!("{about:?} is known")).why
    }
}

/// 20 lines, of which these have another text.
fn lines(changed: &[(usize, &str)]) -> String {
    let line = |number| {
        let mut changed = changed.iter().filter(|(line, _)| *line == number);
        let text = changed.next().map_or("", |(_, text)| text);
        format!("line {number} {text}\n")
    };
    (1..=20).map(line).collect()
}

fn conflicts<const N: usize>(found: [(u64, u64, &str); N]) -> Vec<(u64, u64, String)> {
    found
        .map(|(task, with, files)| (task, with, files.to_owned()))
        .into()
}

/// Every file below `dir` with its content.
fn files_in(dir: &Path) -> BTreeSet<(PathBuf, Vec<u8>)> {
    let mut files = BTreeSet::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let content = fs::read(&path).unwrap();
                files.insert((path, content));
            }
        }
    }
    files
}

struct OnDrop<F: Fn()>(F);

impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn make_fifo(path: &Path) {
    let made = spawn::output(Command::new("mkfifo").arg(path)).unwrap();
    assert!(made.status.success(), "{made:?}");
}

/// #644, the cases of two running tasks. Only Git can say what is a conflict, and that nothing in
/// the repository and the worktrees changes.
#[test]
fn files_that_nobody_has_committed_conflict_as_they_would_in_a_merge() {
    let fixture = Fixture::new();
    let begin = |task| fixture.begin(task, "main");
    begin(1).write("a", lines(&[(1, "one")]));
    begin(2).write("a", lines(&[(1, "two")]));
    begin(3).write("a", lines(&[(20, "three")]));
    begin(4).delete("a");
    begin(5).write("new", "five\n").write("x.log", "five\n");
    let staged = begin(6);
    staged.write("new", "six\n").write("x.log", "six\n");
    staged.git(&["add", "new"]);
    // What Nook copied there is no change, also if the agent has staged it.
    begin(7).write("copied", "seven\n");
    let staged = begin(8);
    staged.write("copied", "eight\n").git(&["add", "copied"]);
    // It has committed one change and not the other.
    let committed = begin(9);
    committed
        .write("a", lines(&[(1, "nine")]))
        .commit("a change");
    committed.write("new", "nine\n");
    let before = files_in(fixture.home.path());

    let seen = fixture.look((1..=9).map(|task| (task, fixture.works(task))).collect());

    let expected = conflicts([
        (1, 2, "a"),
        (1, 4, "a"),
        (1, 9, "a"),
        (2, 4, "a"),
        (2, 9, "a"),
        (3, 4, "a"),
        (4, 9, "a"),
        (5, 6, "new"),
        (5, 9, "new"),
        (6, 9, "new"),
    ]);
    assert_eq!(seen.conflicts(), expected);
    assert_eq!(seen.found.not_known, []);
    assert_eq!(seen.found.looked_at, Some(UNIX_EPOCH));
    assert_eq!(seen.found.base, "main");
    let looked = |task| LookedTask {
        task: id(task),
        commit: None,
    };
    assert_eq!(seen.found.tasks, (1..=9).map(looked).collect::<Vec<_>>());
    assert!(files_in(fixture.home.path()) == before, "something changed");
}

/// #644, "One task runs and one has an open pull request; one runs and `main` has moved". Only Git
/// knows which of the two base branches is newer.
#[test]
fn a_running_task_conflicts_with_a_commit_and_with_the_newest_base_branch() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    fixture.begin(1, "main").write("a", lines(&[(1, "one")]));
    let pushed = fixture.begin(2, "main");
    pushed.write("a", lines(&[(1, "two")]));
    let commit = pushed.commit("a change");
    // What it has done since is not in the pull request.
    pushed.write("a", lines(&[])).commit("back");
    let start = Some(old.clone());
    let look = || {
        let pushed = Subject {
            start: start.clone(),
            changes: Own::Commit(commit.clone()),
        };
        fixture.look(vec![(1, fixture.works(1)), (2, pushed)])
    };
    let between = (1, 2, "a");
    let with_base = [(1, 0, "a"), (2, 0, "a"), between];
    let seen = look();
    assert_eq!(seen.conflicts(), conflicts([between]));
    assert_eq!(seen.found.tasks[1].commit.as_ref(), Some(&commit));

    let origin = |commit: &str| {
        let update = ["update-ref", "refs/remotes/origin/main", commit];
        fixture.repo.git(&update);
    };
    fixture.repo.write("a", lines(&[(1, "main")]));
    let new = fixture.repo.commit("main moved");
    for (here, on_github, expected) in [
        (&new, None, &with_base[..]),
        (&new, Some(&old), &with_base),
        (&old, Some(&new), &with_base),
        (&old, Some(&old), &[between]),
    ] {
        fixture.repo.git(&["reset", "--quiet", "--hard", here]);
        if let Some(commit) = on_github {
            origin(commit);
        }
        let expected: Vec<_> = expected.to_vec();
        let found = look().conflicts();
        let found: Vec<_> = { found.iter() }
            .map(|(task, with, files)| (*task, *with, files.as_str()))
            .collect();
        assert_eq!(found, expected, "{here} {on_github:?}");
    }
    // Each has something that the other one lacks: that of GitHub counts.
    origin(&new);
    fixture.repo.git(&["reset", "--quiet", "--hard", &old]);
    fixture.repo.write("b", "b\n").commit("not pushed");
    assert_eq!(look().conflicts(), conflicts(with_base));
}

/// #644, "A task that comes after another one, and a third one that conflicts with both". Only a merge
/// tells that what a task started with is not its own.
#[test]
fn only_what_is_its_own_counts_for_a_task_after_another_one() {
    let fixture = Fixture::new();
    let first = fixture.begin(1, "main");
    let commit = first
        .write("a", lines(&[(1, "one")]))
        .write("b", "one\n")
        .commit("a change");
    let second = fixture.begin(2, &commit);
    second.write("a", lines(&[(1, "one"), (20, "two")]));
    // Conflicts with both, with only the first one, and with only the second one.
    fixture
        .begin(3, "main")
        .write("a", lines(&[(1, "three"), (20, "three")]));
    fixture.begin(4, "main").write("b", "four\n");
    fixture.begin(5, "main").write("a", lines(&[(20, "five")]));
    let start = |task| Task {
        id: id(task),
        after: (task == 2).then(|| id(1)).into_iter().collect(),
        ..samples::task(TaskState::Running)
    };
    let tasks: Vec<_> = (1..=5).map(start).collect();
    let works = |task| match task {
        1 => Subject {
            changes: Own::Commit(commit.clone()),
            ..fixture.works(1)
        },
        2 => Subject {
            start: Some(commit.clone()),
            ..fixture.works(2)
        },
        _ => fixture.works(task),
    };
    let subjects = (1..=5).map(|task| (task, works(task))).collect();

    let seen = fixture.look_at(&tasks, subjects, &Merges::default(), LONG);

    let expected = conflicts([
        (1, 3, "a"),
        (1, 4, "b"),
        (2, 3, "a"),
        (2, 5, "a"),
        (3, 5, "a"),
    ]);
    assert_eq!(seen.conflicts(), expected);
    assert_eq!(seen.found.not_known, []);
}

/// #644, "If nothing changed on either side of a pair, its result holds". The commits of a look have to
/// be the same in the next one, and Git makes them.
#[test]
fn a_pair_is_merged_again_only_if_one_of_its_sides_has_changed() {
    let fixture = Fixture::new();
    let first = fixture.begin(1, "main");
    first.write("a", lines(&[(1, "one")]));
    fixture.begin(2, "main").write("a", lines(&[(1, "two")]));
    fixture.begin(3, "main").write("a", lines(&[(1, "three")]));
    // Tells what was remembered from what Git finds.
    let remember = |merges: &mut Merges| {
        let files = merges.files.values_mut().map(|(_, files)| files);
        for files in files.filter(|files| !files.is_empty()) {
            *files = vec!["remembered".to_owned()];
        }
    };
    let look = |last: &Merges| {
        let tasks = [1, 2, 3].map(|task| Task {
            id: id(task),
            ..samples::task(TaskState::Running)
        });
        let subjects = [1, 2, 3].map(|task| (task, fixture.works(task)));
        fixture.look_at(&tasks, subjects.into(), last, LONG)
    };
    let mut merges = look(&Merges::default()).merges;
    // With the base branch and with each other.
    assert_eq!(merges.files.len(), 6);
    remember(&mut merges);

    let all = [
        (1, 2, "remembered"),
        (1, 3, "remembered"),
        (2, 3, "remembered"),
    ];
    let seen = look(&merges);
    assert_eq!(seen.conflicts(), conflicts(all));
    assert_eq!(seen.merges.files, merges.files);

    first.write("a", lines(&[(1, "another")]));
    let expected = [(1, 2, "a"), (1, 3, "a"), (2, 3, "remembered")];
    let seen = look(&seen.merges);
    assert_eq!(seen.conflicts(), conflicts(expected));
    // What no pair needs any more is forgotten.
    assert_eq!(seen.merges.files.len(), 6);

    // The base branch alone says nothing about two tasks, unless it has other attributes.
    let mut merges = seen.merges;
    remember(&mut merges);
    fixture.repo.write("b", "b\n").commit("main moved");
    let seen = look(&merges);
    assert_eq!(seen.conflicts(), conflicts(all));
    let of_git = [(1, 2, "a"), (1, 3, "a"), (2, 3, "a")];
    fixture.repo.git(&["config", "merge.renameLimit", "7"]);
    let mut seen = look(&seen.merges);
    assert_eq!(seen.conflicts(), conflicts(of_git));
    remember(&mut seen.merges);
    fixture.repo.write("dir/.gitattributes", "x -text\n");
    fixture.repo.commit("attributes");
    let mut seen = look(&seen.merges);
    assert_eq!(seen.conflicts(), conflicts(of_git));
    remember(&mut seen.merges);
    let attributes = "a conflict-marker-size=9\n";
    fixture.repo.write(".git/info/attributes", attributes);
    let mut seen = look(&seen.merges);
    assert_eq!(seen.conflicts(), conflicts(of_git));
    // Nobody can tell what has changed since a commit that is gone.
    remember(&mut seen.merges);
    seen.merges.rules.base = "0123456789012345678901234567890123456789".to_owned();
    assert_eq!(look(&seen.merges).conflicts(), conflicts(of_git));
}

/// #644, "Files that need a filter count as not known", and so do those that a program merges, also if
/// they fit together as texts. The base branch says which these are, and only Git says that both have
/// changed one.
#[test]
fn a_file_that_a_program_merges_is_not_known_unless_only_one_has_changed_it() {
    let fixture = Fixture::new();
    fixture.repo.write(".gitattributes", "a merge=x\n");
    fixture.repo.commit("attributes");
    let begin = |task| fixture.begin(task, "main");
    begin(1).write("a", lines(&[(1, "one")])).write("b", "1\n");
    begin(2).write("a", lines(&[(20, "two")]));
    begin(3).write("b", "3\n");
    let seen = fixture.look([1, 2, 3].map(|task| (task, fixture.works(task))).into());
    assert_eq!(seen.conflicts(), conflicts([(1, 3, "b")]));
    let why = seen.why_not_known(About::Tasks(id(1), id(2)));
    assert_eq!(why, "a needs the merge driver \"x\"");
    assert_eq!(seen.found.not_known.len(), 1);

    let old = fixture.repo.head();
    fixture.repo.write("a", lines(&[(10, "main")]));
    fixture.repo.commit("main moved");
    // Of these, only 1 and 5 have changed it, and the base branch before 4 began.
    begin(4).write("c", "4\n");
    fixture
        .begin(5, &old)
        .write("a", lines(&[(1, "five")]))
        .write("d", "5\n");
    let seen = fixture.look([1, 4, 5].map(|task| (task, fixture.works(task))).into());
    let not_known = seen.found.not_known.iter().map(|it| it.about);
    let expected = [
        About::Base(id(1)),
        About::Base(id(5)),
        About::Tasks(id(1), id(5)),
    ];
    assert_eq!(not_known.collect::<Vec<_>>(), expected);
    assert_eq!(seen.conflicts(), []);
}

/// docs/terminal-ui/conflicts.md, "Only the own changes of a task count". What a task started with is of the base branch or of an earlier task, and only a merge tells what that conflicts with.
#[test]
fn what_two_tasks_started_with_is_no_conflict_between_them() {
    let fixture = Fixture::new();
    let old = fixture.repo.head();
    // Another line of the same file for each case.
    fixture.begin(1, "main").write("a", lines(&[(1, "one")]));
    let first = fixture.begin(3, "main");
    let first = first.write("b", "3\n").commit("a change");
    let second = fixture.begin(4, "main");
    let second = second.write("b", "4\n").commit("a change");
    fixture.repo.write("a", lines(&[(1, "main")]));
    fixture.repo.commit("main moved");
    fixture.begin(2, "main").write("c", "2\n");
    // It has the same line as task 1 changes, and changes it too.
    let both = fixture.begin(5, "main");
    both.write("a", lines(&[(1, "five")]));
    fixture.begin(6, &first).write("d", "6\n");
    let other = fixture.begin(7, &second);
    other.write("e", "7\n");
    let start = |task: u64, start: &str| {
        let subject = Subject {
            start: Some(start.to_owned()),
            ..fixture.works(task)
        };
        (task, subject)
    };
    let new = fixture.repo.head();
    let seen = fixture.look(vec![
        start(1, &old),
        start(2, &new),
        start(5, &new),
        start(6, &first),
        start(7, &second),
    ]);
    let expected = conflicts([(1, 0, "a"), (1, 5, "a")]);
    assert_eq!(seen.conflicts(), expected);
    assert_eq!(seen.found.not_known, []);

    // Each conflicts with what the other one started with, in files of their own.
    fixture.begin(8, &old).write("a", lines(&[(1, "eight")]));
    fixture.repo.write("f", "main\n").commit("another file");
    let new = fixture.repo.head();
    fixture.begin(9, "main").write("f", "nine\n");
    let seen = fixture.look(vec![start(8, &old), start(9, &new)]);
    assert_eq!(seen.conflicts(), conflicts([(8, 0, "a")]));
    assert_eq!(seen.found.not_known, []);

    // An agent has taken the base branch in by itself, and nothing else.
    let merges = fixture.begin(10, &old);
    merges.git(&["merge", "--quiet", "--ff-only", "main"]);
    let seen = fixture.look(vec![start(8, &old), start(10, &old)]);
    assert_eq!(seen.conflicts(), conflicts([(8, 0, "a")]));
}

/// docs/terminal-ui/conflicts.md, "Only the own changes of a task count". The base branch renamed the
/// file that both change, so each knows it by another name. Only Git finds a rename.
#[test]
fn a_file_that_the_base_branch_has_renamed_between_two_starts_is_still_in_conflict() {
    let fixture = Fixture::new();
    fixture.begin(1, "main").write("a", lines(&[(1, "one")]));
    // Its task comes after another one, so neither of the two starts has the other.
    let earlier = fixture.begin(3, "main");
    let earlier = earlier.write("b", "3\n").commit("a change");
    let after = fixture.begin(4, &earlier);
    after.write("a", lines(&[(1, "four")]));
    let after = Subject {
        start: Some(earlier),
        ..fixture.works(4)
    };
    fixture.repo.git(&["mv", "a", "g"]);
    fixture.repo.commit("a rename");
    fixture.begin(2, "main").write("g", lines(&[(1, "two")]));
    fixture.begin(5, "main").write("g", lines(&[(20, "five")]));

    let seen = fixture.look(vec![
        (1, fixture.works(1)),
        (2, fixture.works(2)),
        (4, after),
        (5, fixture.works(5)),
    ]);

    let expected = conflicts([(1, 2, "g"), (1, 4, "a"), (2, 4, "g")]);
    assert_eq!(seen.conflicts(), expected);
    assert_eq!(seen.found.not_known, []);
}

/// The same with two changes of the base branch in one file, each of which conflicts with the other
/// task. Only a merge tells the lines apart.
#[test]
fn two_places_that_the_base_branch_has_changed_make_no_conflict_between_two_tasks() {
    let fixture = Fixture::new();
    fixture.begin(8, "main").write("a", lines(&[(1, "eight")]));
    let moved = lines(&[(1, "main"), (10, "main")]);
    fixture.repo.write("a", moved).commit("main moved");
    let new = lines(&[(1, "main"), (10, "nine")]);
    fixture.begin(9, "main").write("a", new);
    let seen = fixture.look([8, 9].map(|task| (task, fixture.works(task))).into());
    assert_eq!(seen.conflicts(), conflicts([(8, 0, "a")]));
    assert_eq!(seen.found.not_known, []);
}

/// #644, "Not known is never 'no conflict'". The base branch wrote a block anew, and each task changes a
/// line in the middle of its own version. The marks of a conflict around both versions would hide that
/// from Git.
#[test]
fn a_change_within_a_block_that_the_other_start_has_anew_is_in_conflict() {
    let fixture = Fixture::new();
    let block = |text: &'static str| [4, 5, 6, 7, 8].map(|line| (line, text));
    let in_block = |text: &'static str, own: &'static str| {
        let mut all = block(text);
        all[2].1 = own;
        lines(&all)
    };
    fixture.begin(1, "main").write("a", lines(&[(6, "one")]));
    // The same with what an earlier task has made of the block.
    let earlier = fixture.begin(3, "main");
    let earlier = earlier.write("a", lines(&block("x"))).commit("a change");
    let after = fixture.begin(4, &earlier);
    after.write("a", in_block("x", "four"));
    let after = Subject {
        start: Some(earlier),
        ..fixture.works(4)
    };
    fixture.repo.write("a", lines(&block("main")));
    fixture.repo.commit("main moved");
    let new = fixture.begin(2, "main");
    new.write("a", in_block("main", "two"));
    // What both have made the same is no conflict.
    let same = fixture.begin(5, "main");
    same.write("a", lines(&[(6, "one")]));

    let subjects = vec![
        (1, fixture.works(1)),
        (2, fixture.works(2)),
        (4, after),
        (5, fixture.works(5)),
    ];
    let seen = fixture.look(subjects);

    let between = seen.conflicts();
    let between: Vec<_> = between
        .iter()
        .map(|(one, other, _)| (*one, *other))
        .collect();
    assert_eq!(between, [(1, 0), (4, 0), (1, 2), (1, 4), (2, 5)]);
    // What task 4 and these two started with is in conflict there, so nothing is the same for both.
    let not_known = seen.found.not_known.iter().map(|it| it.about);
    let expected = [About::Tasks(id(2), id(4)), About::Tasks(id(4), id(5))];
    assert_eq!(not_known.collect::<Vec<_>>(), expected);
}

/// #644, "Not known is never 'no conflict'". An agent has solved a conflict between the earlier task and
/// the base branch, and only Git finds that there was one.
#[test]
fn what_an_agent_has_solved_between_two_starts_is_not_known_where_another_one_changes_it() {
    for solved in ["earlier", "main"] {
        let fixture = Fixture::new();
        let earlier = fixture.begin(1, "main");
        let earlier = earlier.write("a", lines(&[(5, "earlier")]));
        let earlier = earlier.commit("a change");
        fixture.repo.write("a", lines(&[(5, "main")]));
        let new = fixture.repo.commit("main moved");
        let after = fixture.begin(2, &earlier);
        after.set_user();
        let mut merge = git(after.path(), ["merge", "--quiet", "main"]);
        assert_eq!(merge.output().unwrap().status.code(), Some(1));
        after.write("a", lines(&[(5, solved)])).commit("a merge");
        after.write("new", "two\n");
        let begin = |task| fixture.begin(task, &new);
        begin(5).write("a", lines(&[(5, "five")]));
        begin(6).write("c", "six\n");
        // Another file of it is in conflict in any case.
        begin(7)
            .write("a", lines(&[(5, "seven")]))
            .write("new", "seven\n");
        let after = Subject {
            start: Some(earlier),
            ..fixture.works(2)
        };
        let mut subjects = vec![(2, after)];
        subjects.extend([5, 6, 7].map(|task| (task, fixture.works(task))));

        let seen = fixture.look(subjects);

        let expected = conflicts([(2, 7, "new"), (5, 7, "a")]);
        assert_eq!(seen.conflicts(), expected, "{solved}");
        let why = seen.why_not_known(About::Tasks(id(2), id(5)));
        let expected = "both have changed a file in which what they started with is in conflict";
        assert_eq!(why, expected);
        assert_eq!(seen.found.not_known.len(), 1, "{solved}");
    }
}

/// The same for a file that an earlier task and the base branch have renamed to different names, so that
/// it is there twice.
#[test]
fn a_file_with_two_new_names_is_not_known_if_both_have_changed_it() {
    let fixture = Fixture::new();
    let earlier = fixture.begin(1, "main");
    earlier.git(&["mv", "a", "b"]);
    let earlier = earlier.commit("a rename");
    let after = fixture.begin(2, &earlier);
    after.write("b", lines(&[(1, "two")]));
    let after = Subject {
        start: Some(earlier),
        ..fixture.works(2)
    };
    fixture.repo.git(&["mv", "a", "c"]);
    fixture.repo.commit("another rename");
    fixture.begin(3, "main").write("c", lines(&[(1, "three")]));
    fixture.begin(4, "main").write("d", "four\n");

    let seen = fixture.look(vec![
        (2, after),
        (3, fixture.works(3)),
        (4, fixture.works(4)),
    ]);

    assert!(seen.conflicts().iter().all(|(_, with, _)| *with == 0));
    seen.why_not_known(About::Tasks(id(2), id(3)));
    assert_eq!(seen.found.not_known.len(), 1);
}

/// The same for a file that only the earlier task has renamed. The other one knows it by its old name.
#[test]
fn a_renamed_file_in_which_two_starts_are_in_conflict_is_not_known_if_both_have_changed_it() {
    let fixture = Fixture::new();
    let earlier = fixture.begin(1, "main");
    earlier.git(&["mv", "a", "g"]);
    let earlier = earlier.write("g", lines(&[(5, "earlier")]));
    let earlier = earlier.commit("a rename");
    let after = fixture.begin(2, &earlier);
    after.write("g", lines(&[(5, "earlier"), (20, "two")]));
    let after = Subject {
        start: Some(earlier),
        ..fixture.works(2)
    };
    fixture.repo.write("a", lines(&[(5, "main")]));
    fixture.repo.commit("main moved");
    let other = lines(&[(1, "three"), (5, "main")]);
    fixture.begin(3, "main").write("a", other);
    fixture.begin(4, "main").write("d", "four\n");

    let seen = fixture.look(vec![
        (2, after),
        (3, fixture.works(3)),
        (4, fixture.works(4)),
    ]);

    assert_eq!(seen.conflicts(), conflicts([(2, 0, "g")]));
    seen.why_not_known(About::Tasks(id(2), id(3)));
    assert_eq!(seen.found.not_known.len(), 1);
}

/// docs/terminal-ui/conflicts.md, "Only the own changes of a task count". Its agent has merged the base
/// branch into what it has of an earlier task, so no single commit has all that is not its own.
#[test]
fn a_task_after_another_one_that_took_the_base_branch_in_has_only_its_own_changes() {
    let fixture = Fixture::new();
    fixture.begin(3, "main").write("b", "three\n");
    fixture.begin(4, "main").write("a", lines(&[(20, "four")]));
    fixture.begin(5, "main").write("a", lines(&[(1, "five")]));
    let earlier = fixture.begin(1, "main");
    let earlier = earlier.write("b", "one\n").commit("a change");
    fixture.repo.write("a", lines(&[(20, "main")]));
    fixture.repo.commit("main moved");
    let after = fixture.begin(2, &earlier);
    after.set_user();
    after.git(&["merge", "--quiet", "--no-edit", "main"]);
    after.write("a", lines(&[(1, "two"), (20, "main")]));
    let after = Subject {
        start: Some(earlier),
        ..fixture.works(2)
    };
    let mut subjects = vec![(2, after)];
    subjects.extend([3, 4, 5].map(|task| (task, fixture.works(task))));

    let seen = fixture.look(subjects);

    let expected = conflicts([(4, 0, "a"), (2, 5, "a")]);
    assert_eq!(seen.conflicts(), expected);
    assert_eq!(seen.found.not_known, []);
}

/// #644, "Not known is never 'no conflict'". After a conflict with what the other task started with, Git
/// keeps only one of the two sides of a file that one has deleted.
#[test]
fn what_a_conflict_with_the_other_start_hides_is_not_known() {
    let fixture = Fixture::new();
    let bytes = |text: &str| format!("\0{text}");
    fixture.repo.write("binary", bytes("0")).commit("a binary");
    fixture.begin(1, "main").delete("a");
    fixture.begin(2, "main").write("binary", bytes("2"));
    fixture.begin(5, "main").delete("a");
    fixture.repo.write("a", lines(&[(1, "main")]));
    fixture.repo.write("binary", bytes("main"));
    fixture.repo.commit("main moved");
    let new = lines(&[(1, "main"), (20, "three")]);
    fixture.begin(3, "main").write("a", new);
    fixture.begin(4, "main").write("binary", bytes("4"));

    let subjects = [1, 2, 3, 4, 5].map(|task| (task, fixture.works(task)));
    let seen = fixture.look(subjects.into());

    let expected = conflicts([(1, 0, "a"), (2, 0, "binary"), (5, 0, "a"), (2, 4, "binary")]);
    assert_eq!(seen.conflicts(), expected);
    // Task 4 has not touched it.
    assert_eq!(seen.found.not_known.len(), 2);
    let expected =
        "both have changed a, and one of them conflicts there with what the other one started with";
    for pair in [About::Tasks(id(1), id(3)), About::Tasks(id(3), id(5))] {
        assert_eq!(seen.why_not_known(pair), expected);
    }
}

/// #644, "sides that have not changed start no Git". The worktrees are away, so whatever is read of
/// them would fail.
#[test]
fn a_task_with_the_same_sign_is_read_again_only_for_a_merge() {
    let fixture = Fixture::new();
    fixture.begin(1, "main").write("a", lines(&[(1, "one")]));
    fixture.begin(2, "main").write("a", lines(&[(1, "two")]));
    let last = fixture.look_again([(1, Some(1)), (2, Some(1))], &Merges::default(), ROOM);
    let both = conflicts([(1, 2, "a")]);
    assert_eq!(last.conflicts(), both);

    let move_all = |from: &str, to: &str| {
        for task in ["1", "2"] {
            let [from, to] =
                [from, to].map(|name| fixture.home.path().join(name.to_owned() + task));
            fs::rename(from, to).unwrap();
        }
    };
    move_all("w", "away");
    let seen = fixture.look_again([(1, Some(1)), (2, Some(1))], &last.merges, ROOM);
    assert_eq!(
        (seen.conflicts(), &seen.found.not_known[..]),
        (both, &[][..])
    );
    assert_eq!(seen.found.tasks, last.found.tasks);
    // An agent that can have changed anything, and one that did something.
    for second in [None, Some(2)] {
        let seen = fixture.look_again([(1, second), (2, Some(1))], &seen.merges, ROOM);
        assert!(seen.why_not_known(About::Task(id(1))).contains("is gone"));
        assert_eq!(seen.found.not_known.len(), 1);
    }
    move_all("away", "w");

    // The next look has to write the files of task 2 again, because they are merged with others.
    let first = fixture.path(1).join("a");
    fs::write(&first, lines(&[(2, "one"), (20, "one")])).unwrap();
    let seen = fixture.look_again([(1, Some(2)), (2, Some(1))], &seen.merges, ROOM);
    assert_eq!(seen.conflicts(), conflicts([(1, 2, "a")]));
    assert_eq!(seen.found.not_known, []);

    // Somebody else has changed them.
    fs::write(&first, lines(&[(20, "one")])).unwrap();
    fs::write(fixture.path(2).join("a"), lines(&[(20, "two")])).unwrap();
    let seen = fixture.look_again([(1, Some(3)), (2, Some(1))], &seen.merges, ROOM);
    assert_eq!(seen.conflicts(), []);
    let why = seen.why_not_known(About::Tasks(id(1), id(2)));
    assert_eq!(why, "the files of task 2 have changed without its agent");
    let seen = fixture.look_again([(1, Some(3)), (2, Some(1))], &seen.merges, ROOM);
    assert_eq!(seen.conflicts(), conflicts([(1, 2, "a")]));

    // Each is merged with a new commit of the base branch, which needs its files.
    fixture.repo.write("a", lines(&[(20, "main")]));
    fixture.repo.commit("main moved");
    let seen = fixture.look_again([(1, Some(3)), (2, Some(1))], &seen.merges, ROOM);
    let expected = conflicts([(1, 0, "a"), (2, 0, "a"), (1, 2, "a")]);
    assert_eq!(seen.conflicts(), expected);
}

/// docs/terminal-ui/conflicts.md, "Nook begins with it the next time". Each worktree has half of what a
/// look may write.
#[test]
fn what_had_no_room_in_a_look_comes_first_in_the_next_one() {
    let fixture = Fixture::new();
    for (task, text) in [(1, "1111\n"), (2, "2222\n"), (3, "3333\n")] {
        fixture.begin(task, "main").write("new", text);
    }
    let all = [(1, 2, "new"), (1, 3, "new"), (2, 3, "new")];
    let no_room = "the new and changed files of all tasks have more than 0 MB, and a later look \
                   begins with it";
    // Agents that change something all the time.
    let mut last = Merges::default();
    for (expected, too_many) in [(all[0], 3), (all[1], 2), (all[2], 1)] {
        let seen = fixture.look_again([1, 2, 3].map(|task| (task, None)), &last, 10);
        assert_eq!(seen.conflicts(), conflicts([expected]));
        assert_eq!(seen.why_not_known(About::Task(id(too_many))), no_room);
        last = seen.merges;
    }
    // Agents that rest. What was found of two of them stays.
    let mut last = Merges::default();
    for expected in [1, 2, 3] {
        let seen = fixture.look_again([1, 2, 3].map(|task| (task, Some(1))), &last, 10);
        assert_eq!(seen.conflicts(), conflicts(all)[..expected]);
        last = seen.merges;
        if expected == 2 {
            // Of these two, one had no room any more, and still needs not be read anew.
            let pair = |one, other| (id(one), Some(id(other)));
            let next = last.turns.in_order(vec![pair(1, 2), pair(2, 3)]);
            assert_eq!(next, [pair(2, 3), pair(1, 2)]);
            assert_eq!(last.sides.len(), 3);
        }
    }
    // One that is broken has had its turn, also right after one that had no room.
    fixture.begin(4, "main");
    fs::remove_dir_all(fixture.path(4)).unwrap();
    let all = [1, 2, 3, 4].map(|task| (task, None));
    let turns = fixture.look_again(all, &Merges::default(), 10).merges.turns;
    let next = turns.in_order(vec![(id(4), None), (id(3), None)]);
    assert_eq!(next, [(id(3), None), (id(4), None)]);
}

/// #644, "A failure of one task leaves the others alone". Git says which files need a filter, and they
/// have more than all may have together.
#[test]
fn files_that_nook_does_not_write_take_no_room_from_the_others() {
    let fixture = Fixture::new();
    fixture.repo.write(".gitattributes", "large filter=x\n");
    fixture.repo.commit("attributes");
    for (task, file) in [(1, "large"), (2, "large"), (3, "new"), (4, "new")] {
        fixture
            .begin(task, "main")
            .write(file, format!("{task}111\n"));
    }
    let all = [1, 2, 3, 4].map(|task| (task, None));
    let seen = fixture.look_again(all, &Merges::default(), 10);
    assert_eq!(seen.conflicts(), conflicts([(3, 4, "new")]));
    for task in [1, 2] {
        let why = seen.why_not_known(About::Task(id(task)));
        assert_eq!(why, "large needs the filter \"x\"");
    }
    assert_eq!(seen.found.not_known.len(), 2);
}

/// #644, "If nothing changed on either side of a pair, its result holds". The worktrees are away, so
/// whatever is read of them would fail, and only Git knows where the changes of a task begin.
#[test]
fn a_move_of_the_base_branch_alone_loses_nothing_that_was_found_between_two_tasks() {
    let fixture = Fixture::new();
    let taken = fixture.begin(3, "main");
    let taken = taken.write("b", "three\n").commit("a change");
    let first = fixture.begin(1, "main");
    first.git(&["merge", "--quiet", "--ff-only", &taken]);
    first.write("a", lines(&[(1, "one")]));
    // It has a commit of its own, and is in the middle of a merge.
    let second = fixture.begin(2, "main");
    second.set_user();
    second.write("a", lines(&[(1, "two")])).commit("a change");
    second.git(&["merge", "--quiet", "--no-ff", "--no-commit", &taken]);
    let signs = [(1, Some(1)), (2, Some(1))];
    let seen = fixture.look_again(signs, &Merges::default(), ROOM);
    let between = conflicts([(1, 2, "a")]);
    assert_eq!(seen.conflicts(), between);
    let starts = |seen: &Seen| {
        let of = |task| seen.merges.sides[&id(task)].side.clone().unwrap().starts;
        [of(1), of(2)]
    };
    let old = vec![fixture.repo.head()];
    assert_eq!(starts(&seen), [old.clone(), old.clone()]);
    for task in [1, 2] {
        fs::rename(
            fixture.path(task),
            fixture.home.path().join(task.to_string()),
        )
        .unwrap();
    }

    fixture.repo.write("c", "c\n").commit("main moved");
    let base = fixture.repo.head();
    let seen = fixture.look_again(signs, &seen.merges, ROOM);
    assert_eq!(seen.conflicts(), between);
    // Only a merge with the new commit needs the files.
    let not_known = |seen: &Seen| {
        let about = seen.found.not_known.iter().map(|it| it.about);
        about.collect::<Vec<_>>()
    };
    let with_base = [1, 2].map(|task| About::Base(id(task)));
    assert_eq!(not_known(&seen), with_base);
    assert_eq!(seen.merges.sides[&id(1)].base, base);

    // Nobody can find out where they begin now, as if the time was over.
    let mut last = seen.merges.clone();
    for kept in last.sides.values_mut() {
        kept.parents = vec!["0123456789012345678901234567890123456789".to_owned()];
    }
    fixture.repo.write("c", "d\n").commit("main moved again");
    let failed = fixture.look_again(signs, &last, ROOM);
    assert_eq!(failed.conflicts(), between);
    assert_eq!(not_known(&failed), with_base);
    // The next look tries it again.
    assert_eq!(failed.merges.sides[&id(1)].base, base);

    // What both have taken from the third one is of the base branch now.
    fixture.repo.git(&["merge", "--quiet", "--no-edit", &taken]);
    let moved = fixture.look_again(signs, &seen.merges, ROOM);
    assert_eq!(starts(&moved), [vec![taken.clone()], vec![taken]]);
    assert_eq!(moved.conflicts(), between);
    assert_eq!(not_known(&moved), with_base);

    // Another setting can change what Git reads in a worktree.
    fixture.repo.git(&["config", "merge.renameLimit", "7"]);
    let seen = fixture.look_again(signs, &moved.merges, ROOM);
    assert_eq!(seen.conflicts(), []);
    assert_eq!(not_known(&seen), [1, 2].map(|task| About::Task(id(task))));
}

/// The same for a merge that hangs: Git reads the FIFO for a file that both have changed.
#[test]
fn a_pair_that_takes_all_of_the_time_does_not_come_first_again() {
    let fixture = Fixture::new();
    let ends = |task: u64, text: &str| {
        let worktree = fixture.begin(task, "main");
        let commit = worktree.write("a", lines(&[(1, text)])).commit("a change");
        let subject = Subject {
            start: Some(fixture.start(task)),
            changes: Own::Commit(commit),
        };
        (task, subject)
    };
    let subjects = vec![ends(1, "one"), ends(2, "two")];
    let attributes = fixture.home.path().join("attributes");
    make_fifo(&attributes);
    let path = attributes.to_str().unwrap();
    fixture.repo.git(&["config", "core.attributesFile", path]);
    let tasks = [1, 2].map(|task| Task {
        id: id(task),
        ..samples::task(TaskState::Running)
    });
    let all = [(id(1), None), (id(2), None), (id(1), Some(id(2)))];
    // Both had their turn with the base branch, so this one is the first.
    let mut turns = Merges::default().turns.next(&all);
    turns.had(all[0]);
    turns.had(all[1]);
    let last = Merges {
        turns,
        ..Merges::default()
    };
    let limits = Limits {
        each: LONG,
        all: Duration::from_secs(3),
        room: ROOM,
    };
    let seen = fixture.look_within(&tasks, subjects, &last, &Signs::new(), limits);
    seen.why_not_known(About::Tasks(id(1), id(2)));
    let next = seen.merges.turns.in_order(vec![all[2], all[0], all[1]]);
    assert_eq!(next, all);
}

/// docs/terminal-ui/conflicts.md, "Nook begins with it the next time". A FIFO makes a real Git hang until
/// the time of the whole look is over.
#[test]
fn what_had_no_time_in_a_look_comes_first_unless_it_had_all_of_the_time() {
    for hangs in [1, 2] {
        let fixture = Fixture::new();
        for task in [1, 2, 3] {
            fixture.begin(task, "main").write("new", "x\n");
        }
        let config = ["config", "extensions.worktreeConfig", "true"];
        fixture.repo.git(&config);
        let git_dir = fixture.repo.path().join(format!(".git/worktrees/w{hangs}"));
        make_fifo(&git_dir.join("config.worktree"));
        let tasks = [1, 2, 3].map(|task| Task {
            id: id(task),
            ..samples::task(TaskState::Running)
        });
        let subjects = [1, 2, 3].map(|task| (task, fixture.works(task)));
        let limits = Limits {
            each: LONG,
            all: Duration::from_secs(5),
            room: ROOM,
        };
        let (none, last) = (Signs::new(), Merges::default());
        let seen = fixture.look_within(&tasks, subjects.into(), &last, &none, limits);
        assert_eq!(seen.conflicts(), []);
        let with_base = [1, 2, 3].map(|task| (id(task), None));
        let next = seen.merges.turns.in_order(with_base.into());
        assert_eq!(next, [2, 3, 1].map(|task| (id(task), None)), "{hangs}");
    }
}

/// `merge.default` and `merge.renormalize` say how Git merges, and only Git reads them.
#[test]
fn the_settings_of_the_person_about_merges_count() {
    let fixture = Fixture::new();
    fixture
        .repo
        .write("f", "0\n")
        .write(".gitattributes", "f filter=x\n");
    fixture.repo.commit("attributes");
    let ends = |task: u64, text: &str| {
        let worktree = fixture.begin(task, "main");
        worktree.write("a", lines(&[(1, text)]));
        (task, worktree.write("f", text).commit("a change"))
    };
    let commits = [ends(1, "one"), ends(2, "two")];
    let look = || {
        let subjects = commits.clone().map(|(task, commit)| {
            let subject = Subject {
                start: Some(fixture.start(task)),
                changes: Own::Commit(commit),
            };
            (task, subject)
        });
        fixture.look(subjects.into())
    };
    let set = |name: &str, value: &str| fixture.repo.git(&["config", name, value]);
    assert_eq!(look().conflicts(), conflicts([(1, 2, "a f")]));
    // Git keeps the lines of both.
    set("merge.default", "union");
    let seen = look();
    assert_eq!((seen.conflicts(), seen.found.not_known.len()), (vec![], 0));
    set("merge.default", "x");
    let why = |seen: &Seen| seen.why_not_known(About::Tasks(id(1), id(2))).to_owned();
    assert_eq!(why(&look()), "a needs the merge driver \"x\"");
    set("merge.default", "text");
    set("merge.renormalize", "yes");
    // Both have changed `f` too, which needs the filter now. That does not hide the other file.
    let seen = look();
    assert_eq!(seen.conflicts(), conflicts([(1, 2, "a")]));
    assert_eq!(seen.found.not_known, []);
}

/// #644, "Not known is never 'no conflict'". Only Git can say that there is a conflict without a file.
#[test]
fn a_conflict_without_a_file_is_not_known() {
    let fixture = Fixture::new();
    for name in ["1", "2", "3", "4"] {
        let path = format!("dir/{name}");
        fixture.repo.write(&path, format!("{name}\n").repeat(9));
    }
    fixture.repo.commit("a directory");
    let split = fixture.begin(1, "main");
    fs::create_dir(split.path().join("x")).unwrap();
    fs::create_dir(split.path().join("y")).unwrap();
    for (name, to) in [("1", "x"), ("2", "x"), ("3", "y"), ("4", "y")] {
        let [from, to] = ["dir", to].map(|dir| split.path().join(dir).join(name));
        fs::rename(from, to).unwrap();
    }
    fixture.begin(2, "main").write("dir/new", "new\n");
    let seen = fixture.look([1, 2].map(|task| (task, fixture.works(task))).into());
    assert_eq!(seen.conflicts(), []);
    let why = seen.why_not_known(About::Tasks(id(1), id(2)));
    assert_eq!(why, "there is a conflict for which Git names no file");
}

/// Git refuses a path behind a link, and only it knows the files of a split index.
#[test]
fn a_link_in_place_of_a_directory_and_a_split_index_are_compared() {
    let fixture = Fixture::new();
    fixture.repo.write("dir/b", "b\n").commit("a directory");
    let linked = fixture.begin(1, "main");
    fs::remove_dir_all(linked.path().join("dir")).unwrap();
    std::os::unix::fs::symlink("elsewhere", linked.path().join("dir")).unwrap();
    fixture.begin(2, "main").write("dir/b", "two\n");
    // It is deleted for Git and still there as a new file.
    let untracked = fixture.begin(3, "main");
    untracked.git(&["rm", "--quiet", "--cached", "a"]);
    untracked.write("a", lines(&[(1, "three")]));
    let split = fixture.begin(4, "main");
    split.git(&["update-index", "--split-index"]);
    split.write("a", lines(&[(1, "four")]));
    let git_dir = fixture.repo.path().join(".git/worktrees/w4");
    let names = fs::read_dir(git_dir).unwrap();
    let mut names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    assert!(names.any(|name| name.starts_with("sharedindex.")));

    let seen = fixture.look([1, 2, 3, 4].map(|task| (task, fixture.works(task))).into());

    assert_eq!(seen.found.not_known, []);
    let found = seen.conflicts();
    let between: Vec<_> = found.iter().map(|(one, other, _)| (*one, *other)).collect();
    assert_eq!(between, [(1, 2), (3, 4)]);
    assert_eq!(found[1].2, "a");
    // Git calls it so only while it is in the way of the directory.
    assert!(!found[0].2.contains('~'), "{found:?}");
}

/// #644, "A submodule must not make the look fail". Git cannot tell whether one commit has the other
/// without the repository of the submodule, and calls that a conflict.
#[test]
fn two_commits_of_a_submodule_are_not_known_and_a_file_in_conflict_is() {
    let fixture = Fixture::new();
    let set = |repo: &TestRepo, digit: &str| {
        let entry = format!("160000,{},sub", digit.repeat(40));
        repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
    };
    let commit = |repo: &TestRepo| {
        repo.git(&["commit", "--quiet", "-m", "a change"]);
        repo.head()
    };
    set(&fixture.repo, "1");
    commit(&fixture.repo);
    let ends = |task: u64, digit: &str, line: Option<&str>| {
        let worktree = fixture.begin(task, "main");
        if let Some(text) = line {
            worktree.write("a", lines(&[(1, text)])).git(&["add", "a"]);
        }
        set(&worktree, digit);
        let subject = Subject {
            start: Some(fixture.start(task)),
            changes: Own::Commit(commit(&worktree)),
        };
        (task, subject)
    };
    let subjects = vec![
        ends(1, "2", Some("one")),
        ends(2, "3", None),
        ends(3, "4", Some("three")),
    ];
    let seen = fixture.look(subjects);
    assert_eq!(seen.conflicts(), conflicts([(1, 3, "a")]));
    for pair in [About::Tasks(id(1), id(2)), About::Tasks(id(2), id(3))] {
        let why = seen.why_not_known(pair);
        assert_eq!(why, "both have another commit of the submodule sub");
    }
    assert_eq!(seen.found.not_known.len(), 2);
}

#[test]
fn a_status_that_cannot_be_read_is_no_worktree_without_changes() {
    let entries: [(&[u8], &[u8]); 2] = [(b" M ", b"a"), (b"?? ", b"b c")];
    assert_eq!(read_status(b" M a\0?? b c\0"), Some(entries.into()));
    assert_eq!(read_status(b""), Some(Vec::new()));
    assert_eq!(read_status(b" M a\0??\0"), None);
}

#[test]
fn two_tasks_of_the_largest_size_have_room() {
    let mut room = Room::new(ROOM);
    room.take(MAX_BYTES).unwrap();
    room.take(MAX_BYTES).unwrap();
    room.take(0).unwrap();
    assert!(!room.was_full);
    let full = room.take(1).unwrap_err().to_string();
    assert!(
        full.contains("of all tasks have more than 200 MB"),
        "{full}"
    );
    assert!(room.was_full);
}

/// Only a real Git says less than it was asked for.
#[test]
fn a_file_whose_attributes_git_does_not_tell_is_an_error() {
    let fixture = Fixture::new();
    let ask = |path: &[u8]| {
        let git = git(fixture.repo.path(), [""; 0]);
        let found = attributes(git, fixture.home.path(), &["filter"], &[path]);
        found.map_err(|error| error.to_string())
    };
    let known = ["a", "filter", "unspecified"].map(str::to_owned);
    assert_eq!(ask(b"a"), Ok(known.into()));
    let expected = "Git does not say the attributes of each file".to_owned();
    assert_eq!(ask(b"a\0b"), Err(expected));
}

/// #644, "A failure of one task leaves the others alone" and "Not known is never 'no conflict'". Each
/// is something in a real repository that Git or the disk answers.
#[test]
fn what_cannot_be_read_is_not_known_and_the_others_are_still_compared() {
    let fixture = Fixture::new();
    let attributes = "filtered filter=x\n*.merged merge=x\n";
    fixture.repo.write(".gitattributes", attributes);
    fixture.repo.write("b.merged", "0\n").commit("attributes");
    let begin = |task| fixture.begin(task, "main");
    begin(1).write("a", lines(&[(1, "one")]));
    begin(2).write("a", lines(&[(1, "two")]));
    begin(3);
    fs::remove_dir_all(fixture.path(3)).unwrap();
    begin(4).write("filtered", "4\n");
    let large = File::create(begin(5).path().join("large")).unwrap();
    large.set_len(MAX_BYTES + 1).unwrap();
    let hidden = begin(6);
    hidden.git(&["update-index", "--assume-unchanged", "a"]);
    begin(7).git(&["checkout", "--quiet", "-b", "elsewhere"]);
    // It is there and the commit is not.
    let missing = Subject {
        changes: Own::Commit("0123456789012345678901234567890123456789".to_owned()),
        ..fixture.works(1)
    };
    begin(9).write("b.merged", "9\n");
    begin(10).write("b.merged", "10\n");
    let in_conflict = begin(11);
    in_conflict
        .write("a", lines(&[(1, "eleven")]))
        .commit("one");
    in_conflict.git(&["checkout", "--quiet", "-b", "other", "main"]);
    let other = in_conflict.write("a", lines(&[(1, "other")])).commit("two");
    in_conflict.git(&["checkout", "--quiet", "nook/11"]);
    let mut merge = git(in_conflict.path(), ["merge", "--quiet", &other]);
    assert_eq!(merge.output().unwrap().status.code(), Some(1));
    // Exactly as much as is allowed.
    let large = File::create(begin(12).path().join("large")).unwrap();
    large.set_len(MAX_BYTES).unwrap();
    // Without a sparse checkout, only somebody who hides a change sets this.
    let skipped = begin(13);
    skipped.git(&["update-index", "--skip-worktree", "a"]);
    skipped.write("a", lines(&[(1, "thirteen")]));
    let mut subjects: Vec<_> = { [1, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12, 13].into_iter() }
        .map(|task| (task, fixture.works(task)))
        .collect();
    subjects.insert(7, (8, missing));

    let seen = fixture.look(subjects);

    assert_eq!(seen.conflicts(), conflicts([(1, 2, "a")]));
    for (task, why) in [
        (3, "is gone"),
        (4, "filtered needs the filter \"x\""),
        (5, "its new and changed files have more than 100 MB"),
        (6, "a is hidden from Git"),
        (7, "its worktree is not on the branch nook/7"),
        (11, "a is in conflict"),
        (13, "a is hidden from Git"),
    ] {
        let said = seen.why_not_known(About::Task(id(task)));
        assert!(said.contains(why), "{task}: {said}");
    }
    let driver = seen.why_not_known(About::Tasks(id(9), id(10)));
    assert_eq!(driver, "b.merged needs the merge driver \"x\"");
    seen.why_not_known(About::Task(id(8)));
    assert_eq!(seen.found.not_known.len(), 9);
    let looked: Vec<_> = seen.found.tasks.iter().map(|looked| looked.task).collect();
    assert_eq!(looked, [1, 2, 9, 10, 12].map(id));
    // Each has had its turn, so what fails each time does not come before the others.
    let natural = pairs(&BTreeMap::new(), &(1..=13).map(id).collect::<Vec<_>>());
    assert_eq!(seen.merges.turns.in_order(natural.clone()), natural);
}

/// #644, "a Git that hangs". A FIFO makes a real one hang.
#[test]
fn a_git_that_hangs_is_given_up_and_the_others_are_still_compared() {
    let fixture = Fixture::new();
    fixture.begin(1, "main").write("a", lines(&[(1, "one")]));
    fixture.begin(2, "main").write("a", lines(&[(1, "two")]));
    fixture.begin(3, "main").write("a", lines(&[(1, "three")]));
    // Git reads this one in the second worktree only.
    let config = ["config", "extensions.worktreeConfig", "true"];
    fixture.repo.git(&config);
    let git_dir = fixture.repo.path().join(".git/worktrees/w2");
    make_fifo(&git_dir.join("config.worktree"));
    let tasks = [1, 2, 3].map(|task| Task {
        id: id(task),
        ..samples::task(TaskState::Running)
    });
    let subjects = [1, 2, 3].map(|task| (task, fixture.works(task)));

    let limit = Duration::from_secs(5);
    let seen = fixture.look_at(&tasks, subjects.into(), &Merges::default(), limit);

    assert_eq!(seen.conflicts(), conflicts([(1, 3, "a")]));
    let why = seen.why_not_known(About::Task(id(2)));
    assert!(why.ends_with("it took too long"), "{why}");
}

/// #644, "An agent that ... commits, or switches the branch while Nook looks". A FIFO stops Git in the
/// middle of the look until the agent has done it.
#[test]
fn a_branch_that_moves_during_the_look_is_not_known() {
    for switches in [false, true] {
        let fixture = Fixture::new();
        let agent = fixture.begin(1, "main");
        agent.write("a", lines(&[(1, "one")]));
        agent.git(&["branch", "other"]);
        let new = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "new"];
        let new = agent.git(&new);
        // Git reads it once it looks at the files, and not when it says what is checked out.
        let attributes = fixture.home.path().join("attributes");
        make_fifo(&attributes);
        let path = attributes.to_str().unwrap();
        fixture.repo.git(&["config", "core.attributesFile", path]);
        let (is_over, has_moved) = (AtomicBool::new(false), AtomicBool::new(false));
        let seen = thread::scope(|threads| {
            threads.spawn(|| {
                while !is_over.load(Ordering::Relaxed) {
                    // Fails unless Git reads now. It waits until this is dropped.
                    let mut open = OpenOptions::new();
                    let no_wait = OFlags::NONBLOCK.bits().cast_signed();
                    open.write(true).custom_flags(no_wait);
                    let Ok(_reads) = open.open(&attributes) else {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    };
                    if has_moved.swap(true, Ordering::Relaxed) {
                        continue;
                    }
                    if switches {
                        agent.git(&["symbolic-ref", "HEAD", "refs/heads/other"]);
                    } else {
                        agent.git(&["update-ref", "HEAD", new.trim()]);
                    }
                }
            });
            // Also after a panic, or the thread would never end.
            let _ends = OnDrop(|| is_over.store(true, Ordering::Relaxed));
            fixture.look(vec![(1, fixture.works(1))])
        });
        assert!(has_moved.into_inner());
        assert_eq!(seen.conflicts(), []);
        let why = seen.why_not_known(About::Task(id(1)));
        let expected = if switches {
            "its worktree is not on the branch nook/1"
        } else {
            "its branch moved while Nook looked"
        };
        assert_eq!(why, expected);
    }
}

/// #644, "Nothing that an agent could have written runs". Git is what would start it.
#[test]
fn no_program_of_the_settings_runs() {
    let fixture = Fixture::new();
    let ran = fixture.home.path().join("ran");
    let program = fixture.home.path().join("program");
    write_executable(&program, &format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
    let program = program.to_str().unwrap();
    fixture.begin(1, "main").write("a", lines(&[(1, "one")]));
    fixture.begin(2, "main").write("a", lines(&[(1, "two")]));
    let filtered = fixture.begin(3, "main");
    filtered.write("a", lines(&[(1, "three")]));
    filtered.write(".gitattributes", "* filter=x merge=x\n");
    for (name, value) in [
        ("core.fsmonitor", program),
        ("core.hooksPath", fixture.home.path().to_str().unwrap()),
        ("filter.x.clean", program),
        ("filter.x.process", program),
        ("merge.x.driver", program),
        ("merge.default", "x"),
        ("diff.external", program),
    ] {
        fixture.repo.git(&["config", name, value]);
    }
    for hook in ["post-index-change", "reference-transaction", "pre-commit"] {
        fs::copy(program, fixture.home.path().join(hook)).unwrap();
    }
    // The commands above can have run some of them.
    let _ = fs::remove_file(&ran);

    let seen = fixture.look([1, 2, 3].map(|task| (task, fixture.works(task))).into());

    assert!(!ran.exists());
    // Git itself would merge them with the program.
    assert_eq!(seen.conflicts(), []);
    let why = seen.why_not_known(About::Tasks(id(1), id(2)));
    assert_eq!(why, "a needs the merge driver \"x\"");
    let why = seen.why_not_known(About::Task(id(3)));
    assert!(why.contains("needs the filter \"x\""), "{why}");
}

/// #644, "A nested repository, a submodule, and a sparse checkout must not make the look fail". Git
/// decides what it shows of them.
#[test]
fn nested_repositories_and_sparse_checkouts_are_compared() {
    let fixture = Fixture::new();
    fixture.repo.write("dir/b", "b\n").commit("a directory");
    let nested = fixture.begin(1, "main");
    nested.write("a", lines(&[(1, "one")]));
    let inner = TestRepo::init(nested.path().join("inner"));
    inner.write("file", "x\n").commit("another repository");
    let _ = TestRepo::init(nested.path().join("empty"));
    let sparse = fixture.begin(2, "main");
    sparse.git(&["sparse-checkout", "set", "--no-cone", "/*", "!/dir/"]);
    assert!(!sparse.path().join("dir").exists());
    sparse.write("a", lines(&[(1, "two")]));
    // The sparse checkout has not deleted it.
    fixture.begin(3, "main").write("dir/b", "three\n");

    let seen = fixture.look([1, 2, 3].map(|task| (task, fixture.works(task))).into());

    assert_eq!(seen.conflicts(), conflicts([(1, 2, "a")]));
    assert_eq!(seen.found.not_known, []);
}

/// The same for a submodule, with one that the agent has worked in.
#[test]
fn a_submodule_is_compared_by_its_commit() {
    let fixture = crate::task_git::fixture::Fixture::new();
    let path = fixture.home.path().join("w1");
    let add = ["worktree", "add", "--quiet", "-b", "nook/1"];
    let place = [path.to_str().unwrap()];
    fixture.repo.git(&[&add[..], &place].concat());
    let worktree = TestRepo::at(path);
    let fill_in = ["submodule", "--quiet", "update", "--init", "sub"];
    worktree.git(&[&ALLOW_FILES[..], &fill_in].concat());
    let in_sub = |args: &[&str]| worktree.git(&[&["-C", "sub"], args].concat());
    let old = in_sub(&["rev-parse", "HEAD"]);
    worktree.write("sub/untracked", "x\n");
    let looks = || {
        let dir = fixture.home.path().join("look");
        fs::create_dir(&dir).unwrap();
        let tasks = BTreeMap::new();
        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: LONG,
            copy: Vec::new(),
            shared: Vec::new(),
        };
        let subject = Subject {
            start: Some(fixture.repo.head()),
            changes: Own::Worktree {
                path: worktree.path().to_owned(),
                branch: "nook/1".to_owned(),
                left_out: LeftOut::new(&config, None),
            },
        };
        let look = Look {
            repo: &fixture.repo.path().join(".git"),
            dir: &dir,
            base: "main",
            tasks: &tasks,
            subjects: BTreeMap::new(),
            signs: &Signs::new(),
            room: ROOM,
        };
        apart::share_objects(&dir, look.repo).unwrap();
        let mut room = Room::new(ROOM);
        let (commit, _) = look.commit_of(id(1), &subject, &mut room).unwrap();
        let is_changed = subject.start.as_ref() != Some(&commit);
        let entry = is_changed.then(|| {
            let own = dir.join("1");
            let entry = apart::git_at(&own).args(["ls-tree", &commit, "sub"]);
            entry.text().unwrap()
        });
        fs::remove_dir_all(&dir).unwrap();
        entry
    };
    // What is only in its files is no change of the task.
    assert_eq!(looks(), None);
    let new = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "new"];
    let new = in_sub(&new);
    let new = new.trim();
    assert_ne!(new, old.trim());
    in_sub(&["update-ref", "--no-deref", "HEAD", new]);
    assert_eq!(looks(), Some(format!("160000 commit {new}\tsub\n")));
}

/// Only the setup knows what it made, and Git has to show it as new first.
#[test]
fn what_the_setup_made_is_no_change() {
    let fixture = Fixture::new();
    fixture.begin(1, "main").write("made/file", "x\n");
    let prepared = WorktreePrepared {
        made: Some(MadeBySetup {
            directories: vec!["made".into()],
            ..MadeBySetup::default()
        }),
        ..WorktreePrepared::default()
    };
    let subject = |recorded| {
        let mut subject = fixture.works(1);
        if let Own::Worktree { left_out, .. } = &mut subject.changes {
            let config = config::Worktree {
                base: None,
                setup: None,
                setup_timeout: LONG,
                copy: Vec::new(),
                shared: Vec::new(),
            };
            *left_out = LeftOut::new(&config, recorded);
        }
        subject
    };
    // One with a change is merged with the base branch, and one without is not.
    let merges = |recorded| {
        fixture
            .look(vec![(1, subject(recorded))])
            .merges
            .files
            .len()
    };
    assert_eq!(merges(None), 1);
    assert_eq!(merges(Some(&prepared)), 0);
}

/// The whole look has failed if there is nothing to compare with, and nothing hides that.
#[test]
fn a_repository_without_the_base_branch_makes_the_look_fail() {
    let fixture = Fixture::new();
    fixture.repo.git(&["branch", "-m", "main", "trunk"]);
    let dir = fixture.home.path().join("look");
    fs::create_dir(&dir).unwrap();
    let look = Look {
        repo: &fixture.repo.path().join(".git"),
        dir: &dir,
        base: "main",
        tasks: &BTreeMap::new(),
        subjects: BTreeMap::new(),
        signs: &Signs::new(),
        room: ROOM,
    };
    let failed = look.run(UNIX_EPOCH, &Merges::default()).unwrap_err();
    assert_eq!(failed.to_string(), "there is no branch \"main\"");
}
