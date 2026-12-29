use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::lead::event::ByLead;
use crate::paths::NookDir;
use crate::project::{group, rename, unregister};

/// The projects `app`, `api`, and `web`, the first two of which are in the group "shop".
struct Fixture {
    nook: NookDir,
    shop: LeadKey,
    _home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        for project in ["app", "api", "web"] {
            let repo = TestRepo::init(home.path().join(project));
            home.register_project(project, repo.path());
        }
        let projects = ["app", "api"].map(name);
        let (group, _) = group::add(&nook, "shop".parse().unwrap(), &projects).unwrap();
        Self {
            nook,
            shop: LeadKey::Group(group.id),
            _home: home,
        }
    }

    fn registry(&self) -> Registry {
        Registry::load(&self.nook).unwrap()
    }
}

fn name(project: &str) -> ProjectName {
    project.parse().unwrap()
}

fn labels(projects: &[Reached]) -> Vec<&str> {
    projects.iter().map(|it| it.label.as_str()).collect()
}

#[test]
fn the_kind_is_part_of_the_key_everywhere() {
    let project = LeadKey::Project(name("shop"));
    let group = LeadKey::Group(name("shop").into());
    assert_ne!(project, group);
    for (lead, shown, command, json) in [
        (
            &project,
            "project shop",
            "nook lead",
            r#"{"project":"shop"}"#,
        ),
        (
            &group,
            "group shop",
            "nook lead --group shop",
            r#"{"group":"shop"}"#,
        ),
    ] {
        assert_eq!(lead.to_string(), shown);
        assert_eq!(lead.command(), command);
        assert_eq!(serde_json::to_string(lead).unwrap(), json);
        assert_eq!(serde_json::from_str::<LeadKey>(json).unwrap(), *lead);
    }
    assert!(group.is_group() && !project.is_group());
}

/// It is in the event of the task, where only the key tells whose lead it was.
#[test]
fn a_task_says_which_kind_of_lead_made_it() {
    let by = |lead: LeadKey| ByLead {
        lead,
        label: "Shop".to_owned(),
        conversation: 2,
        call: "call-1".to_owned(),
        by_itself: false,
        reason: None,
        reasons: [].into(),
    };
    for (lead, kind) in [
        (LeadKey::Project(name("shop")), "project"),
        (LeadKey::Group(name("shop").into()), "group"),
    ] {
        let json = serde_json::to_value(by(lead.clone())).unwrap();
        assert_eq!(json[kind], "shop");
        assert_eq!(serde_json::from_value::<ByLead>(json).unwrap(), by(lead));
    }
}

#[test]
fn a_lead_reads_its_project_or_all_of_its_group() {
    let it = Fixture::new();
    let owner = LeadKey::Project(name("app")).owner(&it.registry()).unwrap();
    assert_eq!((&*owner.label, &owner.group), ("app", &None));
    assert_eq!(labels(&owner.projects), ["app"]);

    let owner = it.shop.owner(&it.registry()).unwrap();
    assert_eq!(owner.label, "shop");
    assert_eq!(owner.group, Some("shop".parse().unwrap()));
    assert_eq!(labels(&owner.projects), ["api", "app"]);
    assert!(owner.has(&name("api")) && !owner.has(&name("web")));
}

#[test]
fn a_new_name_changes_what_people_read_and_not_the_lead() {
    let it = Fixture::new();
    let key = group::GroupKey::Name("shop".to_owned());
    group::rename(&it.nook, &key, "Store".parse().unwrap()).unwrap();
    rename(&it.nook, &name("app"), "My app".parse().unwrap()).unwrap();
    let owner = it.shop.owner(&it.registry()).unwrap();
    assert_eq!(owner.label, "Store");
    assert_eq!(labels(&owner.projects), ["api", "My app"]);
}

#[test]
fn a_project_or_a_group_that_is_gone_has_no_lead() {
    let it = Fixture::new();
    for project in ["app", "api"] {
        unregister(&it.nook, &name(project)).unwrap();
    }
    let error = it.shop.owner(&it.registry()).unwrap_err().to_string();
    assert_eq!(error, "there is no such group anymore");
    let error = LeadKey::Project(name("app")).owner(&it.registry());
    assert!(matches!(error, Err(Error::ProjectNotFound { .. })));
}

#[test]
fn only_a_task_of_a_group_with_several_projects_reads_the_others() {
    let it = Fixture::new();
    let registry = it.registry();
    let reach = it.shop.reach(&registry, &name("api")).unwrap().unwrap();
    assert_eq!(reach.group, Some("shop".parse().unwrap()));
    assert_eq!(labels(&reach.projects), ["api", "app"]);
    let of_project = LeadKey::Project(name("app"));
    assert_eq!(of_project.reach(&registry, &name("app")).unwrap(), None);

    unregister(&it.nook, &name("app")).unwrap();
    let registry = it.registry();
    assert_eq!(it.shop.reach(&registry, &name("api")).unwrap(), None);
}

#[test]
fn a_lead_makes_no_task_in_a_project_that_it_does_not_read() {
    let it = Fixture::new();
    let registry = it.registry();
    let error = it.shop.reach(&registry, &name("web")).unwrap_err();
    let expected = "no task was made, because the project web is not in the group shop anymore";
    assert_eq!(error.to_string(), expected);
    let gone = LeadKey::Group(name("other").into());
    let error = gone.reach(&registry, &name("web")).unwrap_err();
    let expected = "no task was made: there is no such group anymore";
    assert_eq!(error.to_string(), expected);
}
