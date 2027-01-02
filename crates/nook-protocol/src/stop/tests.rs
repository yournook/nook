use std::time::UNIX_EPOCH;

use super::{GatesChange, Stop, StoppedBy, WhyChanged};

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

#[test]
fn a_stop_for_the_gates_says_what_is_so_and_names_the_commit() {
    let text = |why| {
        let change = GatesChange {
            branch: "main".to_owned(),
            commit: "c0ffee".to_owned(),
            why,
        };
        let text = change.to_string();
        let begins = "while an agent or a lead worked, ";
        assert!(!text.contains("; "), "it is one sentence: {text}");
        text.strip_prefix(begins).unwrap().to_owned()
    };
    let changed = "the nook.toml in the branch main here changed";
    for (why, says) in [
        (WhyChanged::Own, "GitHub does not have that change"),
        (
            WhyChanged::NoAnswer,
            "GitHub did not say whether it has that change",
        ),
        (
            WhyChanged::NotOnGitHub,
            "nook cannot look for that change on GitHub, because origin is not there",
        ),
    ] {
        assert_eq!(
            text(why),
            format!("{changed} with commit c0ffee, and {says}")
        );
    }
    assert_eq!(
        text(WhyChanged::Older),
        format!("{changed} to that of commit c0ffee, and GitHub has a newer one")
    );
    let commit = "commit c0ffee";
    assert!(text(WhyChanged::CountsAgain).contains(commit));
    let was = || "trunk".to_owned();
    let branch = text(WhyChanged::DefaultBranch { was: was() });
    assert!(branch.contains("from trunk to main") && branch.contains(commit));
    let is = "fork".to_owned();
    let address = text(WhyChanged::Address { was: was(), is });
    assert!(address.contains("the address of origin changed from trunk to fork"));
    assert!(text(WhyChanged::WhomNookAsks).contains("how nook reaches GitHub"));
}
