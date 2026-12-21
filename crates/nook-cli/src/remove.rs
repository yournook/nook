//! `nook project remove`: make nook forget a project.

use nook_client as client;
use nook_client::text::one_line;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{RemoveProject, Request, Response};

use crate::current_project;

/// Removes the project called `name`, or the one of the current directory, and
/// says how to get it back.
pub fn remove(name: Option<&str>) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let registry = Registry::load(&nook)?;
    let project = match name {
        Some(name) => registry.find(name)?,
        None => current_project(&registry)?,
    };
    let request = Request::RemoveProject(RemoveProject {
        project: project.name,
    });
    match client::connect(&nook)?.request(&request)? {
        Response::ProjectRemoved => {}
        other => return Err(client::unexpected(other)),
    }
    println!(
        "removed the project \"{}\"\n\
         Its repository {} and its tasks are kept. To get it back, run `nook init` there.",
        one_line(project.display_name.as_str()),
        one_line(&project.git_dir.to_string_lossy())
    );
    Ok(())
}
