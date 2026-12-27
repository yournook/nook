//! The branches of a repository: the names that tasks may use, the default
//! branch, and the base branch.
//!
//! Only local refs are used and nothing is fetched.

mod default;

use std::path::Path;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::Error;
use crate::git::git;
use crate::issue::Issue;
use crate::task::TaskId;

pub use default::default_branch;
pub(crate) use default::default_branch_at;

/// The longest name that is made from a title. With a number after it, the message
/// that a task was created still fits into a row of 80 columns.
const LONGEST_FROM_TITLE: usize = 55;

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
    /// Fails if the name is not valid or git cannot be run.
    pub fn parse(repo: &Path, name: &str) -> Result<Self, Error> {
        let invalid = || Error::other(format!("{name:?} is not a valid branch name"));
        if name.starts_with('-') {
            return Err(invalid());
        }
        let output = git(repo, ["check-ref-format", "--branch", name]).output()?;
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

    /// The name for the branch of a task from `issue`: the words of its title in kebab
    /// case, such as `fix-the-login`, or else `issue-<number>`.
    ///
    /// Git accepts the name, whatever the title is. A title gives no name if it has a
    /// letter or a digit that is not ASCII, also without its accents, because what is
    /// left of it could say something else.
    #[must_use]
    pub fn for_issue(issue: &Issue) -> Self {
        Self(from_title(&issue.title).unwrap_or_else(|| format!("issue-{}", issue.number)))
    }

    /// This name if it is free, or else the first free one of `<name>-2`, `<name>-3`,
    /// and so on. A name is not free if `used` has it or `is_in_the_way` says so, which must
    /// not be so for every name.
    ///
    /// A name is not free either if it is a directory of a used one, as `fix` is of
    /// `fix/login`, because Git cannot have both. If a used name is a directory of this one, as
    /// `nook` is of `nook/12`, no number helps, so the name is `nook-12` instead, and the
    /// numbers come after that.
    pub(crate) fn first_free(self, used: &[String], is_in_the_way: impl Fn(&Self) -> bool) -> Self {
        // A number changes only the last part of a name, so what is above this one is above all
        // of them, and nothing is above one without a `/`. After this, each used name can take
        // only one of them, so the loop ends.
        let first = match self.0.rsplit_once('/') {
            Some((directory, _)) if used.iter().any(|used| is_in(directory, used)) => {
                Self(self.dir_name())
            }
            _ => self,
        };
        let is_free =
            |name: &Self| !used.iter().any(|used| is_in(used, &name.0)) && !is_in_the_way(name);
        let mut name = first.clone();
        let mut number = 2;
        while !is_free(&name) {
            name = Self(format!("{}-{number}", first.0));
            number += 1;
        }
        name
    }

    /// Whether there cannot be a branch of this name next to `other`: both are the same, or one
    /// is a directory of the other.
    pub(crate) fn excludes(&self, other: &str) -> bool {
        is_in(&self.0, other) || is_in(other, &self.0)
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

/// Whether the branch `name` is `directory` or below it. The case does not count, because a file
/// system may not tell `Fix` from `fix`.
fn is_in(name: &str, directory: &str) -> bool {
    let (name, directory) = (name.to_ascii_lowercase(), directory.to_ascii_lowercase());
    let rest = name.strip_prefix(&directory);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The words of `title` in kebab case, as far as they fit, or `None` if they give no
/// name for a branch.
fn from_title(title: &str) -> Option<String> {
    // An apostrophe is inside a word: `don't` becomes `dont`.
    let plain = title
        .nfd()
        .filter(|&char| !is_combining_mark(char) && !matches!(char, '\'' | '’'));
    let plain: String = plain.map(|char| char.to_ascii_lowercase()).collect();
    let is_foreign = |char: char| char.is_alphanumeric() && !char.is_ascii();
    if plain.contains(is_foreign) {
        return None;
    }
    let mut words = plain
        .split(|char: char| !char.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    let mut name = words.next()?.to_owned();
    name.truncate(LONGEST_FROM_TITLE);
    for word in words {
        if name.len() + 1 + word.len() > LONGEST_FROM_TITLE {
            break;
        }
        name.push('-');
        name.push_str(word);
    }
    // With a branch `nook`, no other task could get `nook/<id>`. The others can mean a
    // commit: `HEAD`, where the case may not count, and a hash.
    let is_hash = name.len() == 40 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    (name != "nook" && name != "head" && !is_hash).then_some(name)
}

/// The names of the local branches, and of those on `origin` as far as the repository
/// knows them. A new branch with the name of one on `origin` could not be pushed.
pub(crate) fn known_names(repo: &Path) -> Result<Vec<String>, Error> {
    const LOCAL: &str = "refs/heads/";
    const ORIGIN: &str = "refs/remotes/origin/";
    let refs = git(repo, ["for-each-ref", "--format=%(refname)", LOCAL, ORIGIN]).text()?;
    let names = refs.lines().filter_map(|name| {
        name.strip_prefix(LOCAL)
            .or_else(|| name.strip_prefix(ORIGIN))
    });
    Ok(names.map(str::to_owned).collect())
}

/// Resolves the local branch `branch` to the full hash of its commit.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] only if it is certain that there is no such branch, and
/// another error if it cannot be read now.
pub(crate) fn resolve_branch(repo: &Path, branch: &str) -> Result<String, Error> {
    let not_found = || Error::BranchNotFound {
        branch: branch.to_owned(),
    };
    if branch.is_empty() || branch.starts_with('-') {
        return Err(not_found());
    }
    let name = format!("refs/heads/{branch}");
    let spec = format!("{name}^{{commit}}");
    let commit = git(repo, ["rev-parse", "--verify", "--quiet", &spec]).line()?;
    if let Some(commit) = commit {
        return Ok(commit);
    }
    // Git says the same of a ref that it cannot read. This tells them apart.
    Err(if exists(repo, &name)? {
        Error::other(format!(
            "the branch {branch:?} is there, but Git cannot read its commit"
        ))
    } else {
        not_found()
    })
}

/// Whether there is a ref `name`, also one that names no commit. Fails if it cannot be read.
fn exists(repo: &Path, name: &str) -> Result<bool, Error> {
    let look = |name: &str| {
        let mut look = git(repo, ["show-ref", "--exists", name]);
        let output = look.output()?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(2) => Ok(false),
            _ => Err(look.failure(&output)),
        }
    };
    look(name).or_else(|error| {
        // Git fails also for `main/x` if there is `main`, and then there can be none.
        let mut above = Path::new(name).ancestors().skip(1).filter_map(Path::to_str);
        let is_impossible = above.any(|name| look(name).is_ok_and(|exists| exists));
        if is_impossible { Ok(false) } else { Err(error) }
    })
}

/// Fails unless the local branch `branch` of task `id` still points to the
/// commit `checked`. `action` is what the failure refuses, such as `approved`.
///
/// # Errors
///
/// Returns [`Error::BranchNotFound`] if the branch is gone. Also fails if it points
/// elsewhere or git cannot be run.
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
    Err(Error::other(format!(
        "the branch {branch:?} of task {id} points to {current}, but the commit that was checked \
         is {checked}, so the task was not {action}"
    )))
}

#[cfg(test)]
mod tests;
