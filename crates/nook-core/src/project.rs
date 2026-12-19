//! The project registry, `~/.nook/projects.toml`.
//!
//! A project is a Git repository registered under a name. The repository is
//! identified by its Git directory as shared by all of its worktrees (`git
//! rev-parse --git-common-dir`), so a command run anywhere in the repository,
//! in a linked worktree, a submodule or a repository with a separate Git
//! directory, finds the same project. Git commands accept that directory as
//! their `-C` argument.
//!
//! ```toml
//! [projects.my-app]
//! git_dir = "/Users/me/src/my-app/.git"
//! ```
//!
//! Keys nook does not know are kept as they are, so a registry written by a
//! newer nook can still be read and updated by an older one.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::Error;
use crate::git;
use crate::paths::NookDir;

const MAX_NAME_LEN: usize = 64;
const GIT_DIR_KEY: &str = "git_dir";

/// A valid project name.
///
/// It is also a directory name under `~/.nook`, so it is limited to lowercase
/// ASCII letters, digits, `-`, `_` and `.`, starts with a letter or a digit,
/// and is at most 64 bytes long. Uppercase is not allowed because names that
/// differ only in case would share a directory on a case-insensitive file
/// system.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProjectName(String);

impl ProjectName {
    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ProjectName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        let invalid = |reason: &'static str| Error::InvalidProjectName {
            name: name.to_owned(),
            reason,
        };
        let Some(first) = name.bytes().next() else {
            return Err(invalid("it is empty"));
        };
        if name.len() > MAX_NAME_LEN {
            return Err(invalid("it is longer than 64 bytes"));
        }
        if !name
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.'))
        {
            return Err(invalid(
                "use only lowercase letters a-z, digits, '-', '_' and '.'",
            ));
        }
        if !first.is_ascii_alphanumeric() {
            return Err(invalid("it must start with a letter or a digit"));
        }
        Ok(Self(name.to_owned()))
    }
}

impl TryFrom<String> for ProjectName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        name.parse()
    }
}

impl From<ProjectName> for String {
    fn from(name: ProjectName) -> Self {
        name.0
    }
}

impl fmt::Display for ProjectName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A registered project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The name the project is registered under.
    pub name: ProjectName,
    /// The canonical Git directory shared by all worktrees of the repository,
    /// as returned by [`find_repository`].
    pub git_dir: PathBuf,
}

/// The contents of `projects.toml`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Registry {
    /// The whole file, unknown keys included, so that rewriting it keeps them.
    document: Table,
    projects: BTreeMap<ProjectName, PathBuf>,
}

impl Registry {
    /// Reads the registry. A missing file is an empty registry.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReadRegistry`] if the file cannot be read and
    /// [`Error::InvalidRegistry`] if it is not valid.
    pub fn load(nook: &NookDir) -> Result<Self, Error> {
        let path = nook.projects_file();
        match fs::read_to_string(&path) {
            Ok(text) => {
                Self::parse(&text).map_err(|reason| Error::InvalidRegistry { path, reason })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(Error::ReadRegistry { path, source }),
        }
    }

    /// Every registered project, ordered by name.
    pub fn projects(&self) -> impl Iterator<Item = Project> + '_ {
        self.projects.iter().map(|(name, git_dir)| Project {
            name: name.clone(),
            git_dir: git_dir.clone(),
        })
    }

    /// The project registered under `name`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] if no project has that name.
    pub fn find_by_name(&self, name: &ProjectName) -> Result<Project, Error> {
        self.projects
            .get(name)
            .map(|git_dir| Project {
                name: name.clone(),
                git_dir: git_dir.clone(),
            })
            .ok_or_else(|| Error::ProjectNotFound { name: name.clone() })
    }

    /// The project whose Git directory is `git_dir`, as returned by
    /// [`find_repository`].
    #[must_use]
    pub(crate) fn find_by_git_dir(&self, git_dir: &Path) -> Option<Project> {
        self.projects().find(|project| project.git_dir == git_dir)
    }

    /// The project of the repository that contains `dir`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`find_repository`], and
    /// [`Error::ProjectNotRegistered`] if the repository is not registered.
    pub fn resolve(&self, dir: &Path) -> Result<Project, Error> {
        let git_dir = find_repository(dir)?;
        self.find_by_git_dir(&git_dir)
            .ok_or(Error::ProjectNotRegistered {
                repository: git_dir,
            })
    }

