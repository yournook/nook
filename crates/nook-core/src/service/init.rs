use std::io;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::records::config::{self, Kind, Sandbox, Settings};
use crate::repository::git::{ensure_new_enough, git};
use crate::repository::project::{self, DisplayName, Registration};
use crate::system::paths::NookDir;

pub use nook_protocol::init::*;

#[derive(Debug)]
pub struct Proposal {
    root: PathBuf,
    /// Never empty.
    pub found: Vec<&'static Preset>,
}

impl Proposal {
    /// `None` if nook would create no file in the repository.
    fn new(root: &Path, home: &Settings) -> Option<Self> {
        let is_missing = root.join(config::CONFIG_FILE).symlink_metadata().is_err();
        (is_missing && !home.has_agent_and_gate()).then(|| Self {
            found: Preset::found_in(root),
            root: root.to_owned(),
        })
    }

    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.root.join(config::CONFIG_FILE)
    }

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

    /// Nook leaves a copied file out of the commit of a task, so a change of a tracked one would
    /// get lost. If Git cannot say it, the file is not taken for tracked, because a task that lacks
    /// a file fails.
    fn is_tracked(&self, file: &str) -> bool {
        let listed = git(&self.root, ["ls-files", "--error-unmatch", "--", file]).succeeds();
        listed.unwrap_or(false)
    }
}

/// `None` if [`init`] would create no `nook.toml`. Changes nothing.
pub fn propose(nook: &NookDir, dir: &Path) -> Result<Option<Proposal>, Error> {
    ensure_new_enough(None)?;
    let root = project::worktree_root(dir)?;
    Ok(Proposal::new(&root, &config::home_settings(nook)?))
}

#[derive(Debug)]
pub struct Initialized {
    pub registration: Registration,
    /// The registration stays if the step for this file fails.
    pub nook_toml: Result<NookToml, Error>,
    /// For the agents of both files, see [`Config::kind_hints`](config::Config::kind_hints).
    pub kind_hints: Vec<String>,
}

/// No `nook.toml` is created if `~/.nook/nook.toml` already has an agent and a gate, because those
/// of the new file would replace them. `choose` is asked before anything is written, and `None`
/// creates no file.
///
/// Succeeds again for a registered repository without a name or with the name that the project has,
/// so that a run that stopped between the two steps can be completed. If this fails, nothing is
/// registered.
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
