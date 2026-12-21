//! The project registry, `~/.nook/projects.toml`.
//!
//! A project is a Git repository registered under two names.
//!
//! The internal name is a [`ProjectName`]: the name of the folder, made safe
//! to use as a directory name, and four random characters. It is the key in
//! the registry and names the directories under `~/.nook`, so it is unique and
//! never changes. The display name is a [`DisplayName`]: it starts as the name
//! of the folder, may be changed at any time with [`rename`], and may be shared
//! by several projects. Everything a person reads shows the display name.
//!
//! The repository is identified by its Git directory as shared by all of its
//! worktrees (`git rev-parse --git-common-dir`), so a command run anywhere in
//! the repository, in a linked worktree, a submodule or a repository with a
//! separate Git directory, finds the same project. Git commands accept that
//! directory as their `-C` argument.
//!
//! ```toml
//! [projects.my-app-k3x9]
//! name = "My App"
//! git_dir = "/Users/me/src/my-app/.git"
//! added_at_ms = 1767225600000
//! ```
//!
//! An entry without `name`, as older versions of nook wrote them, shows its
//! key as the display name. The entry is not rewritten until it is renamed.
//!
//! `added_at_ms` is the time at which [`register`] added the project, in
//! milliseconds since the epoch. [`Registry::in_order_added`] orders the
//! projects by it, the oldest first, so that a project keeps its place. An
//! entry without it, as older versions of nook wrote them, comes before the
//! others, and equal times are ordered by internal name.
//!
//! A project that was removed keeps its entry, with the time in
//! `removed_at_ms`. Nook then acts as if the project were not registered, and
//! [`register`] finds the entry again, with everything stored under its name,
//! `added_at_ms` included, so that the project returns to its place.
//!
//! Keys nook does not know are kept as they are, so a registry written by a
//! newer nook can still be read and updated by an older one.

pub(crate) mod protocol;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::Error;
use crate::git;
use crate::lock::ProjectLock;
use crate::paths::NookDir;

const MAX_NAME_LEN: usize = 64;
/// The name of a project that has no usable name of its own.
const FALLBACK_NAME: &str = "project";
/// The characters drawn after the name of the folder.
const SUFFIX_LEN: usize = 4;
const NAME_KEY: &str = "name";
const GIT_DIR_KEY: &str = "git_dir";
const REMOVED_KEY: &str = "removed_at_ms";
const ADDED_KEY: &str = "added_at_ms";

/// A valid internal project name.
///
/// It is also a directory name under `~/.nook`, so it is limited to lowercase
/// ASCII letters, digits, `-`, `_` and `.`, starts with a letter or a digit,
/// and is at most 64 bytes long. Uppercase is not allowed because names that
/// differ only in case would share a directory on a case-insensitive file
/// system. [`register`] makes one from the name of the folder.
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
        let invalid =
            |reason: &'static str| Error::other(format!("invalid project name {name:?}: {reason}"));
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

/// The name of a project as people see it.
///
/// It may contain any characters except control characters, and it is not
/// shortened or trimmed, but it must not be blank. Projects may share one. It
/// is not used in a path, so it can change at any time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DisplayName(String);

impl DisplayName {
    /// The name as a string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name of a folder, made valid: bytes that are not UTF-8 and control
    /// characters become U+FFFD, and a blank name becomes `project`.
    fn from_folder(folder: &OsStr) -> Self {
        let name: String = folder
            .to_string_lossy()
            .chars()
            .map(|char| if char.is_control() { '\u{FFFD}' } else { char })
            .collect();
        if name.trim().is_empty() {
            Self(FALLBACK_NAME.to_owned())
        } else {
            Self(name)
        }
    }
}

impl FromStr for DisplayName {
    type Err = Error;

    fn from_str(name: &str) -> Result<Self, Error> {
        let invalid =
            |reason: &'static str| Error::other(format!("invalid project name {name:?}: {reason}"));
        if name.trim().is_empty() {
            return Err(invalid("it is blank"));
        }
        if name.chars().any(char::is_control) {
            return Err(invalid("it contains a control character"));
        }
        Ok(Self(name.to_owned()))
    }
}

/// An internal name is always a valid display name.
impl From<&ProjectName> for DisplayName {
    fn from(name: &ProjectName) -> Self {
        Self(name.0.clone())
    }
}

impl fmt::Display for DisplayName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A registered project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The internal name the project is registered under. It never changes.
    pub name: ProjectName,
    /// The name shown to people. It is the name of the folder until it is
    /// changed, and another project may have the same one.
    pub display_name: DisplayName,
    /// The Git directory shared by all worktrees of the repository. It is as
    /// [`find_repository`] returned it, unless the registry was edited by hand.
    pub git_dir: PathBuf,
}

/// The result of [`register`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    /// The repository was registered now.
    Added(Project),
    /// The repository was registered before and then removed. It is the same
    /// project again, with its tasks.
    Restored(Project),
    /// The repository was registered before, and nothing was written.
    AlreadyRegistered(Project),
}

/// The result of [`relocate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relocation {
    /// The project with its new Git directory.
    pub project: Project,
    /// What git said about the worktrees that it could not connect to the new
    /// Git directory, if there are any.
    pub unrepaired: Option<String>,
}

/// The contents of `projects.toml`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Registry {
    /// The whole file, unknown keys included, so that rewriting it keeps them.
    document: Table,
    projects: BTreeMap<ProjectName, Project>,
    removed: BTreeMap<ProjectName, Removed>,
    /// When each project was added, in milliseconds since the epoch, for the
    /// entries that have it. A removed project keeps its time.
    added: BTreeMap<ProjectName, i64>,
}

/// A project that was removed, so that only [`register`] finds it.
#[derive(Debug, Clone, PartialEq)]
struct Removed {
    project: Project,
    /// When it was removed, in milliseconds since the epoch. Of two removed
    /// projects with the same repository, the later one is restored.
    at_ms: i64,
}