    fn parse(text: &str) -> Result<Self, String> {
        let document: Table = text
            .parse()
            .map_err(|error: toml::de::Error| error.to_string())?;
        let mut projects = BTreeMap::new();
        let entries = match document.get("projects") {
            None => None,
            Some(Value::Table(entries)) => Some(entries),
            Some(_) => return Err("`projects` must be a table".to_owned()),
        };
        for (key, entry) in entries.into_iter().flatten() {
            let name: ProjectName = key.parse().map_err(|error: Error| error.to_string())?;
            let git_dir = entry
                .get(GIT_DIR_KEY)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`projects.{name}.{GIT_DIR_KEY}` must be a string"))?;
            let git_dir = PathBuf::from(git_dir);
            if !git_dir.is_absolute() {
                return Err(format!(
                    "`projects.{name}.{GIT_DIR_KEY}` must be an absolute path"
                ));
            }
            projects.insert(name, git_dir);
        }
        Ok(Self { document, projects })
    }

    /// Adds a project. `git_dir` must be valid UTF-8.
    fn insert(&mut self, name: ProjectName, git_dir: PathBuf) {
        let path = git_dir
            .to_str()
            .expect("registered paths are checked to be UTF-8")
            .to_owned();
        let mut entry = Table::new();
        entry.insert(GIT_DIR_KEY.to_owned(), Value::String(path));
        // `parse` has checked that `projects`, if present, is a table.
        if let Value::Table(entries) = self
            .document
            .entry("projects")
            .or_insert_with(|| Value::Table(Table::new()))
        {
            entries.insert(name.as_str().to_owned(), Value::Table(entry));
        }
        self.projects.insert(name, git_dir);
    }

    fn to_toml(&self) -> String {
        self.document.to_string()
    }
}

/// Registers the repository that contains `dir` under `name`.
///
/// The registry is locked while it is read and rewritten, and the new file
/// replaces the old one in a single rename, so concurrent registrations do not
/// lose each other's entries and readers never see a partial file. The file
/// is readable by its owner only.
///
/// # Errors
///
/// Returns the errors of [`find_repository`],
/// [`Error::RepositoryAlreadyRegistered`] if the repository is registered under
/// any name, [`Error::ProjectNameTaken`] if another repository has the name,
/// [`Error::NonUtf8Path`] if the Git directory path is not UTF-8, and
/// [`Error::ReadRegistry`], [`Error::InvalidRegistry`] or
/// [`Error::WriteRegistry`] if the registry cannot be read or written.
pub fn register(nook: &NookDir, name: ProjectName, dir: &Path) -> Result<Project, Error> {
    let git_dir = find_repository(dir)?;
    if git_dir.to_str().is_none() {
        return Err(Error::NonUtf8Path { path: git_dir });
    }

    let _lock = lock_registry(nook)?;

    let mut registry = Registry::load(nook)?;
    if let Some(existing) = registry.find_by_git_dir(&git_dir) {
        return Err(Error::RepositoryAlreadyRegistered {
            repository: git_dir,
            name: existing.name,
        });
    }
    if let Some(taken) = registry.projects.get(&name) {
        return Err(Error::ProjectNameTaken {
            name,
            repository: taken.clone(),
        });
    }
    registry.insert(name.clone(), git_dir.clone());
    write_atomically(&nook.projects_file(), registry.to_toml().as_bytes())?;
    tracing::info!(project = %name, git_dir = %git_dir.display(), "registered project");
    Ok(Project { name, git_dir })
}

/// Creates the data directory if needed and locks the registry until the
/// returned file is dropped.
fn lock_registry(nook: &NookDir) -> Result<File, Error> {
    let write_error = |path: PathBuf| move |source| Error::WriteRegistry { path, source };
    nook.create()
        .map_err(write_error(nook.root().to_path_buf()))?;
    let lock_path = nook.projects_lock();
    let lock = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(write_error(lock_path.clone()))?;
    lock.lock().map_err(write_error(lock_path))?;
    Ok(lock)
}

/// Replaces `path` with `contents` through a temporary file and a rename,
/// then syncs the directory so that the rename survives a crash.
fn write_atomically(path: &Path, contents: &[u8]) -> Result<(), Error> {
    let write_error = |source| Error::WriteRegistry {
        path: path.to_path_buf(),
        source,
    };
    let temp = path.with_extension("toml.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)
        .map_err(write_error)?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path))
        .map_err(write_error)?;
    if let Some(parent) = path.parent() {
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(write_error)?;
    }
    Ok(())
}

