//! `nook init`: register the current repository as a project.

use anyhow::Context;
use clap::Args;
use nook_client::text::one_line;
use nook_core::init::{self, Initialized, NookToml};
use nook_core::paths::NookDir;
use nook_core::project::{DisplayName, Registration};

/// Register the current repository as a project.
///
/// Creates a template nook.toml at the root of the working tree if there
/// is none. An existing one is never changed. No template is created if
/// ~/.nook/nook.toml, which applies to every project, already has an agent
/// and a gate.
///
/// The project is shown under the name of the folder unless you give a
/// name. The name can be changed later with `nook project rename`.
#[derive(Debug, Args)]
pub struct InitArgs {
    /// The name to show for the project [default: the name of the folder].
    ///
    /// It may be any text without control characters, and other projects
    /// may have the same name.
    name: Option<DisplayName>,
}

/// Registers the current repository and creates its `nook.toml` if it is missing
/// and `~/.nook/nook.toml` does not already have an agent and a gate. The
/// template would replace those.
///
/// Running it again succeeds if it gives no name or the name that the project
/// has, so that a run that stopped between the two steps can be completed.
pub fn init(InitArgs { name }: InitArgs) -> anyhow::Result<()> {
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let nook = NookDir::from_home()?;
    let Initialized {
        registration,
        nook_toml,
    } = init::init(&nook, &dir, name.clone())?;
    match registration {
        Registration::Added(project) => println!(
            "registered {} as the project \"{}\"",
            one_line(&project.git_dir.to_string_lossy()),
            one_line(project.display_name.as_str())
        ),
        Registration::Restored(project) => println!(
            "registered {} again as the project \"{}\", with the tasks it had",
            one_line(&project.git_dir.to_string_lossy()),
            one_line(project.display_name.as_str())
        ),
        Registration::AlreadyRegistered(project) => {
            if name.is_some_and(|name| name != project.display_name) {
                anyhow::bail!(
                    "{} is already registered as the project \"{}\"; \
                     to change the name, run `nook project rename <name>`",
                    project.git_dir.display(),
                    project.display_name
                );
            }
            println!(
                "{} is already registered as the project \"{}\"",
                one_line(&project.git_dir.to_string_lossy()),
                one_line(project.display_name.as_str())
            );
        }
    }
    match nook_toml? {
        NookToml::NotNeeded => println!(
            "created no nook.toml, because ~/.nook/nook.toml has an agent and a gate\n\
             To change a setting for this project, commit a nook.toml to the default branch."
        ),
        NookToml::Created(path) => println!(
            "created {}\n\
             Review it, then commit it to the default branch. Nook reads it only from there.",
            one_line(&path.to_string_lossy())
        ),
        NookToml::Kept(path) => println!("kept the existing {}", one_line(&path.to_string_lossy())),
        NookToml::Untouched => unreachable!("a different name was refused above"),
    }
    Ok(())
}
