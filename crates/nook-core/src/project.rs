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
//! An entry without `name`, as a person may write it, shows its key as the
//! display name. The entry is not rewritten until it is renamed.
//!
//! `added_at_ms` is the time at which [`register`] added the project, in
//! milliseconds since the epoch. [`Registry::in_order_added`] orders the
//! projects by it, the oldest first, so that a project keeps its place. An
//! entry without it comes before the others, and equal times are ordered by
//! internal name.
//!
//! A project that was removed keeps its entry, with the time in
//! `removed_at_ms`. Nook then acts as if the project were not registered, and
//! [`register`] finds the entry again, with everything stored under its name,
//! `added_at_ms` included, so that the project returns to its place.
//!
//! Projects can be put together in groups, see [`group`].
//!
//! Keys nook does not know are kept as they are, so a registry written by a
//! newer nook can still be read and updated by an older one.

pub mod group;
pub mod lead_may;
pub mod protocol;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use toml::Table;

use crate::Error;
use crate::git::git;
use crate::lock::ProjectLock;
use crate::paths::{NookDir, is_there};
use crate::private;
use crate::project::group::{GroupEntry, GroupId, GroupName};
use crate::project::lead_may::LeadMay;

const MAX_NAME_LEN: usize = 64;
/// The name of a project that has no usable name of its own.
const FALLBACK_NAME: &str = "project";
/// The characters drawn after the name of the folder.
const SUFFIX_LEN: usize = 4;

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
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

impl TryFrom<String> for DisplayName {
    type Error = Error;

    fn try_from(name: String) -> Result<Self, Error> {
        name.parse()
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    /// The keys that nook does not know, so that rewriting the file keeps them.
    #[serde(flatten)]
    unknown: Table,
    #[serde(default)]
    projects: BTreeMap<ProjectName, Entry>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    groups: BTreeMap<GroupId, GroupEntry>,
}

/// One project in `projects.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    #[serde(deserialize_with = "absolute")]
    git_dir: PathBuf,
    /// An entry without it shows its key.
    name: Option<DisplayName>,
    /// In milliseconds since the epoch. An entry without it comes before the others.
    added_at_ms: Option<i64>,
    /// A project that was removed. In milliseconds since the epoch: of two with the
    /// same repository, the later one is restored.
    removed_at_ms: Option<i64>,
    /// The group that the project is in. It is in none if there is no group with this name.
    group: Option<GroupId>,
    /// What the lead may do without being asked.
    #[serde(default, skip_serializing_if = "LeadMay::is_nothing")]
    lead_may: LeadMay,
    #[serde(flatten)]
    unknown: Table,
}

fn absolute<'de, D: Deserializer<'de>>(from: D) -> Result<PathBuf, D::Error> {
    let path = PathBuf::deserialize(from)?;
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(D::Error::custom("must be an absolute path"))
    }
}

impl Entry {
    fn project(&self, name: &ProjectName) -> Project {
        Project {
            name: name.clone(),
            display_name: self.name.clone().unwrap_or_else(|| name.into()),
            git_dir: self.git_dir.clone(),
        }
    }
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

