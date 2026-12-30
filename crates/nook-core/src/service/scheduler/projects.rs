//! What a client asks about the projects and changes in their list. A client may be on another
//! machine, so it cannot read the list, or look at a repository, itself.

use std::fs;
use std::path::{Path, PathBuf};

use super::Scheduler;
use crate::Error;
use crate::records::config::{self, Kind};
use crate::repository::project::protocol::{
    AddedProject, ListedProject, Place, ProjectKey, ProjectList, ProposedFile,
};
use crate::repository::project::{self, DisplayName, Project, ProjectName, Registry};
use crate::repository::repositories;
use crate::service::init::{self, Draft, Initialized, Preset};
use crate::system::error::describe;
use crate::system::paths::NookDir;

impl Scheduler {
    /// The registered projects, and what `dir` is.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Registry::load`].
    pub(crate) async fn projects(&self, dir: Option<PathBuf>) -> Result<ProjectList, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let projects = registry.in_order_added().into_iter();
            Ok(ProjectList {
                projects: projects.map(|it| listed(&registry, it)).collect(),
                groups: registry.groups(),
                place: dir.map_or(Place::Elsewhere, |dir| place(&registry, &dir)),
                home: home(&this.0.nook).map(Path::to_owned),
            })
        })
        .await
    }

    /// The project that `key` names.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Registry::load`], [`Registry::resolve`], and
    /// [`Registry::find`].
    pub(crate) async fn find_project(&self, key: ProjectKey) -> Result<ListedProject, Error> {
        self.blocking(move |this| {
            let registry = Registry::load(&this.0.nook)?;
            let project = match key {
                ProjectKey::Dir(dir) => registry.resolve(&dir)?,
                ProjectKey::Name(name) => registry.find(&name)?,
            };
            Ok(listed(&registry, project))
        })
        .await
    }

    /// Changes the display name of `project`, and returns the project as it is then.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`project::rename`].
    pub(crate) async fn rename_project(
        &self,
        project: ProjectName,
        name: DisplayName,
    ) -> Result<ListedProject, Error> {
        self.blocking(move |this| {
            let project = project::rename(&this.0.nook, &project, name)?;
            this.projects_changed();
            Ok(listed(&Registry::load(&this.0.nook)?, project))
        })
        .await
    }

    /// The names of the agents of `project`. The first one is the default.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`config::load_project`].
    pub(crate) async fn agents(&self, project: ProjectName) -> Result<Vec<String>, Error> {
        self.blocking(move |this| {
            let (_, loaded) = config::load_project(&this.0.nook, &project)?;
            let agents = loaded.config.agents.into_iter();
            Ok(agents.map(|agent| agent.name).collect())
        })
        .await
    }

    /// The repositories that can be added as projects: the one in the folder `first` unless
    /// it is registered, and then those that [`repositories::find`] finds.
    ///
    /// # Errors
    ///
    /// Fails if the home directory is not known, and as [`Registry::load`] does.
    pub(crate) async fn repositories(&self, first: Option<PathBuf>) -> Result<Vec<PathBuf>, Error> {
        self.blocking(move |this| {
            let home = home(&this.0.nook);
            let home = home.ok_or_else(|| Error::other("the home directory is not known"))?;
            let registry = Registry::load(&this.0.nook)?;
            let registered: Vec<_> = registry.projects().map(|it| it.git_dir).collect();
            let mut found = repositories::find(home, &registered);
            if let Some(first) = first
                && let Err(Error::ProjectNotRegistered { repository }) = registry.resolve(&first)
            {
                // The folder may be another worktree of a repository that was found.
                found.retain(|folder| {
                    let git_dir = fs::canonicalize(folder.join(".git"));
                    !git_dir.is_ok_and(|git_dir| git_dir == repository)
                });
                found.insert(0, first);
            }
            // No other one can be registered, or be sent.
            found.retain(|folder| folder.to_str().is_some());
            Ok(found)
        })
        .await
    }

    /// The `nook.toml` that the repository with the directory `dir` can get, or `None` if it
    /// needs none. It is for the kinds of project with the names `presets`, or else for those
    /// that Nook finds. Changes nothing.
    ///
    /// # Errors
    ///
    /// Fails as [`init::propose`] does, and if there is no such kind. Also if `presets` are
    /// given and no file is needed, because the user has not agreed to go without one.
    pub(crate) async fn propose_project(
        &self,
        dir: PathBuf,
        presets: Option<Vec<String>>,
    ) -> Result<Option<ProposedFile>, Error> {
        self.blocking(move |this| {
            let Some(proposal) = init::propose(&this.0.nook, &dir)? else {
                return match presets {
                    Some(_) => Err(Error::other(
                        "a nook.toml is not needed anymore; add the project again",
                    )),
                    None => Ok(None),
                };
            };
            let presets = match presets {
                Some(names) => {
                    let wanted = names.iter().map(|name| Preset::named(name));
                    let wanted = wanted.collect::<Result<_, _>>();
                    wanted.map_err(|unknown| Error::other(unknown.to_string()))?
                }
                None => proposal.found.clone(),
            };
            Ok(Some(ProposedFile {
                path: proposal.path(),
                draft: proposal.draft(&presets, Kind::of_template()),
                presets: presets.iter().map(|it| it.name.to_owned()).collect(),
            }))
        })
        .await
    }

    /// Registers the repository with the directory `dir`, and writes `nook_toml` if it has
    /// none and needs one.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`init::init`].
    pub(crate) async fn add_project(
        &self,
        dir: PathBuf,
        nook_toml: Option<Draft>,
    ) -> Result<AddedProject, Error> {
        self.blocking(move |this| {
            let Initialized {
                registration,
                nook_toml,
                kind_hints,
            } = init::init(&this.0.nook, &dir, None, |_| Ok(nook_toml))?;
            this.projects_changed();
            let (project, how) = registration.into_parts();
            Ok(AddedProject {
                project: project.name,
                how,
                nook_toml: nook_toml.map_err(|error| describe(&error)),
                kind_hints,
            })
        })
        .await
    }
}

/// The home directory of the user, which has the data directory.
fn home(nook: &NookDir) -> Option<&Path> {
    nook.root().parent()
}

pub(super) fn listed(registry: &Registry, project: Project) -> ListedProject {
    ListedProject {
        label: registry.label(&project),
        project,
    }
}

/// What `dir` is. One that git cannot read is like one without a repository.
fn place(registry: &Registry, dir: &Path) -> Place {
    match registry.resolve(dir) {
        Ok(project) => Place::Project(project.name),
        Err(Error::ProjectNotRegistered { .. }) => {
            project::worktree_root(dir).map_or(Place::Elsewhere, Place::Unregistered)
        }
        Err(_) => Place::Elsewhere,
    }
}

#[cfg(test)]
mod tests;
