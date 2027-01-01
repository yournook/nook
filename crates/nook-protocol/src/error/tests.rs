use std::error::Error as _;
use std::io;

use super::{Error, describe};

#[test]
fn a_source_is_not_in_the_message_but_in_the_chain() {
    let error = Error::failed(
        "could not lock /n/daemon.lock",
        io::Error::other("the disk is full"),
    );
    assert_eq!(error.to_string(), "could not lock /n/daemon.lock");
    let source = error.source().unwrap();
    assert!(source.is::<io::Error>(), "{source:?}");
    assert!(source.source().is_none());

    let nested = Error::failed(
        "nook/1 was pushed, but no pull request was opened; try again to open it",
        error,
    );
    assert_eq!(
        describe(&nested),
        "nook/1 was pushed, but no pull request was opened; try again to open it: \
         could not lock /n/daemon.lock: the disk is full"
    );
}

/// Nook tries such a push again by itself.
#[test]
fn what_failed_because_of_no_answer_has_none_either() {
    let failed = |source: Error| Error::failed("nook/1 was pushed, but nothing was opened", source);
    let no_answer = Error::NoAnswer {
        what: "GitHub does not answer".to_owned(),
        detail: "connection refused".to_owned(),
    };
    assert!(failed(no_answer).is_no_answer());
    assert!(!failed(Error::other("it was refused")).is_no_answer());
}
