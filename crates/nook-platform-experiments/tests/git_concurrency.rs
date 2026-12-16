//! Experiment 5 (#16): what goes wrong when many `git worktree add` and
//! `git worktree remove` run at once on one repository, and does running them
//! one at a time prevent it?
//!
//! Each round uses a new repository. It adds `n` worktrees at once (each on a
//! new branch), then removes at once the ones that were added.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Barrier, Mutex};
use std::thread;

use nook_platform_experiments::{
    git, git_ok, init_repo, os_version, report, run, short_temp_dir, version_of,
};

const EXPERIMENT: &str = "git-concurrency";
const OPERATIONS: usize = 32;
const ROUNDS: usize = 20;

#[derive(Debug, Default)]
struct Round {
    /// The kind of each failed `worktree add`.
    add_errors: Vec<String>,
    /// The kind of each failed `worktree remove` of a worktree that was added.
    remove_errors: Vec<String>,
    /// Lines of `git worktree list` after the round, the main worktree included.
    worktrees_left: usize,
}

impl Round {
    fn failed(&self) -> bool {
        !self.add_errors.is_empty() || !self.remove_errors.is_empty()
    }
}

/// Names the kind of a Git error, without the paths and names that differ
/// between operations.
fn kind(stderr: &str) -> String {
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

/// Runs `git args` in `repo` from `n` threads that start together, each with
/// its index in place of `{}`. When `serial` is given, each operation holds it,
/// as #16's per-project lock would. Returns the indexes that succeeded and the
/// kinds of the failures.
fn at_once(
    repo: &Path,
    indexes: &[usize],
    args: &[&str],
    serial: Option<&Mutex<()>>,
) -> (Vec<usize>, Vec<String>) {
    let barrier = Barrier::new(indexes.len());
    let results: Vec<(usize, Result<(), String>)> = thread::scope(|scope| {
        let handles: Vec<_> = indexes
            .iter()
            .map(|&index| {
                let barrier = &barrier;
                scope.spawn(move || {
                    let args: Vec<String> = args
                        .iter()
                        .map(|arg| arg.replace("{}", &index.to_string()))
                        .collect();
                    barrier.wait();
                    let _guard =
                        serial.map(|mutex| mutex.lock().expect("the lock is not poisoned"));
                    let output = run(git(repo).args(&args));
                    let result = if output.status.success() {
                        Ok(())
                    } else {
                        Err(kind(&String::from_utf8_lossy(&output.stderr)))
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
    let mut succeeded = Vec::new();
    let mut errors = Vec::new();
    for (index, result) in results {
        match result {
            Ok(()) => succeeded.push(index),
            Err(kind) => errors.push(kind),
        }
    }
    (succeeded, errors)
}

fn round(n: usize, serial: Option<&Mutex<()>>) -> Round {
    let dir = short_temp_dir();
    let repo = dir.path().join("repo");
    init_repo(&repo);
    let worktree = dir.path().join("wt{}");
    let worktree = worktree.to_str().expect("the temporary path is UTF-8");
    let indexes: Vec<usize> = (0..n).collect();

    let (added, add_errors) = at_once(
        &repo,
        &indexes,
        &["worktree", "add", "--quiet", "-b", "task-{}", worktree],
        serial,
    );
    let (_, remove_errors) = at_once(
        &repo,
        &added,
        &["worktree", "remove", "--force", worktree],
        serial,
    );
    let worktrees_left = git_ok(&repo, &["worktree", "list"]).lines().count();
    Round {
        add_errors,
        remove_errors,
        worktrees_left,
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
#[ignore = "slow: runs 20 rounds of 32 parallel worktree operations"]
fn unserialized_worktree_operations_fail() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    report(EXPERIMENT, &version_of("git", &["--version"]));
    let rounds: Vec<Round> = (0..ROUNDS).map(|_| round(OPERATIONS, None)).collect();

    let failed = rounds.iter().filter(|round| round.failed()).count();
    let adds = tally(rounds.iter().flat_map(|round| &round.add_errors));
    let removes = tally(rounds.iter().flat_map(|round| &round.remove_errors));
    let per_round: Vec<usize> = rounds
        .iter()
        .map(|round| round.add_errors.len() + round.remove_errors.len())
        .collect();
    let dirty = rounds
        .iter()
        .filter(|round| round.worktrees_left > 1)
        .count();
    report(
        EXPERIMENT,
        &format!("unserialized, {OPERATIONS} at once: {failed} of {ROUNDS} rounds failed"),
    );
    report(EXPERIMENT, &format!("failures per round: {per_round:?}"));
    report(EXPERIMENT, &format!("add errors by kind: {adds:?}"));
    report(EXPERIMENT, &format!("remove errors by kind: {removes:?}"));
    report(
        EXPERIMENT,
        &format!("rounds that left a worktree registered: {dirty} of {ROUNDS}"),
    );
    assert!(
        failed > 0,
        "no round failed, so a stress test could not detect the race"
    );
}

#[test]
#[ignore = "slow: runs 20 rounds at each of 2, 4, 8, 16, and 32 parallel operations"]
fn smallest_parallelism_that_fails() {
    for n in [2, 4, 8, 16, 32] {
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
            round.worktrees_left, 1,
            "only the main worktree should be left"
        );
    }
}
