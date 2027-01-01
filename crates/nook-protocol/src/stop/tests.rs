use std::time::UNIX_EPOCH;

use super::{Stop, StoppedBy};

#[test]
fn a_stop_says_who_did_it_and_why() {
    let text = |by, reason: Option<&str>| {
        let reason = reason.map(str::to_owned);
        let at = UNIX_EPOCH;
        Stop { by, reason, at }.to_string()
    };
    assert_eq!(text(StoppedBy::User, None), "the project is stopped");
    assert_eq!(
        text(StoppedBy::User, Some("the disk is full")),
        "the project is stopped: the disk is full"
    );
    assert_eq!(
        text(StoppedBy::Nook, Some("a hook changed")),
        "nook stopped the project: a hook changed"
    );
}
