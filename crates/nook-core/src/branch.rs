//! The branches of a repository: the names that tasks may use, the default
//! branch, and the base branch.
//!
//! Only local refs are used and nothing is fetched.

use std::path::Path;

use crate::Error;
use crate::config::Config;
use crate::git::{git_line, run};
use crate::task::TaskId;

/// A valid name for the local branch of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchName(String);

impl BranchName {
    /// Checks that `name` is a branch name git accepts and that it stays what
    /// it was written as.
    ///
    /// Names such as `@{-1}`, which git would expand to another branch, are
    /// refused, and so are names that start with `-`, which git would take for
    /// an option.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidBranchName`] if the name is not valid and
    /// [`Error::Git`] if git cannot be run.
    pub fn parse(repo: &Path, name: &str) -> Result<Self, Error> {
        let invalid = || Error::InvalidBranchName {
            branch: name.to_owned(),
        };
        if name.starts_with('-') {
            return Err(invalid());
        }
        let output = run(repo, &["check-ref-format", "--branch", name])?;
        let expanded = String::from_utf8_lossy(&output.stdout);
        if output.status.success() && expanded.trim() == name {
            Ok(Self(name.to_owned()))
        } else {
            Err(invalid())
        }
    }

    /// The default branch name of a task, `nook/<id>`.
    #[must_use]
    pub fn for_task(id: TaskId) -> Self {
        Self(format!("nook/{id}"))
    }

    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name of the worktree directory: the branch name with every `/`
    /// replaced by `-`.
    #[must_use]
    pub fn dir_name(&self) -> String {
        self.0.replace('/', "-")
    }
}

/// The local branch that task branches start from: `worktree.base` if the
/// configuration sets it, else the repository's default branch.
///
/// # Errors
///
/// Returns [`Error::DefaultBranchNotFound`] if no default branch can be
/// determined, and [`Error::Git`] if git cannot be run.
pub fn base_branch(repo: &Path, config: &Config) -> Result<String, Error> {
    match &config.worktree.base {
        Some(base) => Ok(base.clone()),
        None => default_branch(repo),
    }
}

/// Returns the name of the repository's default branch.
///
/// Only local refs are consulted and nothing is fetched. The candidates, in
/// order, are the branch `origin/HEAD` points to, `init.defaultBranch`,
/// `main` and `master`. The first one that exists as a local branch wins.
///
/// # Errors
///
/// Returns [`Error::DefaultBranchNotFound`] if none of them exists, and
/// [`Error::Git`] if git cannot be run.
pub fn default_branch(repo: &Path) -> Result<String, Error> {
    let origin_head = git_line(
        repo,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    )?
    .and_then(|target| {
        target
            .strip_prefix("refs/remotes/origin/")
            .map(str::to_owned)
    });
    let configured = git_line(repo, &["config", "--get", "init.defaultBranch"])?;
    let fallbacks = ["main", "master"].map(str::to_owned);
    for name in [origin_head, configured]
        .into_iter()
        .flatten()
        .chain(fallbacks)
    {
        if resolve_branch(repo, &name).is_ok() {
            return Ok(name);
        }
    }
    Err(Error::DefaultBranchNotFound)
}

/// Resolves the local branch `branch` to the full hash of its commit.
pub(crate) fn resolve_branch(repo: &Path, branch: &str) -> Result<String, Error> {
    let not_found = || Error::BranchNotFound {
        branch: branch.to_owned(),
    };
    if branch.is_empty() || branch.starts_with('-') {
        return Err(not_found());
    }
    let spec = format!("refs/heads/{branch}^{{commit}}");
    git_line(repo, &["rev-parse", "--verify", "--quiet", &spec])?.ok_or_else(not_found)
}

/// Fails unless the local branch `branch` of task `id` still points to the
/// commit `checked`. `action` is what the failure refuses, such as `approved`.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if the branch is gone, [`Error::BranchMoved`]
/// if it points elsewhere, and [`Error::Git`] if git cannot be run.
pub(crate) fn ensure_at(
    repo: &Path,
    id: TaskId,
    branch: &str,
    checked: &str,
    action: &'static str,
) -> Result<(), Error> {
    let current = resolve_branch(repo, branch)?;
    if current == checked {
        return Ok(());
    }
    Err(Error::BranchMoved {
        id,
        branch: branch.to_owned(),
        checked: checked.to_owned(),
        current,
        action,
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::{BranchName, default_branch};
    use crate::Error;
    use crate::task::TaskId;

    fn init_repo(dir: &Path) {
        let repo = TestRepo::init(dir);
        repo.write("README.md", "hello\n");
        repo.commit("initial commit");
    }

    #[test]
    fn parse_accepts_a_slashed_name() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let branch = BranchName::parse(repo.path(), "feature/login").unwrap();
        assert_eq!(branch.as_str(), "feature/login");
        assert_eq!(branch.dir_name(), "feature-login");
    }

    #[test]
    fn parse_rejects_names_git_would_not_keep() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        for name in ["-x", "a..b", "@{-1}", "foo.lock", "", "a b"] {
            let error = BranchName::parse(repo.path(), name).unwrap_err();
            assert!(
                matches!(&error, Error::InvalidBranchName { branch } if branch == name),
                "{name:?} gave {error:?}"
            );
        }
    }

    #[test]
    fn the_default_name_uses_the_task_id() {
        let branch = BranchName::for_task(TaskId::new(7).unwrap());
        assert_eq!(branch.as_str(), "nook/7");
        assert_eq!(branch.dir_name(), "nook-7");
    }

    #[test]
    fn default_branch_prefers_main_and_falls_back_to_master() {
        let dir = TempHome::new();
        init_repo(dir.path());
        assert_eq!(default_branch(dir.path()).unwrap(), "main");

        git(dir.path(), &["branch", "-m", "main", "master"]);
        assert_eq!(default_branch(dir.path()).unwrap(), "master");

        git(dir.path(), &["branch", "-m", "master", "trunk"]);
        assert!(matches!(
            default_branch(dir.path()),
            Err(Error::DefaultBranchNotFound)
        ));
        git(dir.path(), &["config", "init.defaultBranch", "trunk"]);
        assert_eq!(default_branch(dir.path()).unwrap(), "trunk");
    }

    #[test]
    fn default_branch_follows_origin_head_only_when_the_local_branch_exists() {
        let dir = TempHome::new();
        init_repo(dir.path());
        git(dir.path(), &["branch", "develop"]);

        git(
            dir.path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        assert_eq!(default_branch(dir.path()).unwrap(), "develop");

        git(
            dir.path(),
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/gone",
            ],
        );
        assert_eq!(default_branch(dir.path()).unwrap(), "main");
    }
}
