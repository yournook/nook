use nook_protocol::lead::LeadOf;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::ProjectGroup;

use crate::snapshot::{Link, MachineId, ProjectKey, ProjectView, Snapshot};

pub(crate) fn name(name: &str) -> ProjectName {
    name.parse().unwrap()
}

fn project(called: &str, label: &str) -> ProjectView {
    let machine = MachineId::this_computer();
    ProjectView {
        key: ProjectKey {
            machine,
            project: name(called),
        },
        label: label.to_owned(),
        group: None,
        live: None,
        knows_terminals: false,
        refused: None,
    }
}

pub(crate) fn snapshot() -> Snapshot {
    Snapshot {
        machine: MachineId::this_computer(),
        name: "Here".to_owned(),
        link: Link::Online,
        projects: vec![project("app", "The app"), project("api", "API")],
        groups: vec![ProjectGroup {
            id: "g1".parse().unwrap(),
            name: "Shop".parse().unwrap(),
            projects: vec![name("app"), name("api")],
        }],
        home: None,
        usage: None,
    }
}

fn group() -> LeadOf {
    LeadOf::Group("g1".parse().unwrap())
}

#[test]
fn a_lead_is_called_as_the_person_calls_its_project_or_its_group() {
    let snapshot = snapshot();
    let called = |of| snapshot.name_of_lead(&of);
    assert_eq!(called(group()).unwrap(), "Shop");
    assert_eq!(called(LeadOf::Project(name("app"))).unwrap(), "The app");
    assert_eq!(called(LeadOf::Project(name("web"))), None);
}

#[test]
fn a_lead_whose_group_or_project_is_gone_says_why_it_ended() {
    let mut snapshot = snapshot();
    assert_eq!(snapshot.lead_is_gone(&group(), "Shop"), None);

    snapshot.groups.clear();
    assert_eq!(
        snapshot.lead_is_gone(&group(), "Shop").unwrap(),
        "The group Shop was removed, or its last project left it. The conversation with its lead \
         has ended with it."
    );
    let web = LeadOf::Project(name("web"));
    assert_eq!(
        snapshot.lead_is_gone(&web, "Web").unwrap(),
        "The project Web is no longer in nook. The conversation with its lead has ended with it."
    );

    snapshot.link = Link::NotRunning;
    assert_eq!(snapshot.lead_is_gone(&group(), "Shop"), None);
}

#[test]
fn a_lead_names_the_projects_that_it_was_started_with_once_its_group_has_others() {
    let mut snapshot = snapshot();
    let both = [name("app"), name("api")];
    assert_eq!(snapshot.lead_is_behind(&group(), &both), None);

    snapshot.groups[0].projects.pop();
    snapshot.projects.pop();
    assert_eq!(
        snapshot.lead_is_behind(&group(), &both).unwrap(),
        "The lead was started with The app, api. The group has changed since, and that counts \
         from the next start of the lead."
    );
    let app = LeadOf::Project(name("app"));
    assert_eq!(snapshot.lead_is_behind(&app, &[]), None);
}
