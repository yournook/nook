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
