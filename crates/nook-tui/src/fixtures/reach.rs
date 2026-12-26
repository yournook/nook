//! Tasks that the agent of a group made, which read the other projects of the group.

use nook_core::reach::{Reach, Reached, RepoGiven, RepoMissing, ReposGiven};

use super::*;
use crate::app::App;
use crate::theme::Scheme;

fn reached(label: &str) -> Reached {
    Reached {
        name: label.parse().unwrap(),
        label: label.to_owned(),
    }
}

/// The projects `labels` of the group "shop".
pub(crate) fn reach(labels: &[&str]) -> Reach {
    Reach {
        group: Some("shop".parse().unwrap()),
        projects: labels.iter().map(|label| reached(label)).collect(),
    }
}

/// What an agent got that was to read `api` and `web`, and got only the first.
pub(crate) fn without_web() -> ReposGiven {
    ReposGiven {
        given: vec![RepoGiven {
            project: reached("api"),
            dir: "/code/api".into(),
            commit: Some("c0de".to_owned()),
            branch: Some("main".to_owned()),
            is_changed: false,
        }],
        missing: vec![RepoMissing {
            project: reached("web"),
            reason: "it was removed from Nook".to_owned(),
        }],
    }
}

/// The details of a task that reads two projects, of one whose agent started without a third,
/// and a conversation with such an agent, by the name of the picture.
pub(crate) fn reach_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let shown = |labels: &[&str], repositories: Option<ReposGiven>| {
        let mut overview = task(11, TaskState::Passed, "every check passed", 60);
        overview.prompt = Some("Use the new logger in the mailer".to_owned());
        overview.reach = Some(reach(labels));
        let mut app = app(scheme, vec![overview.clone()]);
        app.settle_details();
        render(&mut app, size.0, size.1);
        let mut results = results(&overview);
        results.details.agent_runs[0].repositories = repositories;
        open(&mut app, results, &text_like_the_design);
        app
    };
    let mut talk = talking_like_the_design(scheme, size);
    let mut talks = talk.spaces.shown().live.task(TaskId::new(18).unwrap());
    let mut talks = talks.take().unwrap().clone();
    talks.reach = Some(reach(&["app", "api", "web"]));
    let mut found = like_the_design().1;
    found.details.task = talks.clone().into();
    found.details.agent_runs.last_mut().unwrap().repositories = Some(without_web());
    put(&mut talk, talks);
    give_results(&mut talk, found);
    vec![
        ("reach", shown(&["app", "api"], None)),
        (
            "reach-missing",
            shown(&["app", "api", "web"], Some(without_web())),
        ),
        ("reach-talk", talk),
    ]
}
