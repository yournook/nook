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
mod tests {
    use nook_core::reach::{Reached, RepoGiven, RepoMissing, ReposGiven};

    use super::repositories;

    #[test]
    fn each_repository_has_its_commit_or_why_the_agent_started_without_it() {
        let reached = |label: &str| Reached {
            name: "api-k3x9".parse().unwrap(),
            label: label.to_owned(),
        };
        let repos = ReposGiven {
            given: vec![RepoGiven {
                project: reached("api\u{1b}[2J"),
                dir: "/src/a\u{1b}pi".into(),
                commit: Some("c0ffee".to_owned()),
                branch: Some("main".to_owned()),
                is_changed: true,
            }],
            missing: vec![RepoMissing {
                project: reached("web"),
                reason: "/src/\u{1b}web cannot be read".to_owned(),
            }],
        };
        assert_eq!(
            repositories(Some(&repos), " of run 2"),
            "\nother projects for the agent of run 2\n  \
             api\\u{1b}[2J  /src/a\\u{1b}pi, at commit c0ffee on the branch main, with changes \
             that are not committed\n  \
             web           not given: /src/\\u{1b}web cannot be read\n"
        );
        for nothing in [None, Some(&ReposGiven::default())] {
            assert_eq!(repositories(nothing, ""), "");
        }
    }
}
