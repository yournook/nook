use nook_core::reach::{Reached, RepoChanged, RepoGiven, RepoMissing, ReposGiven};
use nook_core::status::AgentReport;
use serde_json::json;

use super::repositories;

fn reached(label: &str) -> Reached {
    Reached {
        name: "api-k3x9".parse().unwrap(),
        label: label.to_owned(),
    }
}

/// The second run of a task.
fn run(repos: Option<&ReposGiven>, changed: Option<&[RepoChanged]>) -> AgentReport {
    serde_json::from_value(json!({
        "run": 2,
        "agent": "claude",
        "has_account": false,
        "repositories": repos,
        "repositories_changed": changed,
        "resumed": false,
        "added": { "args": [], "variables": [], "sandbox": null },
        "fix": [],
        "operations": { "source": "no_kind", "refused": 0, "last_refused": [], "log": null },
    }))
    .unwrap()
}

#[test]
fn each_repository_has_its_commit_or_why_the_agent_started_without_it() {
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
    let given = "\nother projects for the agent of run 2\n  \
                 api\\u{1b}[2J  /src/a\\u{1b}pi, at commit c0ffee on the branch main, with changes \
                 that are not committed\n  \
                 web           not given: /src/\\u{1b}web cannot be read\n";
    for changed in [None, Some(&[][..])] {
        let run = run(Some(&repos), changed);
        assert_eq!(repositories(&run, " of run 2"), given);
    }
    for nothing in [None, Some(&ReposGiven::default())] {
        assert_eq!(repositories(&run(nothing, None), ""), "");
    }

    let changed = |files: &[&str], why: Option<&str>| RepoChanged {
        project: reached("api"),
        dir: "/src/api".into(),
        refs: Vec::new(),
        files: files.iter().map(|&file| file.to_owned()).collect(),
        more_files: 0,
        not_compared: why.map(str::to_owned),
    };
    let both = [changed(&["a\u{1b}b"], None), changed(&[], Some("no\u{1b}"))];
    assert_eq!(
        repositories(&run(Some(&repos), Some(&both)), " of run 2"),
        format!(
            "{given}\nother projects after the agent of run 2\n  \
             the clone of api in /src/api is not as it was before the agent of run 2 \
             (a\\u{{1b}}b); Nook does not know whether that was the agent or somebody else, and \
             undid nothing\n  \
             Nook could not find out whether the clone of api in /src/api is as it was before the \
             agent of run 2: no\\u{{1b}}\n"
        )
    );
}
