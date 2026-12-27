//! What `nook init` does, without saying it: register a repository and give it
//! a `nook.toml`.

use std::io;
use std::path::{Path, PathBuf};

pub use nook_presets::{Draft, PRESETS, Preset};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::{self, Kind, Sandbox, Settings};
use crate::git::{ensure_new_enough, git};
use crate::paths::NookDir;
use crate::project::{self, DisplayName, Registration};

/// What the user has to know about a `nook.toml` without a gate.
pub const NO_GATE: &str =
    "It has no gate, so a person has to look at every task until you write one.";

/// Commits nothing but the file, from any directory of the working tree.
pub const HOW_TO_COMMIT: &str =
    "git add :/nook.toml && git commit -m \"Add nook.toml\" -- :/nook.toml";

/// What happened to the `nook.toml` of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NookToml {
    /// One was created at this path. It is to be reviewed and committed to the
    /// default branch.
    Created(PathBuf),
    /// Something of that name existed at this path, and nothing was written.
    Kept(PathBuf),
    /// None was created, because `~/.nook/nook.toml` has an agent and a gate, and
    /// those of the new file would replace them.
    NotNeeded,
    /// None was created, because the user did not want it.
    Declined,
}

/// A repository without a `nook.toml`, for which one can be created.
#[derive(Debug)]
pub struct Proposal {
    root: PathBuf,
    /// The kinds of project that the files in its top directory show. Never empty.
    pub found: Vec<&'static Preset>,
}

impl Proposal {
    /// The one for the repository with the top directory `root`, or `None` if nook would
    /// create no file there.
    fn new(root: &Path, home: &Settings) -> Option<Self> {
        let is_missing = root.join(config::CONFIG_FILE).symlink_metadata().is_err();
        (is_missing && !home.has_agent_and_gate()).then(|| Self {
            found: Preset::found_in(root),
            root: root.to_owned(),
        })
    }

    /// Where the file will be.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.root.join(config::CONFIG_FILE)
    }

    /// The file if the project is of all the kinds `presets` and has an agent of the kind
    /// `agent`.
    #[must_use]
    pub fn draft(&self, presets: &[&'static Preset], agent: Kind) -> Draft {
        nook_presets::draft(
            &self.root,
            presets,
            |file| self.is_tracked(file),
            |needs| {
                let write = needs.write.iter().map(|&dir| dir.to_owned());
                let sandbox = Sandbox {
                    write: write.collect(),
                    localhost: needs.localhost,
                    ..Sandbox::default()
                };
                agent.template(&needs.commands, &sandbox)
            },
        )
    }

    /// Whether Git has `file`, so that every worktree has it too. Nook leaves a copied file out
    /// of the commit of a task, so a change of a tracked one would get lost. If Git cannot say
    /// it, the file is not taken for tracked, because a task that lacks a file fails.
    fn is_tracked(&self, file: &str) -> bool {
        let listed = git(&self.root, ["ls-files", "--error-unmatch", "--", file]).succeeds();
        listed.unwrap_or(false)
    }
}

/// What [`init`] would let the user choose from for the repository that contains `dir`, or
/// `None` if it would create no `nook.toml`. Changes nothing.
///
/// # Errors
///
/// Fails if Git is too old, and returns the errors of [`project::worktree_root`] and
/// [`config::home_settings`].
pub fn propose(nook: &NookDir, dir: &Path) -> Result<Option<Proposal>, Error> {
    ensure_new_enough(None)?;
    let root = project::worktree_root(dir)?;
    Ok(Proposal::new(&root, &config::home_settings(nook)?))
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
/// already have an agent and a gate. Those of the new file would replace them.
///
/// Before anything is written, and only if a file is to be created, `choose` says
/// which one, or `None` for none.
///
/// It succeeds again if it is run for a registered repository without a name or
/// with the name that the project has, so that a run that stopped between the
/// two steps can be completed.
///
/// # Errors
///
/// Fails if Git is too old, and returns the errors of [`project::worktree_root`],
/// [`config::home_settings`], `choose`, and [`project::register`]. Nothing is registered
/// then. Also fails, and writes nothing, if the repository is registered under another name
/// than `name`.
pub fn init(
    nook: &NookDir,
    dir: &Path,
    name: Option<DisplayName>,
    choose: impl FnOnce(&Proposal) -> io::Result<Option<Draft>>,
) -> Result<Initialized, Error> {
    ensure_new_enough(None)?;
    let root = project::worktree_root(dir)?;
    let home = config::home_settings(nook)?;
    let path = root.join(config::CONFIG_FILE);
    let is_missing = path.symlink_metadata().is_err();
    let proposal = Proposal::new(&root, &home);
    let draft = match &proposal {
        Some(proposal) => choose(proposal)
            .map_err(|source| Error::failed("could not ask about the nook.toml", source))?,
        None => None,
    };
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
    let nook_toml = match draft {
        Some(draft) => config::create(&root, &draft.text).map(|created| {
            if created {
                NookToml::Created(path)
            } else {
                NookToml::Kept(path)
            }
        }),
        None if proposal.is_some() => Ok(NookToml::Declined),
        None if is_missing => Ok(NookToml::NotNeeded),
        None => Ok(NookToml::Kept(path)),
    };
    Ok(Initialized {
        registration,
        nook_toml,
        kind_hints: config::kind_hints_in(home, &root),
    })
}

#[cfg(test)]
mod tests;
