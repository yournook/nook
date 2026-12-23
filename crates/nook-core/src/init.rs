//! What `nook init` does, without saying it: register a repository and give it
//! a `nook.toml`.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::config;
use crate::paths::NookDir;
use crate::project::{self, DisplayName, Registration};

/// What happened to the `nook.toml` of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NookToml {
    /// A template was created at this path. It is to be reviewed and committed
    /// to the default branch.
    Created(PathBuf),
    /// Something of that name existed at this path, and nothing was written.
    Kept(PathBuf),
    /// No template was created, because `~/.nook/nook.toml` has an agent and a
    /// gate, and the template would replace them.
    NotNeeded,
}

/// The result of [`init`].
#[derive(Debug)]
pub struct Initialized {
    /// What happened to the repository in the registry.
    pub registration: Registration,
    /// What happened to its `nook.toml`. The registration stays if this step
    /// fails, so it is told apart from the errors that stop before it.
    pub nook_toml: Result<NookToml, Error>,
    /// What to add to the agents of both files, see
    /// [`Config::kind_hints`](config::Config::kind_hints).
    pub kind_hints: Vec<String>,
}

/// Registers the repository that contains `dir`, as [`project::register`] does,
/// and creates its `nook.toml` if it is missing and `~/.nook/nook.toml` does not
/// already have an agent and a gate. The template would replace those.
///
/// It succeeds again if it is run for a registered repository without a name or
/// with the name that the project has, so that a run that stopped between the
/// two steps can be completed.
///
/// # Errors
///
/// Returns the errors of [`project::worktree_root`], [`config::home_settings`]
/// and [`project::register`]. Nothing is registered then. Also fails, and writes
/// nothing, if the repository is registered under another name than `name`.
pub fn init(nook: &NookDir, dir: &Path, name: Option<DisplayName>) -> Result<Initialized, Error> {
    let root = project::worktree_root(dir)?;
    let home = config::home_settings(nook)?;
    let registration = project::register(nook, dir, name.clone())?;
    if let Registration::AlreadyRegistered(project) = &registration
        && name.is_some_and(|name| name != project.display_name)
    {
        return Err(Error::other(format!(
            "{} is already registered as the project \"{}\"; to change the name, run \
             `nook project rename <name>`",
            project.git_dir.display(),
            project.display_name
        )));
    }
    let path = root.join("nook.toml");
    let nook_toml = if home.has_agent_and_gate() && path.symlink_metadata().is_err() {
        Ok(NookToml::NotNeeded)
    } else {
        config::create_template(&root).map(|created| {
            if created {
                NookToml::Created(path)
            } else {
                NookToml::Kept(path)
            }
        })
    };
    Ok(Initialized {
        registration,
        nook_toml,
        kind_hints: config::kind_hints_in(home, &root),
    })
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::{NookToml, init};
    use crate::paths::NookDir;
    use crate::project::{DisplayName, Registration, Registry};

    fn repository(temp: &TempHome) -> TestRepo {
        let repo = TestRepo::init(temp.path().join("repo"));
        repo.write("README", "hi").commit("init");
        repo
    }

    fn display(name: &str) -> DisplayName {
        name.parse().unwrap()
    }

    #[test]
    fn a_repository_is_registered_and_gets_a_template_once() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = repository(&temp);
        let path = repo.path().join("nook.toml");

        let first = init(&nook, repo.path(), None).unwrap();
        assert!(matches!(first.registration, Registration::Added(_)));
        assert_eq!(first.nook_toml.unwrap(), NookToml::Created(path.clone()));
        let template = std::fs::read_to_string(&path).unwrap();

        let second = init(&nook, repo.path(), None).unwrap();
        assert!(matches!(
            second.registration,
            Registration::AlreadyRegistered(_)
        ));
        assert_eq!(second.nook_toml.unwrap(), NookToml::Kept(path.clone()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), template);
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 1);
    }

    #[test]
    fn no_template_is_created_where_the_home_has_an_agent_and_a_gate() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        nook.create().unwrap();
        std::fs::write(
            nook.config_file(),
            "[[agent]]\nname = \"a\"\ncommand = \"agent\"\n\
             [[gate]]\nname = \"t\"\ncommand = \"true\"\n",
        )
        .unwrap();
        let repo = repository(&temp);

        let done = init(&nook, repo.path(), None).unwrap();

        assert_eq!(done.nook_toml.unwrap(), NookToml::NotNeeded);
        assert!(!repo.path().join("nook.toml").exists());
    }

    #[test]
    fn a_different_name_for_a_registered_project_writes_nothing() {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        let repo = repository(&temp);
        let Registration::Added(project) =
            crate::project::register(&nook, repo.path(), Some(display("Shop"))).unwrap()
        else {
            panic!("the repository was not registered");
        };
        let registry = std::fs::read(nook.projects_file()).unwrap();

        let refused = init(&nook, repo.path(), Some(display("Other"))).unwrap_err();

        assert_eq!(
            refused.to_string(),
            format!(
                "{} is already registered as the project \"Shop\"; to change the name, run \
                 `nook project rename <name>`",
                project.git_dir.display()
            )
        );
        assert_eq!(std::fs::read(nook.projects_file()).unwrap(), registry);
        assert!(!repo.path().join("nook.toml").exists());
    }
}