impl Registry {
    /// Reads the registry. A missing file is an empty registry.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be read or is not valid.
    pub fn load(nook: &NookDir) -> Result<Self, Error> {
        let path = nook.projects_file();
        match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text)
                .map_err(|reason| Error::other(format!("invalid {}: {reason}", path.display()))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(Error::failed(
                format!("could not read {}", path.display()),
                source,
            )),
        }
    }

    /// Every registered project, ordered by internal name.
    pub fn projects(&self) -> impl Iterator<Item = Project> + '_ {
        self.projects.values().cloned()
    }

    /// Every registered project, in the order in which they were added. A
    /// project without the time of its registration comes before the others,
    /// and projects with the same time are ordered by internal name.
    #[must_use]
    pub fn in_order_added(&self) -> Vec<Project> {
        let mut projects: Vec<_> = self.projects.values().cloned().collect();
        // The sort is stable and `projects` is ordered by internal name, which
        // settles equal times. A missing time is less than any time.
        projects.sort_by_key(|project| self.added.get(&project.name).copied());
        projects
    }

    /// The project registered under the internal name `name`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] if no project has that name.
    pub fn find_by_name(&self, name: &ProjectName) -> Result<Project, Error> {
        self.projects
            .get(name)
            .cloned()
            .ok_or_else(|| Error::ProjectNotFound {
                name: name.to_string(),
            })
    }

    /// The project that a person calls `name`: the one with that internal
    /// name, or else the only one with that display name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] if no project has that name. Also fails
    /// if several have it as their display name.
    pub fn find(&self, name: &str) -> Result<Project, Error> {
        let mut projects = self.projects.values();
        if let Some(project) = projects.find(|project| project.name.as_str() == name) {
            return Ok(project.clone());
        }
        let mut shown: Vec<_> = self
            .projects()
            .filter(|project| project.display_name.as_str() == name)
            .collect();
        if shown.len() > 1 {
            let known: Vec<_> = shown
                .iter()
                .map(|project| format!("{} ({})", project.name, project.git_dir.display()))
                .collect();
            return Err(Error::other(format!(
                "{} projects are named {name:?}; use the internal name of one of them: {}",
                known.len(),
                known.join(", ")
            )));
        }
        shown.pop().ok_or_else(|| Error::ProjectNotFound {
            name: name.to_owned(),
        })
    }

    /// The project whose Git directory is `git_dir`, as returned by
    /// [`find_repository`]. The path in the registry may be another path of the
    /// same directory, because a person may have written it.
    #[must_use]
    pub(crate) fn find_by_git_dir(&self, git_dir: &Path) -> Option<Project> {
        let projects = || self.projects.values();
        // Equal paths first, so that the other projects, which may be on a disk
        // that does not answer, are only looked at if nothing else is left.
        projects()
            .find(|project| project.git_dir == git_dir)
            .or_else(|| projects().find(|project| is_same_dir(&project.git_dir, git_dir)))
            .cloned()
    }

    /// The project of the repository that contains `dir`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotRegistered`] if the repository is not
    /// registered. Also fails as [`find_repository`] does.
    pub fn resolve(&self, dir: &Path) -> Result<Project, Error> {
        let git_dir = find_repository(dir)?;
        self.find_by_git_dir(&git_dir)
            .ok_or(Error::ProjectNotRegistered {
                repository: git_dir,
            })
    }

    /// How to name `project` to a person: its display name, followed by its
    /// folder in parentheses if another registered project has the same
    /// display name.
    #[must_use]
    pub fn label(&self, project: &Project) -> String {
        let shared = self
            .projects
            .values()
            .any(|other| other.name != project.name && other.display_name == project.display_name);
        if shared {
            let folder = dot_git_parent(&project.git_dir).unwrap_or(&project.git_dir);
            format!("{} ({})", project.display_name, folder.display())
        } else {
            project.display_name.to_string()
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let document: Table = text
            .parse()
            .map_err(|error: toml::de::Error| error.to_string())?;
        let mut projects = BTreeMap::new();
        let mut removed = BTreeMap::new();
        let mut added = BTreeMap::new();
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
            // An entry from before display names has none, and shows its key.
            let display_name = match entry.get(NAME_KEY) {
                None => DisplayName::from(&name),
                Some(Value::String(text)) => text
                    .parse()
                    .map_err(|error: Error| format!("`projects.{name}.{NAME_KEY}`: {error}"))?,
                Some(_) => return Err(format!("`projects.{name}.{NAME_KEY}` must be a string")),
            };
            let removed_at = match entry.get(REMOVED_KEY) {
                None => None,
                Some(Value::Integer(at_ms)) => Some(*at_ms),
                Some(_) => {
                    return Err(format!(
                        "`projects.{name}.{REMOVED_KEY}` must be an integer"
                    ));
                }
            };
            match entry.get(ADDED_KEY) {
                None => {}
                Some(Value::Integer(at_ms)) => {
                    added.insert(name.clone(), *at_ms);
                }
                Some(_) => {
                    return Err(format!("`projects.{name}.{ADDED_KEY}` must be an integer"));
                }
            }
            let project = Project {
                name: name.clone(),
                display_name,
                git_dir,
            };
            match removed_at {
                None => {
                    projects.insert(name, project);
                }
                Some(at_ms) => {
                    removed.insert(name, Removed { project, at_ms });
                }
            }
        }
        Ok(Self {
            document,
            projects,
            removed,
            added,
        })
    }

    /// Adds a project, added at `added_at_ms`. Its `git_dir` must be valid UTF-8.
    fn insert(&mut self, project: Project, added_at_ms: i64) {
        let path = project
            .git_dir
            .to_str()
            .expect("registered paths are checked to be UTF-8")
            .to_owned();
        let mut entry = Table::new();
        entry.insert(
            NAME_KEY.to_owned(),
            Value::String(project.display_name.to_string()),
        );
        entry.insert(GIT_DIR_KEY.to_owned(), Value::String(path));
        entry.insert(ADDED_KEY.to_owned(), Value::Integer(added_at_ms));
        // `parse` has checked that `projects`, if present, is a table.
        if let Value::Table(entries) = self
            .document
            .entry("projects")
            .or_insert_with(|| Value::Table(Table::new()))
        {
            entries.insert(project.name.as_str().to_owned(), Value::Table(entry));
        }
        self.added.insert(project.name.clone(), added_at_ms);
        self.projects.insert(project.name.clone(), project);
    }

    /// Changes the display name of the registered project `name`, and nothing
    /// else in its entry.
    fn set_display_name(&mut self, name: &ProjectName, display_name: DisplayName) {
        self.entry(name)
            .insert(NAME_KEY.to_owned(), Value::String(display_name.to_string()));
        if let Some(project) = self.projects.get_mut(name) {
            project.display_name = display_name;
        }
    }

    /// Changes the Git directory of the registered project `name`, and nothing
    /// else in its entry.
    fn set_git_dir(&mut self, name: &ProjectName, git_dir: PathBuf) -> Result<(), Error> {
        let path = utf8(&git_dir)?.to_owned();
        self.entry(name)
            .insert(GIT_DIR_KEY.to_owned(), Value::String(path));
        if let Some(project) = self.projects.get_mut(name) {
            project.git_dir = git_dir;
        }
        Ok(())
    }

    /// Marks the registered project `name` as removed.
    fn remove(&mut self, name: &ProjectName, at_ms: i64) {
        self.entry(name)
            .insert(REMOVED_KEY.to_owned(), Value::Integer(at_ms));
        if let Some(project) = self.projects.remove(name) {
            self.removed
                .insert(name.clone(), Removed { project, at_ms });
        }
    }

    /// Takes the mark off the project with the Git directory `git_dir` that was
    /// removed last, and returns it, or `None` if there is none.
    fn restore(&mut self, git_dir: &Path) -> Option<Project> {
        let name = self
            .removed
            .values()
            .filter(|removed| is_same_dir(&removed.project.git_dir, git_dir))
            .max_by_key(|removed| removed.at_ms)?
            .project
            .name
            .clone();
        self.entry(&name).remove(REMOVED_KEY);
        let Removed { project, .. } = self.removed.remove(&name)?;
        self.projects.insert(name, project.clone());
        Some(project)
    }

    /// The entry of the project `name`, which is in the registry.
    fn entry(&mut self, name: &ProjectName) -> &mut Table {
        self.document
            .get_mut("projects")
            .and_then(|projects| projects.get_mut(name.as_str()))
            .and_then(Value::as_table_mut)
            .expect("every project was parsed from its entry or inserted with one")
    }

    fn to_toml(&self) -> String {
        self.document.to_string()
    }
}

