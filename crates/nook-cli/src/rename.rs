//! `nook project rename`: change the name that is shown for a project.

use anyhow::Context;
use nook_core::paths::NookDir;
use nook_core::project::{self, DisplayName, Registry};

use nook_client::text::one_line;

/// Renames the project of the current directory and prints the old and the
/// new name.
pub fn rename(name: DisplayName) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let old = Registry::load(&nook)?.resolve(&dir)?;
    let project = project::rename(&nook, &old.name, name)?;
    // Another project may have the new name, which the label tells apart.
    let label = Registry::load(&nook)?.label(&project);
    println!(
        "renamed the project \"{}\" to \"{}\"",
        one_line(old.display_name.as_str()),
        one_line(&label)
    );
    Ok(())
}
