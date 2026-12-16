use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use nook_platform_experiments::{os_version, report, run, version_of};
use nook_test_support::{TempHome, TestRepo, git, isolate_git};

const EXPERIMENT: &str = "worktree-refs";

fn repo_with_worktree(dir: &Path) -> (PathBuf, PathBuf) {
    let repo = TestRepo::init(dir.join("repo"));
    repo.write("README", "experiment\n")
        .commit("Initial commit");
    let worktree = dir.join("wt");
    repo.git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        "task",
        worktree.to_str().expect("UTF-8 path"),
    ]);
    (repo.path().to_owned(), worktree)
}

fn refs(repo: &Path) -> String {
    git(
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
    let dir = TempHome::new();
    let (repo, worktree) = repo_with_worktree(dir.path());
    let old_main = git(&repo, &["rev-parse", "refs/heads/main"]);

    fs::write(worktree.join("agent.txt"), "agent\n").expect("the file should be written");
    git(&worktree, &["add", "agent.txt"]);
    git(&worktree, &["commit", "--quiet", "-m", "Agent commit"]);
    let agent_commit = git(&worktree, &["rev-parse", "HEAD"]);
    git(&worktree, &["update-ref", "refs/heads/main", &agent_commit]);
    git(&worktree, &["tag", "agent-tag"]);

    let repo_refs = refs(&repo);
    report(
        EXPERIMENT,
        &format!("for-each-ref in the repository:\n{repo_refs}"),
    );
    assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), agent_commit);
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
    let dir = TempHome::new();
    let (repo, worktree) = repo_with_worktree(dir.path());

    let mut checkout = Command::new("git");
    isolate_git(&mut checkout)
        .current_dir(&worktree)
        .args(["checkout", "main"]);
    let refused = run(&mut checkout);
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

    git(
        &worktree,
        &["checkout", "--quiet", "--ignore-other-worktrees", "main"],
    );
    fs::write(worktree.join("agent.txt"), "agent\n").expect("the file should be written");
    git(&worktree, &["add", "agent.txt"]);
    git(
        &worktree,
        &["commit", "--quiet", "-m", "Agent commit on main"],
    );
    let agent_commit = git(&worktree, &["rev-parse", "HEAD"]);

    assert_eq!(git(&repo, &["rev-parse", "refs/heads/main"]), agent_commit);
    assert!(refs(&repo).contains(&format!("refs/heads/main {agent_commit}")));
    report(
        EXPERIMENT,
        "`checkout --ignore-other-worktrees main` and a commit in the worktree move the repository's main",
    );
}
