//! The repositories of other projects in the details of a task.

use nook_client::text::one_line;
use nook_core::reach::{RepoChanged, ReposGiven};
use nook_core::status::AgentReport;

use super::section;

/// What the agent of `run` found in the repositories that it was to read, which it started without,
/// and which are not as they were before it, or nothing if it read only its own. `of_run` says
/// which run it is, if there are several.
pub(super) fn repositories(run: &AgentReport, of_run: &str) -> String {
    let mut text = { run.repositories.as_ref() }.map_or_default(|repos| given(repos, of_run));
    let changed = run.repositories_changed.iter().flatten();
    let about = |repo: &RepoChanged| [one_line(&repo.describe(run.run))];
    let changed: Vec<_> = changed.map(about).collect();
    if !changed.is_empty() {
        let title = format!("other projects after the agent{of_run}");
        text += &section(&title, &changed);
    }
    text
}

fn given(repos: &ReposGiven, of_run: &str) -> String {
    let given = { repos.given.iter() }.map(|repo| {
        let what = format!("{}, {}", repo.dir.display(), repo.seen());
        [one_line(&repo.project.label), one_line(&what)]
    });
    let missing = { repos.missing.iter() }.map(|repo| {
        let why = format!("not given: {}", repo.reason);
        [one_line(&repo.project.label), one_line(&why)]
    });
    let rows: Vec<_> = given.chain(missing).collect();
    if rows.is_empty() {
        return String::new();
    }
    section(&format!("other projects for the agent{of_run}"), &rows)
}

#[cfg(test)]
mod tests;
