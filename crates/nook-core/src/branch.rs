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
    /// and so on. A name is not free if `used` has it or `is_in_the_way` says so.
    ///
    /// The case of `used` does not count, because a file system may not tell `Fix` from
    /// `fix`, and a name from [`BranchName::for_issue`] has only small letters. A name is
    /// not free either if it is a directory of a used one, as `fix` is of `fix/login`,
    /// because Git cannot have both.
    pub(crate) fn first_free(self, used: &[String], is_in_the_way: impl Fn(&Self) -> bool) -> Self {
        let is_free = |name: &Self| {
            let is_used = used.iter().any(|used| {
                let used = used.to_ascii_lowercase();
                let rest = used.strip_prefix(&name.0);
                rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            });
            !is_used && !is_in_the_way(name)
        };
        let mut name = self.clone();
        let mut number = 2;
        while !is_free(&name) {
            name = Self(format!("{}-{number}", self.0));
            number += 1;
        }
        name
    }

    /// Whether there cannot be a branch of this name next to `other`: both are the same, or one
    /// is a directory of the other. The case does not count, as in [`BranchName::first_free`].
    pub(crate) fn excludes(&self, other: &str) -> bool {
        let (name, other) = (self.0.to_ascii_lowercase(), other.to_ascii_lowercase());
        let is_in = |name: &str, directory: &str| {
            let rest = name.strip_prefix(directory);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        is_in(&name, &other) || is_in(&other, &name)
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
    // With a branch `nook`, Git could not create `nook/<id>` for any other task. The
    // others can mean a commit: `HEAD`, where the case may not count, and a hash.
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
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::{BranchName, default_branch, resolve_branch};
    use crate::Error;
    use crate::issue::Issue;
    use crate::task::TaskId;

    fn init_repo(dir: &Path) {
        let repo = TestRepo::init(dir);
        repo.write("README.md", "hello\n");
        repo.commit("initial commit");
    }

    #[test]
    fn a_branch_is_not_found_only_if_there_is_none() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let commit = repo.write("file", "x\n").commit("one");
        let is_missing = || {
            let error = resolve_branch(repo.path(), "a/b").unwrap_err();
            let is_missing = matches!(error, Error::BranchNotFound { .. });
            (is_missing, error.to_string())
        };
        assert!(is_missing().0);
        // Nobody can have a branch of such a name, and that is as certain.
        for name in ["main/x", "a..b", "no such", "main^"] {
            let error = resolve_branch(repo.path(), name).unwrap_err();
            let is_missing = matches!(error, Error::BranchNotFound { .. });
            assert!(is_missing, "{name}: {error}");
        }
        repo.git(&["branch", "a/b"]);
        let found = resolve_branch(repo.path(), "a/b").unwrap();
        assert_eq!(found, commit);

        // A link to itself cannot be read, also by root.
        let name = repo.path().join(".git/refs/heads/a/b");
        fs::remove_file(&name).unwrap();
        symlink("b", &name).unwrap();
        let (is_gone, why) = is_missing();
        assert!(!is_gone && why.contains("show-ref"), "{why}");

        fs::remove_file(&name).unwrap();
        fs::write(&name, repo.git(&["rev-parse", "HEAD^{tree}"]) + "\n").unwrap();
        let (is_gone, why) = is_missing();
        assert!(!is_gone && why.contains("cannot read its commit"), "{why}");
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
            assert_eq!(
                error.to_string(),
                format!("{name:?} is not a valid branch name")
            );
        }
    }

    #[test]
    fn the_default_name_uses_the_task_id() {
        let branch = BranchName::for_task(TaskId::new(7).unwrap());
        assert_eq!(branch.as_str(), "nook/7");
        assert_eq!(branch.dir_name(), "nook-7");
    }

    fn for_title(title: &str) -> String {
        let issue = Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: title.to_owned(),
            body: String::new(),
        };
        BranchName::for_issue(&issue).0
    }

    #[test]
    fn the_name_for_an_issue_has_the_words_of_its_title() {
        let like_a_hash = "a word that is as long as a hash of a co";
        for (title, name) in [
            ("Fix the login", "fix-the-login"),
            ("Test the heading of a step", "test-the-heading-of-a-step"),
            ("Añadir el menú", "anadir-el-menu"),
            // The accents are code points of their own.
            ("An\u{303}adir el menu\u{301}", "anadir-el-menu"),
            ("Use `src/**` in \"nook.toml\"", "use-src-in-nook-toml"),
            ("Don't say 'it’s done'", "dont-say-its-done"),
            ("  --force: `-x`...  ", "force-x"),
            ("refs/heads/a..b@{-1}~^:?*[\\.lock", "refs-heads-a-b-1-lock"),
            ("Ship it 🚀 — now", "ship-it-now"),
            ("Return 404", "return-404"),
            ("Nook crashes", "nook-crashes"),
            // A branch with one of these names would be in the way of others.
            ("Nook", "issue-52"),
            ("HEAD", "issue-52"),
            ("0123456789abcdef0123456789ABCDEF01234567", "issue-52"),
            ("0123456789abcdef", "0123456789abcdef"),
            (like_a_hash, "a-word-that-is-as-long-as-a-hash-of-a-co"),
        ] {
            assert_eq!(for_title(title), name, "{title:?}");
        }
    }

    #[test]
    fn a_title_that_is_not_only_latin_letters_gives_the_number_of_the_issue() {
        for title in [
            "ログインを直す",
            "OAuthのログインを直す",
            "로그인 수정",
            "Исправить login",
            "ＣＳＶ export",
            "Łatwy login",
            "",
            "???",
            "🚀",
        ] {
            assert_eq!(for_title(title), "issue-52", "{title:?}");
        }
    }

    #[test]
    fn a_long_title_is_cut_at_the_end_of_a_word() {
        let (long, short) = ("a".repeat(50), "b".repeat(4));
        let exact = format!("{long} {short}");
        assert_eq!(for_title(&exact), format!("{long}-{short}"));
        assert_eq!(for_title(&format!("{exact} c")), format!("{long}-{short}"));
        assert_eq!(for_title(&format!("{exact}b c")), long);
        // There is no end of a word to cut it at.
        assert_eq!(for_title(&"a".repeat(80)), "a".repeat(55));
    }

    #[test]
    fn git_accepts_the_names_from_titles() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        for title in [
            "--force", "a..b", "x.lock", "@{-1}", "a/", "HEAD", "@", "直す",
        ] {
            let name = for_title(title);
            assert!(BranchName::parse(repo.path(), &name).is_ok(), "{name:?}");
        }
    }

    proptest::proptest! {
        #[test]
        fn the_name_for_any_title_has_only_words_with_hyphens_between(title in ".{0,80}") {
            let name = for_title(&title);
            let is_plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            let is_word = |part: &str| !part.is_empty() && part.bytes().all(is_plain);
            proptest::prop_assert!(name.split('-').all(is_word), "{name:?}");
            proptest::prop_assert!(name.len() <= 55, "{name:?}");
        }
    }

    #[test]
    fn the_first_free_name_is_not_used_in_any_case_or_as_a_directory() {
        let first_free = |used: &[&str], in_the_way: &str| {
            let used: Vec<String> = used.iter().map(|&name| name.to_owned()).collect();
            let name = BranchName("fix".to_owned());
            name.first_free(&used, |name| name.0 == in_the_way).0
        };
        assert_eq!(first_free(&[], ""), "fix");
        assert_eq!(first_free(&["fixes", "a/fix", "fix-2"], ""), "fix");
        assert_eq!(first_free(&["fix"], ""), "fix-2");
        assert_eq!(first_free(&["FIX"], ""), "fix-2");
        assert_eq!(first_free(&["fix/login"], ""), "fix-2");
        assert_eq!(first_free(&["fix", "fix-2"], "fix-3"), "fix-4");
    }

    #[test]
    fn a_name_excludes_itself_in_any_case_and_what_is_above_or_below_it() {
        let name = BranchName("fix/Login".to_owned());
        for other in ["fix/login", "fix", "FIX/login/form"] {
            assert!(name.excludes(other), "{other}");
        }
        for other in ["fix/log", "fix/login-2", "fi", "login", "fix/other"] {
            assert!(!name.excludes(other), "{other}");
        }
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
