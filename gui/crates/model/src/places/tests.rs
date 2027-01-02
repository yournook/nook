use std::time::Duration;

use nook_protocol::protocol::ProjectGroup;

use super::*;
use crate::snapshot::{Link, MachineId, ProjectKey, ProjectView};

/// The group `shop` has `b` and `a`, and also a project that is gone.
fn snapshot() -> Snapshot {
    let shop: GroupId = "group-shop".parse().unwrap();
    let project = |name: &str| ProjectView {
        key: ProjectKey {
            machine: MachineId::this_computer(),
            project: name.parse().unwrap(),
        },
        label: name.to_owned(),
        group: ["a", "b"].contains(&name).then(|| shop.clone()),
        live: None,
        knows_terminals: false,
        refused: None,
    };
    Snapshot {
        machine: MachineId::this_computer(),
        name: "mini".to_owned(),
        link: Link::Online,
        projects: ["a", "b", "c"].map(project).to_vec(),
        groups: vec![ProjectGroup {
            id: shop.clone(),
            name: "shop".parse().unwrap(),
            projects: ["gone", "b", "a"].map(|it| it.parse().unwrap()).to_vec(),
        }],
        home: None,
        usage: None,
    }
}

fn project(name: &str) -> Scope {
    Scope::Project(name.parse().unwrap())
}

fn shop() -> Scope {
    Scope::Group("group-shop".parse().unwrap())
}

#[test]
fn a_group_has_its_projects_in_its_own_order_without_those_that_are_gone() {
    let rows = snapshot().places().into_iter();
    let rows: Vec<_> = rows
        .map(|row| (row.number, Scope::from(row.place), row.is_member))
        .collect();
    assert_eq!(
        rows,
        [
            (Some(1), shop(), false),
            (Some(11), project("b"), true),
            (Some(12), project("a"), true),
            (Some(2), project("c"), false),
        ]
    );
}

#[test]
fn a_digit_goes_on_from_a_group_to_its_project_for_a_while() {
    let snapshot = snapshot();
    let start = Instant::now();
    let after = |seconds: &[(char, f32)]| {
        let mut digits = Digits::default();
        let press = |&(digit, at): &(char, f32)| {
            let now = start + Duration::from_secs_f32(at);
            digits
                .press(digit, now, &snapshot)
                .unwrap_or_else(|says| panic!("{says}"))
        };
        seconds.iter().map(press).collect::<Vec<_>>()
    };
    assert_eq!(after(&[('1', 0.), ('2', 1.9)]), [shop(), project("a")]);
    assert_eq!(after(&[('1', 0.), ('2', 2.)]), [shop(), project("c")]);
    // The number of a project is complete.
    assert_eq!(
        after(&[('1', 0.), ('1', 0.1), ('2', 0.2)]),
        [shop(), project("b"), project("c")]
    );
    assert_eq!(
        after(&[('2', 0.), ('2', 0.1)]),
        [project("c"), project("c")]
    );
    assert_eq!(
        after(&[('1', 0.), ('0', 0.1), ('2', 0.2)]),
        [shop(), Scope::All, project("c")]
    );
}

#[test]
fn what_follows_a_number_that_nothing_has_is_no_number_of_its_own() {
    let (snapshot, start) = (snapshot(), Instant::now());
    let mut digits = Digits::default();
    let says = |number: &str| Err(format!("Nothing has the number {number}."));
    let mut press = |digit, seconds| {
        let now = start + Duration::from_secs(seconds);
        digits.press(digit, now, &snapshot)
    };
    assert_eq!(press('1', 0), Ok(shop()));
    assert_eq!(press('3', 0), says("13"));
    assert_eq!(press('2', 1), says("132"));
    assert_eq!(press('2', 2), Ok(project("c")));
}

#[test]
fn something_else_in_between_begins_a_new_number() {
    let (snapshot, now) = (snapshot(), Instant::now());
    let mut digits = Digits::default();
    assert_eq!(digits.press('1', now, &snapshot), Ok(shop()));
    digits.forget();
    assert_eq!(digits.press('2', now, &snapshot), Ok(project("c")));
}
