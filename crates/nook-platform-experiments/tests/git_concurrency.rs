use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::sync::{Barrier, Mutex};
use std::thread;

use nook_platform_experiments::{os_version, report, run, version_of};
use nook_test_support::{TempHome, TestRepo, isolate_git};

const EXPERIMENT: &str = "git-concurrency";
const OPERATIONS: usize = 32;
const ROUNDS: usize = 20;
/// Linux runners failed in as few as 4 of 20 rounds, so the run that must fail
/// gets enough rounds to fail even then.
const RACE_ROUNDS: usize = 100;

#[derive(Debug, Default)]
struct Round {
    add_errors: Vec<String>,
    remove_errors: Vec<String>,
    /// Worktrees still registered after the round, besides the main worktree.
    stale_worktrees: usize,
}

impl Round {
    fn failed(&self) -> bool {
        !self.add_errors.is_empty() || !self.remove_errors.is_empty()
    }
}

fn classify_git_error(stderr: &str) -> String {
    let message = stderr
        .lines()
        .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
        .unwrap_or(stderr)
        .trim();
    let kinds = [
        (".lock", "lock file"),
        ("commondir", "failed to read another worktree's commondir"),
        ("gitdir", "failed to read another worktree's gitdir"),
        ("Invalid path", "invalid path in .git/worktrees"),
        (
            "already registered",
            "missing but already registered worktree",
        ),
        ("is not a working tree", "not a working tree"),
        ("already exists", "already exists"),
    ];
    kinds
        .iter()
        .find(|(pattern, _)| message.contains(pattern))
        .map_or_else(
            || format!("other: {message}"),
            |(_, kind)| (*kind).to_owned(),
        )
}

struct Outcome {
    succeeded: Vec<usize>,
    error_kinds: Vec<String>,
}