/// Returns the canonical Git directory shared by all worktrees of the
/// repository that contains `dir`.
///
/// # Errors
///
/// Returns [`Error::DirectoryNotFound`] if `dir` is not a directory,
/// [`Error::NotGitRepository`] if it is not in a Git repository,
/// [`Error::BareRepository`] if the repository has no worktree, and
/// [`Error::Git`] if git fails otherwise, for example in a linked worktree
/// whose repository was moved.
pub fn find_repository(dir: &Path) -> Result<PathBuf, Error> {
    if !dir.is_dir() {
        return Err(Error::DirectoryNotFound {
            path: dir.to_path_buf(),
        });
    }
    let args = ["rev-parse", "--git-common-dir", "--is-bare-repository"];
    let unexpected = |detail: String| Error::Git {
        command: args.join(" "),
        detail,
    };
    let output = git::run(dir, &args)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // The message git prints when no repository is found while searching
        // up from `dir`. Other failures have causes that `git init` won't fix.
        if detail.starts_with("fatal: not a git repository (or any") {
            return Err(Error::NotGitRepository {
                path: dir.to_path_buf(),
            });
        }
        return Err(unexpected(detail));
    }
    // One line each: the Git directory, which may itself contain newlines,
    // then `true` or `false`.
    let stdout = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let Some(split) = stdout.iter().rposition(|&byte| byte == b'\n') else {
        return Err(unexpected("unexpected output".to_owned()));
    };
    // A relative path is relative to `dir`; joining leaves an absolute one as it is.
    let git_dir = dir.join(OsStr::from_bytes(&stdout[..split]));
    if &stdout[split + 1..] == b"true" {
        return Err(Error::BareRepository { path: git_dir });
    }
    fs::canonicalize(&git_dir)
        .map_err(|error| unexpected(format!("could not resolve {}: {error}", git_dir.display())))
}

