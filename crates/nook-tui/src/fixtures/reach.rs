//! Tasks that the lead of a group made, which read the other projects of the group.

use nook_core::config::OnFail;
use nook_core::event::{RefChange, SignalKind, Subject};
use nook_core::reach::{Reach, Reached, RepoChanged, RepoGiven, RepoMissing, ReposGiven};

use super::*;
use crate::app::App;
use crate::reader::Results;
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

/// A task whose agent could read `api` and `web`, of which neither is as it was: files and a branch
/// changed in the first, and a setting in the second. With its results.
pub(crate) fn with_changed_repositories() -> (Task, Results) {
    let change = |name: &str| RefChange {
        name: name.to_owned(),
        old: Some("ba5e".to_owned()),
        new: Some("c0ffee".to_owned()),
    };
    let api = RepoChanged {
        project: reached("api"),
        dir: "/code/api".into(),
        refs: vec![change("refs/heads/main")],
        files: ["docs/login.md", "src/authentication/session.rs"]
            .map(str::to_owned)
            .to_vec(),
        more_files: 0,
        not_compared: None,
    };
    let why = "Git could start a program that a changed setting names";
    let web = RepoChanged {
        project: reached("web"),
        dir: "/code/web".into(),
        refs: vec![change("config filter.lfs.clean")],
        files: Vec::new(),
        more_files: 0,
        not_compared: Some(why.to_owned()),
    };
    let signals = [&api, &web].map(|repo| {
        let subject = Some(Subject::Repository(repo.in_short(1)));
        signal(
            SignalKind::OtherRepositoryChanged,
            subject,
            &repo.describe(1),
        )
    });
    let details: Vec<_> = signals.iter().map(|signal| &*signal.detail).collect();
    let reason = format!("every check passed, but {}", details.join(", "));
    let mut overview = task(11, TaskState::NeedsReview, &reason, 60);
    overview.prompt = Some("Use the new logger in the mailer".to_owned());
    overview.reach = Some(reach(&["app", "api", "web"]));
    let mut results = checked(results(&overview), "test", 0, OnFail::Fail);
    results.details.agent_runs[0].repositories_changed = Some(vec![api, web]);
    results.details.signals = signals.to_vec();
    (overview, results)
}

/// The details of a task that reads two projects, of one whose agent started without a third, and of
/// one for which two changed, with the question about that, and a conversation with such an agent,
/// by the name of the picture.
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
    let changed = |keys| {
        let (overview, results) = with_changed_repositories();
        let mut app = app(scheme, vec![overview]);
        app.settle_details();
        render(&mut app, size.0, size.1);
        open(&mut app, results, &text_like_the_design);
        press_keys(&mut app, keys);
        app
    };
    vec![
        ("reach-changed", changed("")),
        ("reach-approve", changed("a")),
        ("reach", shown(&["app", "api"], None)),
        (
            "reach-missing",
            shown(&["app", "api", "web"], Some(without_web())),
        ),
        ("reach-talk", talk),
    ]
}
