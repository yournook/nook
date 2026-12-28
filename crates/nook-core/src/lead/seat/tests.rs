use std::future::{pending, ready};

use nook_agent::Said;

use super::super::fixture::{ENDS, Played};
use super::*;

/// The leads of the projects `one` and `two`, whose programs have these secrets.
fn two_leads() -> (Leads, [Played; 2]) {
    let leads = Leads::default();
    let played = ["one", "two"].map(|name| {
        let played = Played::new(name);
        let seat = leads.seat(&name.parse().unwrap());
        seat.set_program(Some(Arc::clone(&played.program)));
        played
    });
    (leads, played)
}

#[test]
fn a_program_is_found_by_its_secret_until_it_is_over() {
    let (leads, [one, _two]) = two_leads();
    let of = |secret| Some(leads.with_secret(secret)?.0.to_string());
    assert_eq!(of("one").as_deref(), Some("one"));
    assert_eq!(of("two").as_deref(), Some("two"));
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
    let starts = leads.seat(&"three".parse().unwrap()).alone().await;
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
