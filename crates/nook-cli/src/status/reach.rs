//! The repositories of other projects in the details of a task.

use nook_client::text::one_line;
use nook_core::reach::ReposGiven;

use super::section;

/// What the agent of a run found in the repositories that it was to read, and which it started
/// without, or nothing if it read only its own. `of_run` says which run it is, if there are
/// several.
pub(super) fn repositories(repos: Option<&ReposGiven>, of_run: &str) -> String {
    let Some(repos) = repos else {
        return String::new();
    };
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
