use std::fs;

use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::project::group::{self, GroupKey};
use crate::project::{ProjectName, register, unregister};

const BOTH: LeadMay = LeadMay {
    issues: FromIssues::Add,
    small_things: true,
};

fn may(nook: &NookDir, key: &LeadKey) -> LeadMay {
    Registry::load(nook).unwrap().lead_may(key)
}

#[test]
fn a_lead_may_do_only_what_a_person_has_set_for_it_and_nothing_after_its_project_was_removed() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().join(".nook"));
    let repo = TestRepo::init(home.path().join("app"));
    register(&nook, repo.path(), Some("app".parse().unwrap())).unwrap();
    let app: ProjectName = Registry::load(&nook).unwrap().in_order_added()[0]
        .name
        .clone();
    let (made, _) = group::add(&nook, "shop".parse().unwrap(), std::slice::from_ref(&app)).unwrap();
    let (project, group) = (
        LeadKey::Project(app.clone()),
        LeadKey::Group(made.id.clone()),
    );
    assert!(may(&nook, &project).is_nothing() && may(&nook, &group).is_nothing());
    let text = || fs::read_to_string(nook.projects_file()).unwrap();
    assert!(!text().contains("lead_may"), "{}", text());

    let suggests = LeadMay {
        issues: FromIssues::Suggest,
        ..LeadMay::default()
    };
    assert_eq!(set(&nook, &project, suggests).unwrap(), LeadMay::default());
    assert_eq!(set(&nook, &project, BOTH).unwrap(), suggests);
    // One lead gets nothing from the other.
    assert!(may(&nook, &group).is_nothing());
    set(&nook, &group, suggests).unwrap();
    group::rename(
        &nook,
        &GroupKey::Id(made.id.clone()),
        "Shop".parse().unwrap(),
    )
    .unwrap();
    assert_eq!((may(&nook, &project), may(&nook, &group)), (BOTH, suggests));

    unregister(&nook, &app).unwrap();
    assert!(may(&nook, &project).is_nothing() && may(&nook, &group).is_nothing());
    set(&nook, &project, BOTH).unwrap_err();
    set(&nook, &group, BOTH).unwrap_err();
    register(&nook, repo.path(), None).unwrap();
    assert!(may(&nook, &project).is_nothing());
}
