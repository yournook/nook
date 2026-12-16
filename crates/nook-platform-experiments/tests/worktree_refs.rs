//! Experiment 6 (#34): do ref changes made inside a worktree change the
//! original repository's refs, and does `git for-each-ref` there see them?

use std::fs;
use std::path::{Path, PathBuf};

use nook_platform_experiments::{
    git, git_ok, init_repo, os_version, report, run, short_temp_dir, version_of,
};

const EXPERIMENT: &str = "worktree-refs";

/// A repository with `main` checked out, and a task worktree on `task`.
fn repo_with_worktree(dir: &Path) -> (PathBuf, PathBuf) {
    let repo = dir.join("repo");
    let worktree = dir.join("wt");
    init_repo(&repo);
    git_ok(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "task",
            worktree.to_str().expect("UTF-8 path"),
        ],
    );
    (repo, worktree)
}

fn refs(repo: &Path) -> String {
    git_ok(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/tags",
        ],
    )
}

#[test]
fn update_ref_in_a_worktree_moves_main_in_the_repository() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    report(EXPERIMENT, &version_of("git", &["--version"]));
    let dir = short_temp_dir();
    let (repo, worktree) = repo_with_worktree(dir.path());
    let old_main = git_ok(&repo, &["rev-parse", "refs/heads/main"]);

    fs::write(worktree.join("agent.txt"), "agent\n").expect("the file should be written");
    git_ok(&worktree, &["add", "agent.txt"]);
    git_ok(&worktree, &["commit", "--quiet", "-m", "Agent commit"]);
    let agent_commit = git_ok(&worktree, &["rev-parse", "HEAD"]);
    git_ok(&worktree, &["update-ref", "refs/heads/main", &agent_commit]);
    git_ok(&worktree, &["tag", "agent-tag"]);

    let repo_refs = refs(&repo);
    report(
        EXPERIMENT,
        &format!("for-each-ref in the repository:\n{repo_refs}"),
    );
    assert_eq!(
        git_ok(&repo, &["rev-parse", "refs/heads/main"]),
        agent_commit
    );
    assert_ne!(old_main, agent_commit);
    assert!(repo_refs.contains(&format!("refs/heads/main {agent_commit}")));
    assert!(repo_refs.contains(&format!("refs/tags/agent-tag {agent_commit}")));
    report(
        EXPERIMENT,
        "update-ref refs/heads/main and git tag in a worktree change the repository's refs",
    );
}

#[test]
fn a_commit_on_main_from_a_worktree_moves_main_in_the_repository() {
    let dir = short_temp_dir();
    let (repo, worktree) = repo_with_worktree(dir.path());

    // Git refuses to check out a branch that another worktree has checked out.
    let refused = run(git(&worktree).args(["checkout", "main"]));
    let refusal = String::from_utf8_lossy(&refused.stderr);
    report(
        EXPERIMENT,
        &format!(
            "`git checkout main` in the worktree: {}, {}",
            refused.status,
            refusal.trim()
        ),
    );
    assert!(!refused.status.success());

    // An agent can still override that, or detach and move main afterwards.
    git_ok(
        &worktree,
        &["checkout", "--quiet", "--ignore-other-worktrees", "main"],
    );
    fs::write(worktree.join("agent.txt"), "agent\n").expect("the file should be written");
    git_ok(&worktree, &["add", "agent.txt"]);
    git_ok(
        &worktree,
        &["commit", "--quiet", "-m", "Agent commit on main"],
    );
    let agent_commit = git_ok(&worktree, &["rev-parse", "HEAD"]);

    assert_eq!(
        git_ok(&repo, &["rev-parse", "refs/heads/main"]),
        agent_commit
    );
    assert!(refs(&repo).contains(&format!("refs/heads/main {agent_commit}")));
    report(
        EXPERIMENT,
        "`checkout --ignore-other-worktrees main` and a commit in the worktree move the repository's main",
    );
}
