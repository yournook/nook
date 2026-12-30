//! The examples of the messages about groups of projects.

use crate::project::Project;
use crate::protocol::samples::Samples;
use crate::protocol::{
    ArrangedProject, ChangedGroup, GroupKey, ListedProject, ProjectGroup, Request, Response,
    ToGroup,
};

#[must_use]
pub fn sample_group() -> ProjectGroup {
    ProjectGroup {
        id: "group-k3x9".parse().unwrap(),
        name: "Shop".parse().unwrap(),
        projects: vec!["app-k3x9".parse().unwrap(), "api-m2p7".parse().unwrap()],
    }
}

#[must_use]
pub fn all() -> Samples {
    let project = || "app-k3x9".parse().unwrap();
    let name = || "Shop".parse().unwrap();
    let by_id = || GroupKey::Id(sample_group().id);
    let by_name = || GroupKey::Name("shop".to_owned());
    let places = [
        Some(ToGroup::Existing(by_id())),
        Some(ToGroup::Existing(by_name())),
        Some(ToGroup::New(name())),
        Some(ToGroup::None),
        None,
    ];
    let arranged = places.map(|group| Request::ArrangeProject {
        project: project(),
        name: group.is_none().then(|| "App".parse().unwrap()),
        group,
    });
    let others = [
        Request::AddGroup {
            name: name(),
            projects: sample_group().projects,
        },
        Request::RenameGroup {
            group: by_id(),
            name: name(),
        },
        Request::RemoveGroup { group: by_name() },
        Request::WatchProjects,
        Request::RefreshProjects,
    ];
    let listed = ListedProject {
        project: Project {
            name: project(),
            display_name: "App".parse().unwrap(),
            git_dir: "/home/me/app/.git".into(),
        },
        label: "App".to_owned(),
    };
    Samples {
        requests: arranged.into_iter().chain(others).collect(),
        responses: vec![
            Response::ProjectArranged(ArrangedProject {
                listed: listed.clone(),
                group: Some(name()),
                removed_group: None,
            }),
            Response::ProjectArranged(ArrangedProject {
                listed,
                group: None,
                removed_group: Some(name()),
            }),
            Response::GroupChanged(ChangedGroup {
                group: sample_group(),
                old_name: Some("store".parse().unwrap()),
                removed_groups: vec!["old".parse().unwrap()],
            }),
        ],
        ..Samples::default()
    }
}