    fn parse(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|error| error.to_string())
    }

    /// Changes the registry on disk, unless `change` fails or leaves it as it is. The
    /// registry is locked while it is read and rewritten, and the new file replaces the old
    /// one in a single rename, so concurrent changes do not lose each other's entries and
    /// readers never see a partial file.
    fn change<T>(
        nook: &NookDir,
        change: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let _lock = ProjectLock::acquire(&nook.projects_lock())?;
        let before = Self::load(nook)?;
        let mut after = before.clone();
        let done = change(&mut after)?;
        if after != before {
            let path = nook.projects_file();
            let what = || format!("could not write {}", path.display());
            let text = toml::to_string(&after).map_err(|source| Error::failed(what(), source))?;
            private::replace(&path, text.as_bytes())
                .map_err(|source| Error::failed(what(), source))?;
        }
        Ok(done)
    }

    /// Every registered project, ordered by internal name.
    pub fn projects(&self) -> impl Iterator<Item = Project> + '_ {
        let entries = self.projects.iter();
        let entries = entries.filter(|(_, entry)| entry.removed_at_ms.is_none());
        entries.map(|(name, entry)| entry.project(name))
    }

    /// Every registered project, in the order in which they were added. A
    /// project without the time of its registration comes before the others,
    /// and projects with the same time are ordered by internal name.
    #[must_use]
    pub fn in_order_added(&self) -> Vec<Project> {
        let mut projects: Vec<_> = self.projects().collect();
        // The sort is stable and `projects` is ordered by internal name, which
        // settles equal times. A missing time is less than any time.
        projects.sort_by_key(|project| self.projects[&project.name].added_at_ms);
        projects
    }

    /// The project registered under the internal name `name`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] if no project has that name.
    pub fn find_by_name(&self, name: &ProjectName) -> Result<Project, Error> {
        let entry = self.projects.get(name);
        entry
            .filter(|entry| entry.removed_at_ms.is_none())
            .map(|entry| entry.project(name))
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
        if let Some(project) = self
            .projects()
            .find(|project| project.name.as_str() == name)
        {
            return Ok(project);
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
        // Equal paths first, so that the other projects, which may be on a disk
        // that does not answer, are only looked at if nothing else is left.
        self.projects()
            .find(|project| project.git_dir == git_dir)
            .or_else(|| {
                self.projects()
                    .find(|project| is_same_dir(&project.git_dir, git_dir))
            })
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
            .projects()
            .any(|other| other.name != project.name && other.display_name == project.display_name);
        if shared {
            let folder = dot_git_parent(&project.git_dir).unwrap_or(&project.git_dir);
            format!("{} ({})", project.display_name, folder.display())
        } else {
            project.display_name.to_string()
        }
    }

    /// Changes the entry of the registered project `name`, and nothing else in it. Returns the
    /// project as it was.
    fn update(
        &mut self,
        name: &ProjectName,
        change: impl FnOnce(&mut Entry),
    ) -> Result<Project, Error> {
        let project = self.find_by_name(name)?;
        self.projects.entry(name.clone()).and_modify(change);
        Ok(project)
    }

    /// Takes the mark off the project with the Git directory `git_dir` that was
    /// removed last, and returns it, or `None` if there is none. It is shown as
    /// `display_name` if that is given.
    fn restore(&mut self, git_dir: &Path, display_name: Option<&DisplayName>) -> Option<Project> {
        let removed = self.projects.iter_mut();
        let removed = removed.filter(|(_, entry)| {
            entry.removed_at_ms.is_some() && is_same_dir(&entry.git_dir, git_dir)
        });
        let (name, entry) = removed.max_by_key(|(_, entry)| entry.removed_at_ms)?;
        entry.removed_at_ms = None;
        if let Some(display_name) = display_name {
            entry.name = Some(display_name.clone());
        }
        Some(entry.project(name))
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

    let registration = Registry::change(nook, |registry| {
        if let Some(existing) = registry.find_by_git_dir(&git_dir) {
            return Ok(Registration::AlreadyRegistered(existing));
        }
        if let Some(project) = registry.restore(&git_dir, display_name.as_ref()) {
            return Ok(Registration::Restored(project));
        }
        let base = internal_name_base(&folder_name.to_string_lossy());
        let name = loop {
            let candidate: ProjectName = format!("{base}-{}", suffix())
                .parse()
                .expect("the base and the suffix make a valid name");
            let taken = registry.projects.contains_key(&candidate)
                || is_there(&nook.project_dir(&candidate))?
                || is_there(&nook.worktrees(&candidate))?;
            if !taken {
                break candidate;
            }
        };
        let entry = Entry {
            git_dir,
            name: display_name.or_else(|| Some(DisplayName::from_folder(folder_name))),
            added_at_ms: Some(now_ms()),
            removed_at_ms: None,
            group: None,
            lead_may: LeadMay::default(),
            unknown: Table::new(),
        };
        let project = entry.project(&name);
        registry.projects.insert(name, entry);
        Ok(Registration::Added(project))
    })?;
    match &registration {
        Registration::Added(project) => tracing::info!(
            project = %project.name,
            display_name = %project.display_name,
            git_dir = %project.git_dir.display(),
            "registered project"
        ),
        Registration::Restored(project) => {
            tracing::info!(project = %project.name, "restored project");
        }
        Registration::AlreadyRegistered(_) => {}
    }
    Ok(registration)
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
    let shown = Some(display_name.clone());
    let project = Registry::change(nook, |registry| {
        registry.update(name, |entry| entry.name = shown)
    })?;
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

/// Makes nook forget the project `name` and returns it, with the name of its group if it was
/// the last project there, so that the group is gone too. Its entry stays, with a
/// mark, so that [`register`] finds it again, then in no group. Nothing else changes: the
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
pub(crate) fn unregister(
    nook: &NookDir,
    name: &ProjectName,
) -> Result<(Project, Option<GroupName>), Error> {
    let removed_at_ms = Some(now_ms());
    let (project, groups) = Registry::change(nook, |registry| {
        registry.regroup(|registry| {
            registry.update(name, |entry| {
                entry.removed_at_ms = removed_at_ms;
                entry.group = None;
                entry.lead_may = LeadMay::default();
            })
        })
    })?;
    tracing::info!(project = %name, "removed project");
    Ok((project, groups.into_iter().next()))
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
/// path is not UTF-8, if the project lock cannot be taken, if nobody can tell whether the project
/// has tasks, and if the registry cannot be read or written. The registry is unchanged then.
pub fn relocate(nook: &NookDir, name: &ProjectName, dir: &Path) -> Result<Relocation, Error> {
    let git_dir = find_repository(dir)?;
    // Not while the registry is locked, because the disk may not answer.
    let has_database = nook.has_database(name);

    let (from, relocation) = Registry::change(nook, |registry| {
        let project = registry.find_by_name(name)?;
        let from = project.git_dir.clone();
        let mut unrepaired = None;
        if from == git_dir {
            let relocation = Relocation {
                project,
                unrepaired,
            };
            return Ok((from, relocation));
        }
        if let Some(other) = registry.find_by_git_dir(&git_dir)
            && other.name != project.name
        {
            return Err(Error::other(format!(
                "the repository {} is already registered as the project \"{}\"; to use it for \
                 this project, first run `nook project remove {}`",
                git_dir.display(),
                other.display_name,
                other.name
            )));
        }
        utf8(&git_dir)?;
        registry.update(name, |entry| entry.git_dir.clone_from(&git_dir))?;
        // Before the registry is written, so that a run that stops in between can be
        // repeated. An old place that cannot be looked up is no reason to stay there.
        if !project.git_dir.try_exists().unwrap_or(false) {
            // The lock would be made at a place that is not the one of the project.
            has_database?;
            let _lock = ProjectLock::acquire(&nook.project_lock(name))?;
            let output = git(&git_dir, ["worktree", "repair"]).output()?;
            if !output.status.success() {
                unrepaired = Some(String::from_utf8_lossy(&output.stderr).trim().to_owned());
            }
        }
        let project = Project {
            git_dir: git_dir.clone(),
            ..project
        };
        Ok((
            from,
            Relocation {
                project,
                unrepaired,
            },
        ))
    })?;
    if from != git_dir {
        tracing::info!(
            project = %name,
            from = %from.display(),
            to = %git_dir.display(),
            "re-pointed project"
        );
    }
    Ok(relocation)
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

/// What Git finds when it looks for a repository from a directory upwards.
pub(crate) enum Found {
    /// The canonical Git directory that all worktrees of the repository share.
    Repository(PathBuf),
    /// The Git directory of one that has no worktree there.
    Bare(PathBuf),
    /// There is none.
    Nothing,
}

/// Returns the canonical Git directory shared by all worktrees of the
/// repository that contains `dir`.
///
/// # Errors
///
/// Fails if `dir` is not a directory or not in a Git repository, if the repository has no
/// worktree, and if git fails otherwise, for example in a linked worktree whose
/// repository was moved.
pub(crate) fn find_repository(dir: &Path) -> Result<PathBuf, Error> {
    match look_for_repository(dir)? {
        Found::Repository(git_dir) => Ok(git_dir),
        Found::Bare(git_dir) => Err(Error::other(format!(
            "{} is a bare repository; register a repository that has a worktree",
            git_dir.display()
        ))),
        Found::Nothing => Err(Error::other(format!(
            "{} is not in a Git repository; nook needs Git, so run `git init` there first",
            dir.display()
        ))),
    }
}

/// Looks for the repository that contains `dir`.
///
/// # Errors
///
/// Fails if `dir` is not a directory, and if git fails for another reason than that there is no
/// repository.
pub(crate) fn look_for_repository(dir: &Path) -> Result<Found, Error> {
    if !dir.is_dir() {
        return Err(Error::other(format!(
            "{} is not a directory",
            dir.display()
        )));
    }
    let args = ["rev-parse", "--git-common-dir", "--is-bare-repository"];
    let mut find = git(dir, args);
    let output = find.output()?;
    let unexpected = |detail: String| find.failed(detail);
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // The message git prints when no repository is found while searching
        // up from `dir`. Other failures have causes that `git init` won't fix.
        if detail.starts_with("fatal: not a git repository (or any") {
            return Ok(Found::Nothing);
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
        return Ok(Found::Bare(git_dir));
    }
    fs::canonicalize(&git_dir)
        .map(Found::Repository)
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
    let printed = git(dir, ["rev-parse", "--show-toplevel"]).bytes()?;
    let root = printed.strip_suffix(b"\n").unwrap_or(&printed);
    Ok(PathBuf::from(OsStr::from_bytes(root)))
}

#[cfg(test)]
mod tests;
