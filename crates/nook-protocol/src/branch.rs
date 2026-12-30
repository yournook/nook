//! The names of the branches of tasks.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::issue::Issue;
use crate::task::TaskId;

/// The longest name that is made from a title. With a number after it, the message
/// that a task was created still fits into a row of 80 columns.
const LONGEST_FROM_TITLE: usize = 55;

/// A valid name for the local branch of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchName(pub String);

impl BranchName {
    /// The default branch name of a task, `nook/<id>`.
    #[must_use]
    pub fn for_task(id: TaskId) -> Self {
        Self(format!("nook/{id}"))
    }

    /// The branch name `name`, of which the caller knows that Git accepts it.
    #[must_use]
    pub fn accepted(name: &str) -> Self {
        Self(name.to_owned())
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
    #[must_use]
    pub fn first_free(self, used: &[String], is_in_the_way: impl Fn(&Self) -> bool) -> Self {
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
    #[must_use]
    pub fn excludes(&self, other: &str) -> bool {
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
#[must_use]
pub fn is_in(name: &str, directory: &str) -> bool {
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

#[cfg(test)]
mod tests;
