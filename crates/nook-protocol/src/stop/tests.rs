use std::time::UNIX_EPOCH;

use super::{Difference, GatesChange, Stop, StoppedBy, WhyChanged};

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

/// A person agrees to what they have read.
#[test]
fn a_stop_for_the_gates_names_each_difference_with_what_was_before() {
    let names = || ["core.sshcommand", "http.proxy"].map(str::to_owned).into();
    let changed = GatesChange::Changed(vec![
        Difference::Address {
            was: "ours".to_owned(),
            is: "fork".to_owned(),
        },
        Difference::Settings(names()),
        Difference::DefaultBranch {
            was: "trunk".to_owned(),
            is: "main".to_owned(),
        },
        nook_toml(WhyChanged::Own),
    ]);
    let text = changed.to_string();
    let sentences: Vec<_> = text.split("; ").collect();
    assert_eq!(
        sentences,
        [
            "what decides the gates of the next task changed while an agent or a lead worked",
            "the address of origin changed from ours to fork",
            "the Git settings of the repository that decide how nook reaches GitHub changed: \
             core.sshcommand, http.proxy",
            "the default branch here changed from trunk to main",
            "the nook.toml of commit c0ffee in the branch main here counts instead of that of \
             commit bead, and GitHub does not have that change",
        ]
    );

    let unknown = |settings| GatesChange::UnknownBefore {
        branch: "main".to_owned(),
        commit: "c0ffee".to_owned(),
        address: "ours".to_owned(),
        settings,
    };
    let text = unknown(names()).to_string();
    for says in [
        "nook could not read what decided the gates",
        "commit c0ffee in the branch main counts now",
        "the address of origin is ours",
        "how nook reaches GitHub: core.sshcommand, http.proxy",
    ] {
        assert!(text.contains(says), "{text}");
    }
    assert!(!unknown(Vec::new()).to_string().contains("settings"));
}

fn nook_toml(why: WhyChanged) -> Difference {
    Difference::NookToml {
        branch: "main".to_owned(),
        was: "bead".to_owned(),
        is: "c0ffee".to_owned(),
        why,
    }
}

#[test]
fn a_stop_for_the_gates_says_what_github_has() {
    for (why, says) in [
        (WhyChanged::Own, "GitHub does not have that change"),
        (WhyChanged::Older, "GitHub has a newer one"),
        (WhyChanged::NoAnswer, "GitHub did not say whether it has"),
        (WhyChanged::NotOnGitHub, "because origin is not there"),
        (WhyChanged::CountsAgain, "the branch here did not move"),
        (WhyChanged::OwnIsGone, "bead, which GitHub does not have"),
        (WhyChanged::AsOnGitHub, "as on GitHub"),
    ] {
        let text = nook_toml(why).to_string();
        assert!(text.contains(says), "{text}");
        assert!(text.contains("c0ffee") && text.contains("bead"), "{text}");
    }
}