/// Registers the repository that contains `dir`, unless it is registered.
///
/// A new project gets a display name, `display_name` or else the name of the
/// folder of the repository, and an internal name made from the name of the
/// folder, not from the display name. The folder is the parent of the Git
/// directory, so a linked worktree or a subdirectory gives the folder of the
/// main worktree. A repository with a separate Git directory or a submodule
/// uses the root of the worktree that contains `dir`.
///
/// The internal name is the name of the folder in lowercase ASCII, where each
/// run of other characters becomes one `-`, shortened to leave room for `-`
/// and four random lowercase letters or digits, so that it is a valid
/// [`ProjectName`]. A folder that leaves nothing is called `project`. The
/// random characters are drawn again while the name is in the registry, or
/// while `~/.nook` still holds the data of a project of that name, for example
/// after its entry was deleted by hand.
///
/// A repository that is registered already is not changed, whatever
/// `display_name` is. Use [`rename`] to change the display name.
///
/// A repository whose project was removed gets that project back, under the same
/// internal name, and it keeps the time it was added at. Its display name is
/// `display_name`, or else the one it had.
///
/// A new project gets the time it is added at, in `added_at_ms`, which
/// [`Registry::in_order_added`] orders by.
///
/// The registry is locked while it is read and rewritten, and the new file
/// replaces the old one in a single rename, so concurrent registrations do not
/// lose each other's entries and readers never see a partial file. The file
/// is readable by its owner only.
///
/// # Errors
///
/// Fails as [`find_repository`] and [`worktree_root`] do, if the Git directory path is
/// not UTF-8, and if the registry cannot be read or written.
pub fn register(
    nook: &NookDir,
    dir: &Path,
    display_name: Option<DisplayName>,
) -> Result<Registration, Error> {
    register_with(nook, dir, display_name, random_suffix)
}

/// [`register`], with the source of the random characters given.
fn register_with(
    nook: &NookDir,
    dir: &Path,
    display_name: Option<DisplayName>,
    mut suffix: impl FnMut() -> String,
) -> Result<Registration, Error> {
    let git_dir = find_repository(dir)?;
    utf8(&git_dir)?;
    let folder = match dot_git_parent(&git_dir) {
        Some(folder) => folder.to_path_buf(),
        None => worktree_root(dir)?,
    };
    let folder_name = folder.file_name().unwrap_or_default();

    let _lock = lock_registry(nook)?;

    let mut registry = Registry::load(nook)?;
    if let Some(existing) = registry.find_by_git_dir(&git_dir) {
        return Ok(Registration::AlreadyRegistered(existing));
    }
    if let Some(mut project) = registry.restore(&git_dir) {
        if let Some(display_name) = display_name {
            registry.set_display_name(&project.name, display_name.clone());
            project.display_name = display_name;
        }
        write_atomically(&nook.projects_file(), registry.to_toml().as_bytes())?;
        tracing::info!(project = %project.name, "restored project");
        return Ok(Registration::Restored(project));
    }
    let base = internal_name_base(&folder_name.to_string_lossy());
    let name = loop {
        let candidate: ProjectName = format!("{base}-{}", suffix())
            .parse()
            .expect("the base and the suffix make a valid name");
        let taken = registry.projects.contains_key(&candidate)
            || registry.removed.contains_key(&candidate)
            || nook.project_dir(&candidate).exists()
            || nook.worktrees(&candidate).exists();
        if !taken {
            break candidate;
        }
    };
    let project = Project {
        name,
        display_name: display_name.unwrap_or_else(|| DisplayName::from_folder(folder_name)),
        git_dir,
    };
    registry.insert(project.clone(), now_ms());
    write_atomically(&nook.projects_file(), registry.to_toml().as_bytes())?;
    tracing::info!(
        project = %project.name,
        display_name = %project.display_name,
        git_dir = %project.git_dir.display(),
        "registered project"
    );
    Ok(Registration::Added(project))
}

/// Changes the display name of the project `name`. Nothing else changes: the
/// internal name, the directories under `~/.nook`, and the other keys of the
/// entry stay as they are. It does not need the repository, so a project whose
/// repository is gone can be renamed.
///
/// The registry is locked and replaced as in [`register`].
///
/// # Errors
///
/// Returns [`Error::ProjectNotFound`] if no project has that name. Also fails if
/// the registry cannot be read or written.
pub fn rename(
    nook: &NookDir,
    name: &ProjectName,
    display_name: DisplayName,
) -> Result<Project, Error> {
    let _lock = lock_registry(nook)?;

    let mut registry = Registry::load(nook)?;
    let project = registry.find_by_name(name)?;
    registry.set_display_name(name, display_name.clone());
    write_atomically(&nook.projects_file(), registry.to_toml().as_bytes())?;
    tracing::info!(
        project = %project.name,
        display_name = %display_name,
        "renamed project"
    );
    Ok(Project {
        display_name,
        ..project
    })
}

/// Makes nook forget the project `name` and returns it. Its entry stays, with a
/// mark, so that [`register`] finds it again. Nothing else changes: the
/// repository, the worktrees, and the directories under `~/.nook` stay.
///
/// It does not look at the tasks. Only the
/// [`Scheduler`](crate::scheduler::Scheduler) can tell that none is active or
/// starts meanwhile.
///
/// The registry is locked and replaced as in [`register`].
///
/// # Errors
///
/// Returns [`Error::ProjectNotFound`] if no project has that name. Also fails if
/// the registry cannot be read or written.
pub(crate) fn unregister(nook: &NookDir, name: &ProjectName) -> Result<Project, Error> {
    let _lock = lock_registry(nook)?;

    let mut registry = Registry::load(nook)?;
    let project = registry.find_by_name(name)?;
    registry.remove(name, now_ms());
    write_atomically(&nook.projects_file(), registry.to_toml().as_bytes())?;
    tracing::info!(project = %name, "removed project");
    Ok(project)
}