/// Runs git in `repo` once per index, with the arguments `args(index)`, from
/// threads that start together. With `serial`, each run holds that lock, as
/// #16's per-project lock would.
fn at_once(
    repo: &Path,
    indexes: &[usize],
    args: impl Fn(usize) -> Vec<String> + Sync,
    serial: Option<&Mutex<()>>,
) -> Outcome {
    let barrier = Barrier::new(indexes.len());
    let results: Vec<(usize, Result<(), String>)> = thread::scope(|scope| {
        let handles: Vec<_> = indexes
            .iter()
            .map(|&index| {
                let (barrier, args) = (&barrier, &args);
                scope.spawn(move || {
                    let args = args(index);
                    barrier.wait();
                    let _guard =
                        serial.map(|mutex| mutex.lock().expect("the lock is not poisoned"));
                    let mut git = Command::new("git");
                    isolate_git(&mut git).current_dir(repo).args(&args);
                    let output = run(&mut git);
                    let result = if output.status.success() {
                        Ok(())
                    } else {
                        Err(classify_git_error(&String::from_utf8_lossy(&output.stderr)))
                    };
                    (index, result)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("the thread should not panic"))
            .collect()
    });
    let mut outcome = Outcome {
        succeeded: Vec::new(),
        error_kinds: Vec::new(),
    };
    for (index, result) in results {
        match result {
            Ok(()) => outcome.succeeded.push(index),
            Err(kind) => outcome.error_kinds.push(kind),
        }
    }
    outcome
}

fn round(n: usize, serial: Option<&Mutex<()>>) -> Round {
    let dir = TempHome::new();
    let repo = TestRepo::init(dir.path().join("repo"));
    repo.write("README", "experiment\n")
        .commit("Initial commit");
    let worktree = |index: usize| {
        let path = dir.path().join(format!("wt{index}"));
        path.to_str()
            .expect("the temporary path is UTF-8")
            .to_owned()
    };
    let indexes: Vec<usize> = (0..n).collect();

    let added = at_once(
        repo.path(),
        &indexes,
        |index| {
            let branch = format!("task-{index}");
            [
                "worktree",
                "add",
                "--quiet",
                "-b",
                &branch,
                &worktree(index),
            ]
            .map(str::to_owned)
            .to_vec()
        },
        serial,
    );
    let removed = at_once(
        repo.path(),
        &added.succeeded,
        |index| {
            ["worktree", "remove", "--force", &worktree(index)]
                .map(str::to_owned)
                .to_vec()
        },
        serial,
    );
    let worktrees = repo.git(&["worktree", "list"]).lines().count();
    Round {
        add_errors: added.error_kinds,
        remove_errors: removed.error_kinds,
        stale_worktrees: worktrees - 1,
    }
}

fn tally<'a>(errors: impl Iterator<Item = &'a String>) -> BTreeMap<&'a str, usize> {
    let mut counts = BTreeMap::new();
    for error in errors {
        *counts.entry(error.as_str()).or_default() += 1;
    }
    counts
}

#[test]
#[ignore = "slow: runs 100 rounds of 32 parallel worktree operations"]
fn unserialized_worktree_operations_fail() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    report(EXPERIMENT, &version_of("git", &["--version"]));
    let rounds: Vec<Round> = (0..RACE_ROUNDS).map(|_| round(OPERATIONS, None)).collect();

    let failed = rounds.iter().filter(|round| round.failed()).count();
    let adds = tally(rounds.iter().flat_map(|round| &round.add_errors));
    let removes = tally(rounds.iter().flat_map(|round| &round.remove_errors));
    let per_round: Vec<usize> = rounds
        .iter()
        .map(|round| round.add_errors.len() + round.remove_errors.len())
        .collect();
    let dirty = rounds
        .iter()
        .filter(|round| round.stale_worktrees > 0)
        .count();
    report(
        EXPERIMENT,
        &format!("unserialized, {OPERATIONS} at once: {failed} of {RACE_ROUNDS} rounds failed"),
    );
    report(EXPERIMENT, &format!("failures per round: {per_round:?}"));
    report(EXPERIMENT, &format!("add errors by kind: {adds:?}"));
    report(EXPERIMENT, &format!("remove errors by kind: {removes:?}"));
    report(
        EXPERIMENT,
        &format!("rounds that left a worktree registered: {dirty} of {RACE_ROUNDS}"),
    );
    assert!(
        failed > 0,
        "no round failed, so a stress test could not detect the race"
    );
}

#[test]
#[ignore = "slow: runs 20 rounds at each of 2, 4, 8, 16, 32, and 64 parallel operations"]
fn smallest_parallelism_that_fails() {
    for n in [2, 4, 8, 16, 32, 64] {
        let rounds: Vec<Round> = (0..ROUNDS).map(|_| round(n, None)).collect();
        let failed = rounds.iter().filter(|round| round.failed()).count();
        let errors: usize = rounds
            .iter()
            .map(|round| round.add_errors.len() + round.remove_errors.len())
            .sum();
        report(
            EXPERIMENT,
            &format!(
                "unserialized, {n:>2} at once: {failed:>2} of {ROUNDS} rounds failed, {errors} errors"
            ),
        );
    }
}

#[test]
#[ignore = "slow: runs 20 rounds of 32 worktree operations one at a time"]
fn serialized_worktree_operations_never_fail() {
    let serial = Mutex::new(());
    let rounds: Vec<Round> = (0..ROUNDS)
        .map(|_| round(OPERATIONS, Some(&serial)))
        .collect();
    let errors: Vec<&String> = rounds
        .iter()
        .flat_map(|round| round.add_errors.iter().chain(&round.remove_errors))
        .collect();
    report(
        EXPERIMENT,
        &format!(
            "serialized, {OPERATIONS} threads: {} errors in {ROUNDS} rounds",
            errors.len()
        ),
    );
    assert!(errors.is_empty(), "{errors:?}");
    for round in &rounds {
        assert_eq!(
            round.stale_worktrees, 0,
            "only the main worktree should be left"
        );
    }
}
