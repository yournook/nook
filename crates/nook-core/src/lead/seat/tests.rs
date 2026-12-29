use std::future::{pending, ready};

use nook_agent::Said;

use super::super::fixture::{ENDS, Played};
use super::*;
use crate::project::ProjectName;

/// The leads of the projects `one` and `two`, whose programs have these secrets.
fn two_leads() -> (Leads, [Played; 2]) {
    let leads = Leads::default();
    let played = ["one", "two"].map(|name| {
        let played = Played::new(name);
        let seat = leads.seat(&project(name));
        seat.set_program(Some(Arc::clone(&played.program)));
        played
    });
    (leads, played)
}

fn project(name: &str) -> LeadKey {
    LeadKey::Project(name.parse().unwrap())
}

/// It can leave again while somebody ends the conversation because of the first time.
#[test]
fn a_project_that_leaves_after_the_look_is_not_forgotten() {
    let [app, api] = ["app", "api"].map(|name| name.parse::<ProjectName>().unwrap());
    let seat = Seat::default();
    seat.lost([app.clone()]);
    let seen = seat.gone();
    seat.lost([api.clone(), app.clone()]);
    seat.forget_gone(&seen);
    assert_eq!(seat.gone(), [api, app]);
}

/// A project and a group can have the same name.
#[test]
fn a_project_and_a_group_never_share_a_seat() {
    let (leads, [one, _two]) = two_leads();
    let group = LeadKey::Group("one".parse::<ProjectName>().unwrap().into());
    assert!(leads.seat(&group).program().is_none());
    let program = leads.seat(&project("one")).program().unwrap();
    assert!(Arc::ptr_eq(&program, &one.program));
    let known = [project("one"), project("two"), group];
    assert_eq!(leads.known(), known.into());
}

#[test]
fn a_program_is_found_by_its_secret_until_it_is_over() {
    let (leads, [one, _two]) = two_leads();
    let of = |secret| Some(leads.with_secret(secret)?.0);
    assert_eq!(of("one"), Some(project("one")));
    assert_eq!(of("two"), Some(project("two")));
    assert_eq!(of("three"), None);
    assert_eq!(of(""), None);
    let (_, seat, program) = leads.with_secret("one").unwrap();
    assert!(Arc::ptr_eq(&program, &one.program));
    seat.set_program(None);
    assert_eq!(of("one"), None);
}

#[test]
fn the_leads_that_work_are_counted() {
    let (leads, [one, two]) = two_leads();
    assert_eq!(leads.working(), 2);
    one.hears(ENDS).unwrap();
    assert_eq!(leads.working(), 1);
    two.rests();
    assert_eq!(leads.working(), 0);
}

#[tokio::test]
async fn they_close_only_while_all_of_them_wait_and_nobody_is_at_work_for_one() {
    let (leads, [one, two]) = two_leads();
    one.hears(ENDS).unwrap();
    two.hears(Said::Prompted).unwrap();
    assert!(!leads.close_unless_busy("Why."));
    assert!(!one.program.is_ending(), "the other one works");

    two.hears(ENDS).unwrap();
    let starts = leads.seat(&project("three")).alone().await;
    assert!(!leads.close_unless_busy("Why."));
    assert!(!one.program.is_ending() && !two.program.is_ending());
    leads.run(ready(())).expect("they are not closed");

    drop(starts);
    assert!(leads.close_unless_busy("Why."));
    for it in [one, two] {
        assert_eq!(it.program.close().as_deref(), Some("Why."));
    }
    let error = leads.run(ready(())).unwrap_err().to_string();
    assert_eq!(error, Error::daemon_stopping().to_string());
}

#[tokio::test]
async fn a_close_hands_out_what_still_runs() {
    let leads = Leads::default();
    leads.run(pending()).unwrap();
    leads.run(ready(())).unwrap();
    assert_eq!(leads.close().len(), 2);
    assert!(leads.run(ready(())).is_err());
    assert_eq!(leads.close().len(), 0);
}

#[test]
fn a_program_goes_on_for_ten_minutes_without_a_client() {
    assert_eq!(Leads::default().idle_limit(), Duration::from_mins(10));
}