/// Re-points the project `name` to the repository that contains `dir`, for
/// example after the repository was moved. Its names and the directories under
/// `~/.nook` stay as they are.
///
/// Git loses the linked worktrees of a repository that is moved, which are the
/// worktrees of the tasks. If the old Git directory is gone, they are connected
/// to the new one with `git worktree repair`. If it still exists, they belong to
/// it and are left alone. A worktree that cannot be repaired does not stop the
/// change, because it may have been broken before and may not be one of nook.
///
/// The registry is locked and replaced as in [`register`].
///
/// # Errors
///
/// Returns [`Error::ProjectNotFound`] if no project has that name. Also fails as
/// [`find_repository`] does, if another project has the repository, if the Git directory
/// path is not UTF-8, if the project lock cannot be taken, and if the registry cannot be
/// read or written. The registry is unchanged then.
pub fn relocate(nook: &NookDir, name: &ProjectName, dir: &Path) -> Result<Relocation, Error> {
    let git_dir = find_repository(dir)?;

    let _lock = lock_registry(nook)?;

    let mut registry = Registry::load(nook)?;
    let project = registry.find_by_name(name)?;
    let mut unrepaired = None;
    if project.git_dir == git_dir {
        return Ok(Relocation {
            project,
            unrepaired,
        });
    }
    if let Some(other) = registry.find_by_git_dir(&git_dir)
        && other.name != project.name
    {
        return Err(Error::other(format!(
            "the repository {} is already registered as the project \"{}\"; to use it for this \
             project, first run `nook project remove {}`",
            git_dir.display(),
            other.display_name,
            other.name
        )));
    }
    registry.set_git_dir(name, git_dir.clone())?;
    // Before the registry is written, so that a run that stops in between can be
    // repeated.
    if !project.git_dir.exists() {
        let _lock = ProjectLock::acquire(&nook.project_lock(name))?;
        let output = git::run(&git_dir, &["worktree", "repair"])?;
        if !output.status.success() {
            unrepaired = Some(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
    }
    write_atomically(&nook.projects_file(), registry.to_toml().as_bytes())?;
    tracing::info!(
        project = %name,
        from = %project.git_dir.display(),
        to = %git_dir.display(),
        "re-pointed project"
    );
    Ok(Relocation {
        project: Project { git_dir, ..project },
        unrepaired,
    })
}

/// The time now, in milliseconds since the epoch.
fn now_ms() -> i64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(now.as_millis()).unwrap_or(i64::MAX)
}

/// Whether both paths lead to the same existing directory.
fn is_same_dir(a: &Path, b: &Path) -> bool {
    let id = |path| fs::metadata(path).map(|found| (found.dev(), found.ino()));
    matches!((id(a), id(b)), (Ok(a), Ok(b)) if a == b)
}

/// `path` as the registry stores it.
fn utf8(path: &Path) -> Result<&str, Error> {
    path.to_str().ok_or_else(|| Error::non_utf8_path(path))
}

/// The folder of a repository whose Git directory is `<folder>/.git`.
fn dot_git_parent(git_dir: &Path) -> Option<&Path> {
    if git_dir.file_name() == Some(OsStr::new(".git")) {
        git_dir.parent()
    } else {
        None
    }
}

/// The part of an internal name before the `-` and the random characters.
fn internal_name_base(folder: &str) -> String {
    let mut base = String::new();
    let mut in_run = false;
    for char in folder.chars().map(|char| char.to_ascii_lowercase()) {
        if matches!(char, 'a'..='z' | '0'..='9' | '-' | '_' | '.') {
            base.push(char);
            in_run = false;
        } else if !in_run {
            base.push('-');
            in_run = true;
        }
    }
    let base = base.trim_start_matches(|char: char| !char.is_ascii_alphanumeric());
    // All that remains is ASCII, so any byte offset is a character boundary.
    let base = &base[..base.len().min(MAX_NAME_LEN - 1 - SUFFIX_LEN)];
    let base = base.trim_end_matches(['-', '_', '.']);
    if base.is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        base.to_owned()
    }
}

/// Four random lowercase letters or digits.
fn random_suffix() -> String {
    (0..SUFFIX_LEN).map(|_| fastrand::digit(36)).collect()
}

