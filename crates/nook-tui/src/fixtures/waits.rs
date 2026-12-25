//! The notice that the daemon has not answered yet.

use std::time::Duration;

use super::*;
use crate::app::{App, Update};
use crate::theme::Scheme;

pub(crate) fn waits_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let mut app = managing(scheme);
    render(&mut app, size.0, size.1);
    app.waits = Some(Duration::from_millis(12_900));
    vec![("waits", app)]
}

#[test]
fn a_daemon_that_does_not_answer_is_told_on_the_board() {
    crate::golden::golden_screens(&crate::golden::ALL, waits_screens);
}

#[test]
fn the_notice_goes_with_the_answer_and_a_lost_connection_matters_more() {
    let [(_, mut app)] = <[_; 1]>::try_from(waits_screens(Scheme::Plain, (80, 24)))
        .unwrap_or_else(|_| panic!("there is one screen"));
    let notice = "Waiting for the daemon to answer, for 12 s now.";
    let screen = text(&render(&mut app, 80, 24));
    assert!(screen.contains(notice), "{screen}");

    app.waits = None;
    let screen = text(&render(&mut app, 80, 24));
    assert!(!screen.contains("Waiting for the daemon"), "{screen}");

    app.waits = Some(Duration::from_secs(12));
    app.daemon(1, Update::Lost("the daemon is gone".to_owned()));
    let screen = text(&render(&mut app, 80, 24));
    assert!(screen.contains("Connection lost"), "{screen}");
    assert!(!screen.contains(notice), "{screen}");
}