/// Returns the root of the working tree that contains `dir`.
///
/// # Errors
///
/// Returns the errors of [`find_repository`], and [`Error::Git`] if `dir` is
/// in a repository but not in a working tree, for example in `.git`.
pub fn worktree_root(dir: &Path) -> Result<PathBuf, Error> {
    find_repository(dir)?;
    let args = ["rev-parse", "--show-toplevel"];
    let output = git::run(dir, &args)?;
    if !output.status.success() {
        return Err(git::failure(&args, &output.stderr));
    }
    let root = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    Ok(PathBuf::from(OsStr::from_bytes(root)))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::{ProjectName, Registry, find_repository, register};
    use crate::Error;
    use crate::paths::NookDir;

    fn init_repo(dir: &Path) {
        let repo = TestRepo::init(dir);
        repo.write("README", "hi");
        repo.commit("init");
    }

    fn add_worktree(repo: &Path, worktree: &Path) {
        git(
            repo,
            &["worktree", "add", "-b", "task", worktree.to_str().unwrap()],
        );
    }

    fn name(name: &str) -> ProjectName {
        name.parse().unwrap()
    }

    #[test]
    fn valid_names_are_accepted() {
        for valid in ["a", "my-app", "app_2", "v1.0", "0day", &"a".repeat(64)] {
            assert!(valid.parse::<ProjectName>().is_ok(), "{valid:?}");
        }
    }

    #[test]
    fn invalid_names_are_rejected() {
        for invalid in [
            "",
            ".",
            "..",
            ".hidden",
            "-x",
            "_x",
            "App",
            "a/b",
            "a b",
            "名前",
            &"a".repeat(65),
        ] {
            assert!(
                matches!(
                    invalid.parse::<ProjectName>(),
                    Err(Error::InvalidProjectName { .. })
                ),
                "{invalid:?} should be rejected"
            );
        }
    }

    #[test]
    fn registered_projects_are_found_by_name_git_dir_and_subdirectory() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        std::fs::create_dir(repo.join("src")).unwrap();

        let project = register(&nook, name("app"), &repo.join("src")).unwrap();
        assert_eq!(project.git_dir, repo.join(".git").canonicalize().unwrap());

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.find_by_name(&name("app")).unwrap(), project);
        assert_eq!(
            registry.find_by_git_dir(&project.git_dir),
            Some(project.clone())
        );
        assert_eq!(registry.resolve(&repo.join("src")).unwrap(), project);
        assert_eq!(registry.resolve(&repo.join(".git")).unwrap(), project);
        assert!(matches!(
            registry.find_by_name(&name("other")),
            Err(Error::ProjectNotFound { .. })
        ));
    }

    #[test]
    fn linked_worktrees_resolve_to_the_same_project() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let worktree = temp.path().join("wt");
        add_worktree(&repo, &worktree);

        let project = register(&nook, name("app"), &repo).unwrap();
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&worktree).unwrap(), project);
        assert!(matches!(
            register(&nook, name("again"), &worktree),
            Err(Error::RepositoryAlreadyRegistered { .. })
        ));
    }

    #[test]
    fn separate_git_dir_resolves_from_every_worktree() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        let separate = temp.path().join("separate");
        std::fs::create_dir(&repo).unwrap();
        let separate_arg = format!("--separate-git-dir={}", separate.display());
        git(&repo, &["init", "-b", "main", &separate_arg]);
        git(&repo, &["commit", "--allow-empty", "-m", "init"]);
        let worktree = temp.path().join("wt");
        add_worktree(&repo, &worktree);

        let project = register(&nook, name("app"), &repo).unwrap();
        assert_eq!(project.git_dir, separate.canonicalize().unwrap());
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&worktree).unwrap(), project);
    }

    #[test]
    fn duplicate_name_is_rejected_with_the_existing_repository() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        init_repo(&first);
        init_repo(&second);

        register(&nook, name("app"), &first).unwrap();
        let error = register(&nook, name("app"), &second).unwrap_err();
        assert!(matches!(error, Error::ProjectNameTaken { .. }), "{error:?}");
        let message = error.to_string();
        assert!(
            message.contains("\"app\" is already registered"),
            "{message}"
        );
        assert!(message.contains("first"), "{message}");
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 1);
    }

    #[test]
    fn same_repository_twice_is_rejected() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);

        register(&nook, name("app"), &repo).unwrap();
        let error = register(&nook, name("app"), &repo).unwrap_err();
        assert!(
            matches!(error, Error::RepositoryAlreadyRegistered { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("\"app\""), "{error}");
    }

    #[test]
    fn unregistered_repository_is_rejected() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);

        let error = Registry::load(&nook).unwrap().resolve(&repo).unwrap_err();
        assert!(
            matches!(error, Error::ProjectNotRegistered { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("nook init"), "{error}");
    }

    #[test]
    fn non_repository_suggests_git_init() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let plain = temp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();

        let error = register(&nook, name("app"), &plain).unwrap_err();
        assert!(matches!(error, Error::NotGitRepository { .. }), "{error:?}");
        assert!(error.to_string().contains("git init"), "{error}");
        assert!(!nook.projects_file().exists());
    }

    #[test]
    fn missing_directory_is_reported_as_such() {
        let temp = TempHome::new();
        assert!(matches!(
            find_repository(&temp.path().join("missing")),
            Err(Error::DirectoryNotFound { .. })
        ));
    }

    #[test]
    fn worktree_of_a_moved_repository_does_not_suggest_git_init() {
        let temp = TempHome::new();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let worktree = temp.path().join("wt");
        add_worktree(&repo, &worktree);
        std::fs::rename(&repo, temp.path().join("moved")).unwrap();

        let error = find_repository(&worktree).unwrap_err();
        assert!(matches!(error, Error::Git { .. }), "{error:?}");
    }

    #[test]
    fn bare_repository_is_rejected() {
        let temp = TempHome::new();
        let bare = temp.path().join("bare.git");
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "--bare"]);
        assert!(matches!(
            find_repository(&bare),
            Err(Error::BareRepository { .. })
        ));
    }

    #[test]
    fn registry_file_is_private_and_keeps_unknown_keys() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        nook.create().unwrap();
        std::fs::write(
            nook.projects_file(),
            "future = 1\n\n[projects.old]\ngit_dir = \"/src/old/.git\"\nfuture = true\n",
        )
        .unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);

        register(&nook, name("v1.0"), &repo).unwrap();
        let text = std::fs::read_to_string(nook.projects_file()).unwrap();
        let document: toml::Table = text.parse().unwrap();
        assert_eq!(document["future"].as_integer(), Some(1), "{text}");
        assert_eq!(
            document["projects"]["old"]["future"].as_bool(),
            Some(true),
            "{text}"
        );
        let names: Vec<String> = Registry::load(&nook)
            .unwrap()
            .projects()
            .map(|project| project.name.to_string())
            .collect();
        assert_eq!(names, ["old", "v1.0"]);
        let mode = std::fs::metadata(nook.projects_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn missing_registry_is_empty() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 0);
    }

    #[test]
    fn invalid_registry_is_rejected() {
        for (text, expected) in [
            ("projects = 1", "`projects` must be a table"),
            ("[projects.App]\ngit_dir = \"/a\"", "invalid project name"),
            ("[projects.app]", "`projects.app.git_dir` must be a string"),
            (
                "[projects]\napp = 1",
                "`projects.app.git_dir` must be a string",
            ),
            (
                "[projects.app]\ngit_dir = \"rel\"",
                "must be an absolute path",
            ),
        ] {
            let reason = Registry::parse(text).unwrap_err();
            assert!(reason.contains(expected), "{text:?}: {reason}");
        }
    }
}