/// Creates the data directory if needed and locks the registry until the
/// returned file is dropped.
fn lock_registry(nook: &NookDir) -> Result<File, Error> {
    let write_error = |path: PathBuf| {
        move |source| Error::failed(format!("could not write {}", path.display()), source)
    };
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
    let write_error = |source| Error::failed(format!("could not write {}", path.display()), source);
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
/// Fails if `dir` is not a directory or not in a Git repository, if the repository has no
/// worktree, and if git fails otherwise, for example in a linked worktree whose
/// repository was moved.
pub fn find_repository(dir: &Path) -> Result<PathBuf, Error> {
    if !dir.is_dir() {
        return Err(Error::other(format!(
            "{} is not a directory",
            dir.display()
        )));
    }
    let args = ["rev-parse", "--git-common-dir", "--is-bare-repository"];
    let unexpected = |detail: String| Error::git(&args.join(" "), detail);
    let output = git::run(dir, &args)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // The message git prints when no repository is found while searching
        // up from `dir`. Other failures have causes that `git init` won't fix.
        if detail.starts_with("fatal: not a git repository (or any") {
            return Err(Error::other(format!(
                "{} is not in a Git repository; nook needs Git, so run `git init` there first",
                dir.display()
            )));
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
        return Err(Error::other(format!(
            "{} is a bare repository; register a repository that has a worktree",
            git_dir.display()
        )));
    }
    fs::canonicalize(&git_dir)
        .map_err(|error| unexpected(format!("could not resolve {}: {error}", git_dir.display())))
}

/// Returns the root of the working tree that contains `dir`.
///
/// # Errors
///
/// Fails as [`find_repository`] does, and if `dir` is in a repository but not in a
/// working tree, for example in `.git`.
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
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::{
        DisplayName, Project, ProjectName, Registration, Registry, find_repository,
        internal_name_base, register, register_with, relocate, rename, unregister,
    };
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

    fn display(name: &str) -> DisplayName {
        name.parse().unwrap()
    }

    /// Registers `dir` and returns the project that was added.
    #[track_caller]
    fn added(nook: &NookDir, dir: &Path, display_name: Option<&str>) -> Project {
        match register(nook, dir, display_name.map(display)).unwrap() {
            Registration::Added(project) => project,
            other => panic!("{other:?}"),
        }
    }

    /// Asserts that `name` is `base`, `-` and four lowercase letters or digits.
    #[track_caller]
    fn assert_name(name: &ProjectName, base: &str) {
        let name = name.as_str();
        let suffix = name
            .strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('-'))
            .unwrap_or_else(|| panic!("{name:?} does not start with {base:?}-"));
        assert!(
            suffix.len() == 4
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "{name:?}"
        );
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
            let message = invalid.parse::<ProjectName>().unwrap_err().to_string();
            assert!(
                message.starts_with(&format!("invalid project name {invalid:?}: ")),
                "{message}"
            );
        }
    }

    #[test]
    fn display_names_may_hold_anything_but_control_characters() {
        for valid in ["Shop API", " padded ", "名前", "a/b", "App.v2 (old)", "x"] {
            assert_eq!(valid.parse::<DisplayName>().unwrap().as_str(), valid);
        }
        for (invalid, reason) in [
            ("", "it is blank"),
            ("  \t ", "it is blank"),
            ("\u{3000}", "it is blank"),
            ("a\nb", "it contains a control character"),
            ("a\u{1b}[31m", "it contains a control character"),
            ("\u{7f}x", "it contains a control character"),
        ] {
            assert_eq!(
                invalid.parse::<DisplayName>().unwrap_err().to_string(),
                format!("invalid project name {invalid:?}: {reason}")
            );
        }
        assert_eq!(DisplayName::from(&name("app-k3x9")).as_str(), "app-k3x9");
    }

    #[test]
    fn a_display_name_made_from_a_folder_is_always_valid() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        for (folder, expected) in [
            (OsStr::new("My App"), "My App"),
            (OsStr::new("日本語"), "日本語"),
            (OsStr::new("a\nb"), "a\u{FFFD}b"),
            (OsStr::from_bytes(b"caf\xe9"), "caf\u{FFFD}"),
            (OsStr::new("  "), "project"),
            (OsStr::new(""), "project"),
        ] {
            assert_eq!(DisplayName::from_folder(folder).as_str(), expected);
        }
    }

    #[test]
    fn internal_names_are_made_from_the_folder() {
        let long = "a".repeat(100);
        let long_with_dash = format!("{}-b", "a".repeat(58));
        for (folder, expected) in [
            ("api", "api"),
            ("My App", "my-app"),
            ("SHOP  API", "shop-api"),
            ("a - b", "a---b"),
            ("a\u{e9}b\u{e9}\u{e9}c", "a-b-c"),
            ("my_app.v2", "my_app.v2"),
            (".hidden", "hidden"),
            ("-_-x", "x"),
            ("x--", "x"),
            ("x _ ", "x"),
            ("日本語", "project"),
            ("日本語app", "app"),
            ("", "project"),
            ("...", "project"),
            (long.as_str(), &long[..59]),
            // The cut ends in `-`, which is stripped.
            (long_with_dash.as_str(), &long_with_dash[..58]),
        ] {
            assert_eq!(internal_name_base(folder), expected, "{folder:?}");
        }
        for folder in ["x".repeat(500), "あ".repeat(100), "a b".repeat(40)] {
            let name = format!("{}-zzzz", internal_name_base(&folder));
            assert!(name.parse::<ProjectName>().is_ok(), "{name}");
        }
    }

    #[test]
    fn registered_projects_are_found_by_name_git_dir_and_subdirectory() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        std::fs::create_dir(repo.join("src")).unwrap();

        let project = added(&nook, &repo.join("src"), None);
        assert_eq!(project.git_dir, repo.join(".git").canonicalize().unwrap());
        assert_name(&project.name, "repo");
        assert_eq!(project.display_name, display("repo"));

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.find_by_name(&project.name).unwrap(), project);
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
    fn a_display_name_that_is_given_is_used_and_the_internal_name_still_comes_from_the_folder() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);

        let project = added(&nook, &repo, Some("Shop API"));
        assert_name(&project.name, "repo");
        assert_eq!(project.display_name, display("Shop API"));
        assert_eq!(
            Registry::load(&nook)
                .unwrap()
                .find_by_name(&project.name)
                .unwrap(),
            project
        );
    }

    #[test]
    fn a_linked_worktree_gives_the_folder_of_the_main_worktree() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("shop");
        init_repo(&repo);
        let worktree = temp.path().join("wt");
        add_worktree(&repo, &worktree);

        let project = added(&nook, &worktree, None);
        assert_name(&project.name, "shop");
        assert_eq!(project.display_name, display("shop"));
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&repo).unwrap(), project);
        assert_eq!(registry.resolve(&worktree).unwrap(), project);
    }

    #[test]
    fn a_separate_git_dir_resolves_from_every_worktree_and_names_the_worktree_folder() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("My Repo");
        let separate = temp.path().join("separate");
        std::fs::create_dir(&repo).unwrap();
        let separate_arg = format!("--separate-git-dir={}", separate.display());
        git(&repo, &["init", "-b", "main", &separate_arg]);
        git(&repo, &["commit", "--allow-empty", "-m", "init"]);
        let worktree = temp.path().join("wt");
        add_worktree(&repo, &worktree);

        let project = added(&nook, &repo, None);
        assert_eq!(project.git_dir, separate.canonicalize().unwrap());
        assert_name(&project.name, "my-repo");
        assert_eq!(project.display_name, display("My Repo"));
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&worktree).unwrap(), project);
    }

    #[test]
    fn a_submodule_is_named_after_its_own_folder() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let library = temp.path().join("library");
        init_repo(&library);
        let outer = temp.path().join("outer");
        init_repo(&outer);
        git(
            &outer,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                library.to_str().unwrap(),
                "deps/lib",
            ],
        );

        let project = added(&nook, &outer.join("deps/lib"), None);
        assert_name(&project.name, "lib");
        assert_eq!(project.display_name, display("lib"));
    }

    #[test]
    fn two_repositories_with_the_same_folder_name_get_different_internal_names() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let first = temp.path().join("one/api");
        let second = temp.path().join("two/api");
        init_repo(&first);
        init_repo(&second);

        let first = added(&nook, &first, None);
        let second = added(&nook, &second, None);
        assert_name(&first.name, "api");
        assert_name(&second.name, "api");
        assert_ne!(first.name, second.name);
        assert_eq!(first.display_name, second.display_name);
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 2);
    }

    #[test]
    fn a_taken_internal_name_is_drawn_again_and_nothing_is_overwritten() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let other = temp.path().join("other");
        init_repo(&other);
        temp.register_project("repo-aaaa", &other);
        // Data that an entry deleted by hand left behind.
        let leftover = nook.project_dir(&name("repo-bbbb")).join("logs");
        std::fs::create_dir_all(&leftover).unwrap();
        std::fs::write(leftover.join("note"), "keep").unwrap();
        let leftover_worktrees = nook.worktrees(&name("repo-cccc"));
        std::fs::create_dir_all(&leftover_worktrees).unwrap();
        let registry_before = std::fs::read_to_string(nook.projects_file()).unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);

        let draws = RefCell::new(["aaaa", "bbbb", "cccc", "dddd", "eeee"].into_iter());
        let registration = register_with(&nook, &repo, None, || {
            draws.borrow_mut().next().unwrap().to_owned()
        })
        .unwrap();

        let Registration::Added(project) = registration else {
            panic!("{registration:?}");
        };
        assert_eq!(project.name, name("repo-dddd"));
        assert_eq!(draws.borrow_mut().next(), Some("eeee"));
        assert_eq!(
            std::fs::read_to_string(leftover.join("note")).unwrap(),
            "keep"
        );
        let text = std::fs::read_to_string(nook.projects_file()).unwrap();
        assert!(text.starts_with(&registry_before), "{text}");
        let registry = Registry::load(&nook).unwrap();
        let names: Vec<_> = registry.projects().map(|p| p.name.to_string()).collect();
        assert_eq!(names, ["repo-aaaa", "repo-dddd"]);
        assert_eq!(
            registry.find_by_name(&name("repo-aaaa")).unwrap().git_dir,
            other.join(".git")
        );
    }

    #[test]
    fn registering_again_changes_nothing() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let project = added(&nook, &repo, Some("Shop"));
        let before = std::fs::read(nook.projects_file()).unwrap();

        for given in [None, Some(display("Shop")), Some(display("Other"))] {
            assert_eq!(
                register(&nook, &repo, given).unwrap(),
                Registration::AlreadyRegistered(project.clone())
            );
        }
        assert_eq!(
            register(&nook, &repo.join(".git"), None).unwrap(),
            Registration::AlreadyRegistered(project)
        );
        assert_eq!(std::fs::read(nook.projects_file()).unwrap(), before);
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
        let message = error.to_string();
        assert!(message.contains("run `nook init` in it"), "{message}");
        assert!(
            message.contains("`nook project relocate <project>`") && message.contains("was moved"),
            "{message}"
        );
    }

    #[test]
    fn non_repository_suggests_git_init() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let plain = temp.path().join("plain");
        std::fs::create_dir(&plain).unwrap();

        let error = register(&nook, &plain, None).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "{} is not in a Git repository; nook needs Git, so run `git init` there first",
                plain.display()
            )
        );
        assert!(!nook.projects_file().exists());
    }

    #[test]
    fn missing_directory_is_reported_as_such() {
        let temp = TempHome::new();
        let missing = temp.path().join("missing");
        assert_eq!(
            find_repository(&missing).unwrap_err().to_string(),
            format!("{} is not a directory", missing.display())
        );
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
        let message = error.to_string();
        assert!(
            message.starts_with(
                "git rev-parse --git-common-dir --is-bare-repository failed: \
                 fatal: not a git repository: "
            ),
            "{message}"
        );
    }

    #[test]
    fn bare_repository_is_rejected() {
        let temp = TempHome::new();
        let bare = temp.path().join("bare.git");
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "--bare"]);
        assert_eq!(
            find_repository(&bare).unwrap_err().to_string(),
            format!(
                "{} is a bare repository; register a repository that has a worktree",
                bare.join(".").display()
            )
        );
    }

    #[test]
    fn registry_file_is_private_and_keeps_unknown_keys() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        nook.create().unwrap();
        let old = "future = 1\n\n[projects.old]\ngit_dir = \"/src/old/.git\"\nfuture = true\n";
        std::fs::write(nook.projects_file(), old).unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);

        added(&nook, &repo, None);
        let text = std::fs::read_to_string(nook.projects_file()).unwrap();
        let document: toml::Table = text.parse().unwrap();
        assert_eq!(document["future"].as_integer(), Some(1), "{text}");
        assert_eq!(
            document["projects"]["old"]["future"].as_bool(),
            Some(true),
            "{text}"
        );
        // The entry from before display names is not rewritten.
        assert!(
            !document["projects"]["old"]
                .as_table()
                .unwrap()
                .contains_key("name")
        );
        let names: Vec<String> = Registry::load(&nook)
            .unwrap()
            .projects()
            .map(|project| project.display_name.to_string())
            .collect();
        assert_eq!(names, ["old", "repo"]);
        let mode = std::fs::metadata(nook.projects_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn an_entry_from_before_display_names_shows_its_key() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        temp.register_project("my-app", &repo);

        let registry = Registry::load(&nook).unwrap();
        let project = registry.resolve(&repo).unwrap();
        assert_eq!(project.name, name("my-app"));
        assert_eq!(project.display_name, display("my-app"));
        assert_eq!(registry.label(&project), "my-app");
        assert_eq!(
            register(&nook, &repo, None).unwrap(),
            Registration::AlreadyRegistered(project)
        );
    }

    #[test]
    fn rename_changes_only_the_name_of_the_entry() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        nook.create().unwrap();
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let git_dir = repo.join(".git");
        std::fs::write(
            nook.projects_file(),
            format!(
                "future = 1\n\n[projects.app-k3x9]\nname = \"Old\"\nfuture = true\n\
                 git_dir = {:?}\n\n[projects.legacy]\ngit_dir = \"/src/legacy/.git\"\n",
                git_dir.to_str().unwrap()
            ),
        )
        .unwrap();

        let project = rename(&nook, &name("app-k3x9"), display("Shop API")).unwrap();

        assert_eq!(project.name, name("app-k3x9"));
        assert_eq!(project.display_name, display("Shop API"));
        let text = std::fs::read_to_string(nook.projects_file()).unwrap();
        let document: toml::Table = text.parse().unwrap();
        assert_eq!(document["future"].as_integer(), Some(1), "{text}");
        let entry = document["projects"]["app-k3x9"].as_table().unwrap();
        assert_eq!(entry["name"].as_str(), Some("Shop API"));
        assert_eq!(entry["future"].as_bool(), Some(true));
        assert_eq!(entry["git_dir"].as_str(), git_dir.to_str());
        let legacy = document["projects"]["legacy"].as_table().unwrap();
        assert_eq!(legacy.len(), 1, "{text}");
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&repo).unwrap(), project);
        // Nothing was moved or created for the project.
        assert!(!nook.project_dir(&project.name).exists());
        assert!(!nook.worktrees(&project.name).exists());
    }

    #[test]
    fn rename_of_an_entry_from_before_display_names_adds_the_name() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        temp.register_project("app", &repo);

        rename(&nook, &name("app"), display("Shop")).unwrap();

        let project = Registry::load(&nook).unwrap().resolve(&repo).unwrap();
        assert_eq!(project.name, name("app"));
        assert_eq!(project.display_name, display("Shop"));
    }

    #[test]
    fn rename_of_an_unknown_project_is_rejected() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let other = added(&nook, &repo, None);
        let before = std::fs::read_to_string(nook.projects_file()).unwrap();

        let error = rename(&nook, &name("unknown"), display("Shop")).unwrap_err();

        assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
        assert_eq!(
            std::fs::read_to_string(nook.projects_file()).unwrap(),
            before
        );
        assert_eq!(
            Registry::load(&nook)
                .unwrap()
                .find_by_name(&other.name)
                .unwrap(),
            other
        );
    }

    #[test]
    fn a_project_whose_repository_is_gone_can_be_renamed() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let project = added(&nook, &repo, None);
        std::fs::remove_dir_all(&repo).unwrap();

        let renamed = rename(&nook, &project.name, display("Shop")).unwrap();

        assert_eq!(renamed.display_name, display("Shop"));
        assert_eq!(renamed.git_dir, project.git_dir);
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.find_by_name(&project.name).unwrap(), renamed);
    }

    #[test]
    fn a_moved_repository_is_found_again_after_relocate_and_keeps_its_data() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let before = added(&nook, &repo, Some("Shop"));
        let data = nook.project_dir(&before.name).join("note");
        std::fs::create_dir_all(data.parent().unwrap()).unwrap();
        std::fs::write(&data, "keep").unwrap();
        let moved = temp.path().join("moved");
        std::fs::rename(&repo, &moved).unwrap();
        let in_subdirectory = moved.join("src");
        std::fs::create_dir(&in_subdirectory).unwrap();

        let relocation = relocate(&nook, &before.name, &in_subdirectory).unwrap();

        let project = Project {
            git_dir: moved.join(".git"),
            ..before
        };
        assert_eq!(relocation.project, project);
        assert_eq!(relocation.unrepaired, None);
        let resolved = Registry::load(&nook).unwrap().resolve(&moved).unwrap();
        assert_eq!(resolved, project);
        assert_eq!(std::fs::read_to_string(&data).unwrap(), "keep");

        let written = std::fs::read(nook.projects_file()).unwrap();
        let again = relocate(&nook, &project.name, &moved).unwrap();
        assert_eq!(again.project, project);
        assert_eq!(std::fs::read(nook.projects_file()).unwrap(), written);
    }

    #[test]
    fn relocate_repairs_the_worktrees_of_a_moved_repository_and_reports_the_others() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let good = temp.path().join("good");
        add_worktree(&repo, &good);
        let broken = temp.path().join("broken");
        git(
            &repo,
            &["worktree", "add", "-b", "other", broken.to_str().unwrap()],
        );
        std::fs::remove_file(broken.join(".git")).unwrap();
        std::fs::create_dir(broken.join(".git")).unwrap();
        let project = added(&nook, &repo, None);
        let moved = temp.path().join("moved");
        std::fs::rename(&repo, &moved).unwrap();
        find_repository(&good).unwrap_err();

        let relocation = relocate(&nook, &project.name, &moved).unwrap();

        let unrepaired = relocation.unrepaired.unwrap();
        assert!(
            unrepaired.contains(broken.to_str().unwrap()),
            "{unrepaired}"
        );
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&good).unwrap(), relocation.project);
    }

    #[test]
    fn relocate_to_a_copy_leaves_the_worktrees_with_the_original() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let worktree = temp.path().join("wt");
        add_worktree(&repo, &worktree);
        let project = added(&nook, &repo, None);
        let copy = temp.path().join("copy");
        let copied = std::process::Command::new("cp")
            .arg("-R")
            .args([&repo, &copy])
            .status()
            .unwrap();
        assert!(copied.success());

        relocate(&nook, &project.name, &copy).unwrap();

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&copy).unwrap().name, project.name);
        assert_eq!(find_repository(&worktree).unwrap(), repo.join(".git"));
    }

    #[test]
    fn relocate_to_the_repository_of_another_project_changes_nothing() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        init_repo(&first);
        init_repo(&second);
        let first = added(&nook, &first, None);
        let other = added(&nook, &second, None);
        let before = std::fs::read(nook.projects_file()).unwrap();

        let error = relocate(&nook, &first.name, &second).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "the repository {} is already registered as the project \"second\"; to use it for \
                 this project, first run `nook project remove {}`",
                other.git_dir.display(),
                other.name
            )
        );
        let error = relocate(&nook, &name("nope"), &second).unwrap_err();
        assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
        assert_eq!(std::fs::read(nook.projects_file()).unwrap(), before);
    }

    #[test]
    fn an_unregistered_project_is_gone_until_its_repository_is_registered_again() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        let other = temp.path().join("other");
        init_repo(&repo);
        init_repo(&other);
        let project = added(&nook, &repo, Some("Shop"));
        let other = added(&nook, &other, None);

        assert_eq!(unregister(&nook, &project.name).unwrap(), project);

        let registry = Registry::load(&nook).unwrap();
        for result in [
            registry.find_by_name(&project.name),
            registry.find("Shop"),
            unregister(&nook, &project.name),
        ] {
            assert!(
                matches!(result, Err(Error::ProjectNotFound { .. })),
                "{result:?}"
            );
        }
        assert!(matches!(
            registry.resolve(&repo),
            Err(Error::ProjectNotRegistered { .. })
        ));
        assert_eq!(registry.projects().collect::<Vec<_>>(), [other]);

        assert_eq!(
            register(&nook, &repo, None).unwrap(),
            Registration::Restored(project.clone())
        );
        assert_eq!(
            register(&nook, &repo, None).unwrap(),
            Registration::AlreadyRegistered(project.clone())
        );

        unregister(&nook, &project.name).unwrap();
        let renamed = Project {
            display_name: display("New"),
            ..project
        };
        assert_eq!(
            register(&nook, &repo, Some(display("New"))).unwrap(),
            Registration::Restored(renamed.clone())
        );
        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&repo).unwrap(), renamed);
    }

    #[test]
    fn a_new_project_is_written_with_the_time_it_was_added_at() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let before = super::now_ms();

        let project = added(&nook, &repo, None);

        let after = super::now_ms();
        let text = std::fs::read_to_string(nook.projects_file()).unwrap();
        let document: toml::Table = text.parse().unwrap();
        let entry = document["projects"][project.name.as_str()]
            .as_table()
            .unwrap();
        let at_ms = entry["added_at_ms"].as_integer().expect(&text);
        assert!((before..=after).contains(&at_ms), "{at_ms} in {text}");
    }

    #[test]
    fn projects_are_ordered_by_the_time_they_were_added_at() {
        let registry = Registry::parse(
            "[projects.c-3333]\ngit_dir = \"/src/c/.git\"\nadded_at_ms = 10\n\
             [projects.b-2222]\ngit_dir = \"/src/b/.git\"\nadded_at_ms = 30\n\
             [projects.a-1111]\ngit_dir = \"/src/a/.git\"\nadded_at_ms = 20\n\
             [projects.e-5555]\ngit_dir = \"/src/e/.git\"\nadded_at_ms = 20\n\
             [projects.z-9999]\ngit_dir = \"/src/z/.git\"\n\
             [projects.d-4444]\ngit_dir = \"/src/d/.git\"\n\
             [projects.f-6666]\ngit_dir = \"/src/f/.git\"\nadded_at_ms = 5\nremoved_at_ms = 1\n",
        )
        .unwrap();

        let order: Vec<_> = registry
            .in_order_added()
            .into_iter()
            .map(|project| project.name.to_string())
            .collect();

        assert_eq!(
            order,
            ["d-4444", "z-9999", "c-3333", "a-1111", "e-5555", "b-2222"]
        );
        // The other order stays as it was.
        let by_name: Vec<_> = registry.projects().map(|project| project.name).collect();
        assert_eq!(by_name.first(), Some(&name("a-1111")));
    }

    #[test]
    fn projects_are_registered_in_the_order_they_are_listed() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let mut expected = Vec::new();
        for folder in ["m", "b", "x"] {
            let repo = temp.path().join(folder);
            init_repo(&repo);
            expected.push(added(&nook, &repo, None));
            // The time has a resolution of a millisecond.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }

        let registry = Registry::load(&nook).unwrap();

        assert_eq!(registry.in_order_added(), expected);
    }

    #[test]
    fn a_restored_project_returns_to_its_place() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let mut projects = Vec::new();
        for folder in ["x", "a", "m"] {
            let repo = temp.path().join(folder);
            init_repo(&repo);
            projects.push(added(&nook, &repo, None));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        unregister(&nook, &projects[0].name).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.in_order_added(), projects[1..]);
        register(&nook, &temp.path().join("x"), None).unwrap();

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.in_order_added(), projects);
    }

    #[test]
    fn the_internal_name_of_a_removed_project_is_not_given_to_another_one() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let removed = temp.path().join("one/repo");
        let repo = temp.path().join("two/repo");
        init_repo(&removed);
        init_repo(&repo);
        temp.register_project("repo-aaaa", &removed);
        unregister(&nook, &name("repo-aaaa")).unwrap();

        let mut draws = ["aaaa", "bbbb"].into_iter();
        let registration =
            register_with(&nook, &repo, None, || draws.next().unwrap().to_owned()).unwrap();

        let Registration::Added(project) = registration else {
            panic!("{registration:?}");
        };
        assert_eq!(project.name, name("repo-bbbb"));
    }

    /// A moved repository that was registered as a new project by mistake.
    #[test]
    fn of_two_removed_projects_with_one_repository_the_last_one_is_restored() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let moved = temp.path().join("moved");
        // Both orders, so that neither the first nor the last name always wins.
        for (old, new) in [("a", "b"), ("d", "c")] {
            temp.register_project(old, &repo);
            std::fs::rename(&repo, &moved).unwrap();
            temp.register_project(new, &moved);
            unregister(&nook, &name(new)).unwrap();
            relocate(&nook, &name(old), &moved).unwrap();
            // The time is in milliseconds, and two removals must differ.
            std::thread::sleep(std::time::Duration::from_millis(5));
            unregister(&nook, &name(old)).unwrap();

            let registration = register(&nook, &moved, None).unwrap();

            assert!(
                matches!(&registration, Registration::Restored(project) if project.name == name(old)),
                "{registration:?}"
            );
            unregister(&nook, &name(old)).unwrap();
            std::fs::rename(&moved, &repo).unwrap();
        }
    }

    #[test]
    fn unknown_keys_survive_unregister_register_and_relocate() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        temp.register_project("app", &repo);
        let registry = std::fs::read_to_string(nook.projects_file()).unwrap();
        let registry = format!("future = 1\n\n{}\nfuture = true\n", registry.trim_end());
        std::fs::write(nook.projects_file(), registry).unwrap();
        let entry = || {
            let text = std::fs::read_to_string(nook.projects_file()).unwrap();
            let document: toml::Table = text.parse().unwrap();
            assert_eq!(document["future"].as_integer(), Some(1), "{text}");
            let entry = document["projects"]["app"].as_table().unwrap().clone();
            assert_eq!(entry["future"].as_bool(), Some(true), "{text}");
            entry
        };
        let before = entry();

        unregister(&nook, &name("app")).unwrap();
        assert_eq!(entry().len(), before.len() + 1);
        register(&nook, &repo, None).unwrap();
        assert_eq!(entry(), before);

        let moved = temp.path().join("moved");
        std::fs::rename(&repo, &moved).unwrap();
        relocate(&nook, &name("app"), &moved).unwrap();
        assert_eq!(entry()["git_dir"].as_str(), moved.join(".git").to_str());
    }

    #[test]
    fn a_path_written_by_hand_matches_through_a_symbolic_link() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        nook.create().unwrap();
        std::fs::write(
            nook.projects_file(),
            format!(
                "[projects.gone]\ngit_dir = \"/nonexistent/.git\"\n\
                 [projects.app]\ngit_dir = {:?}\n",
                link.join(".git").to_str().unwrap()
            ),
        )
        .unwrap();

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(registry.resolve(&repo).unwrap().name, name("app"));
        assert!(matches!(
            register(&nook, &repo, None).unwrap(),
            Registration::AlreadyRegistered(_)
        ));
        unregister(&nook, &name("app")).unwrap();
        assert!(matches!(
            register(&nook, &repo, None).unwrap(),
            Registration::Restored(project) if project.name == name("app")
        ));
    }

    #[test]
    fn a_project_is_found_by_its_internal_name_or_by_a_display_name_of_its_own() {
        let registry = Registry::parse(
            "[projects.a-1111]\nname = \"Shop\"\ngit_dir = \"/src/a/.git\"\n\
             [projects.b-2222]\nname = \"Shop\"\ngit_dir = \"/src/b/.git\"\n\
             [projects.c-3333]\nname = \"a-1111\"\ngit_dir = \"/src/c/.git\"\n\
             [projects.d-4444]\nname = \"My App\"\ngit_dir = \"/src/d/.git\"\n\
             [projects.e-5555]\nname = \"My App\"\ngit_dir = \"/src/e/.git\"\n\
             removed_at_ms = 1\n",
        )
        .unwrap();
        for (text, expected) in [
            ("b-2222", "b-2222"),
            ("a-1111", "a-1111"),
            ("My App", "d-4444"),
        ] {
            assert_eq!(registry.find(text).unwrap().name, name(expected));
        }
        let message = registry.find("Shop").unwrap_err().to_string();
        assert!(
            message.contains("a-1111 (/src/a/.git), b-2222 (/src/b/.git)"),
            "{message}"
        );
        let message = registry.find("No Such").unwrap_err().to_string();
        assert!(message.contains("\"No Such\""), "{message}");
    }

    #[test]
    fn projects_with_the_same_display_name_are_told_apart_by_their_folder() {
        let registry = Registry::parse(
            "[projects.a-1111]\nname = \"Shop\"\ngit_dir = \"/src/a/.git\"\n\
             [projects.b-2222]\nname = \"Shop\"\ngit_dir = \"/src/modules/b\"\n\
             [projects.c-3333]\nname = \"Other\"\ngit_dir = \"/src/c/.git\"\n\
             [projects.legacy]\ngit_dir = \"/src/legacy/.git\"\n",
        )
        .unwrap();
        let labels: Vec<String> = registry
            .projects()
            .map(|project| registry.label(&project))
            .collect();
        assert_eq!(
            labels,
            ["Shop (/src/a)", "Shop (/src/modules/b)", "Other", "legacy"]
        );
    }

    #[test]
    fn a_legacy_key_is_the_display_name_and_can_equal_another_one() {
        let registry = Registry::parse(
            "[projects.api]\ngit_dir = \"/src/x/.git\"\n\
             [projects.api-1111]\nname = \"api\"\ngit_dir = \"/src/api/.git\"\n",
        )
        .unwrap();
        let labels: Vec<String> = registry
            .projects()
            .map(|project| registry.label(&project))
            .collect();
        assert_eq!(labels, ["api (/src/x)", "api (/src/api)"]);
    }

    #[test]
    fn a_change_of_the_registry_waits_for_the_lock() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let project = added(&nook, &repo, None);
        let lock = super::lock_registry(&nook).unwrap();
        let (done, finished) = std::sync::mpsc::channel();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                rename(&nook, &project.name, display("Shop")).unwrap();
                done.send(()).unwrap();
            });
            let waited = finished.recv_timeout(std::time::Duration::from_millis(300));
            assert!(waited.is_err(), "the change did not wait for the lock");
            drop(lock);
            finished
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("the change went on when the lock was released");
        });

        let registry = Registry::load(&nook).unwrap();
        assert_eq!(
            registry.find_by_name(&project.name).unwrap().display_name,
            display("Shop")
        );
    }

    #[test]
    fn the_registry_is_replaced_in_one_rename() {
        use std::io::Read;

        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = temp.path().join("repo");
        init_repo(&repo);
        let project = added(&nook, &repo, None);
        let before = std::fs::read_to_string(nook.projects_file()).unwrap();
        let mut reader = std::fs::File::open(nook.projects_file()).unwrap();

        rename(&nook, &project.name, display("Shop")).unwrap();

        // A reader that opened the file earlier sees all of the old one, and no
        // file is left beside the new one.
        let mut seen = String::new();
        reader.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, before);
        let after = std::fs::read_to_string(nook.projects_file()).unwrap();
        assert!(after.contains("Shop"), "{after}");
        assert!(!nook.projects_file().with_extension("toml.tmp").exists());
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
            (
                "[projects.app]\ngit_dir = \"/a\"\nremoved_at_ms = true",
                "`projects.app.removed_at_ms` must be an integer",
            ),
            (
                "[projects.app]\ngit_dir = \"/a\"\nadded_at_ms = \"now\"",
                "`projects.app.added_at_ms` must be an integer",
            ),
            (
                "[projects.app]\ngit_dir = \"/a\"\nname = 1",
                "`projects.app.name` must be a string",
            ),
            (
                "[projects.app]\ngit_dir = \"/a\"\nname = \" \"",
                "`projects.app.name`: invalid project name \" \": it is blank",
            ),
            (
                "[projects.app]\ngit_dir = \"/a\"\nname = \"a\\nb\"",
                "it contains a control character",
            ),
        ] {
            let reason = Registry::parse(text).unwrap_err();
            assert!(reason.contains(expected), "{text:?}: {reason}");
        }
    }
}
