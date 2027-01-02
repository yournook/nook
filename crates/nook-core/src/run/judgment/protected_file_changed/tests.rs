use nook_protocol::event::{DiffSummary, FileChange};

use super::super::Facts;
use super::super::tests::facts;
use super::detect;
use crate::records::config::{ConfigFile, Protect};

fn rule(paths: &[&str], reason: &str) -> Protect {
    Protect {
        paths: paths.iter().map(|path| path.parse().unwrap()).collect(),
        added: true,
        reason: reason.to_owned(),
        file: ConfigFile::Project,
    }
}

#[test]
fn a_new_file_has_the_reasons_of_the_rules_that_do_not_ignore_it() {
    let file = |path: &str, is_new| FileChange {
        path: path.to_owned(),
        is_new,
        added: Some(1),
        deleted: Some(0),
    };
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: vec![
            file("nook.toml", true),
            file("specs/changed", false),
            file("specs/new", true),
            file("tests/changed", false),
            file("tests/new", true),
        ],
        skips_ci: Some(false),
    };
    let found = facts(&changes, |facts| {
        let mut config = facts.config.clone();
        let ignoring = Protect {
            added: false,
            ..rule(&["**"], "all")
        };
        config.config.protect = vec![ignoring, rule(&["specs/**"], "specs")];
        let config = &config;
        detect(&Facts { config, ..*facts })
    });
    let details: Vec<_> = found.iter().map(|signal| signal.detail.as_str()).collect();
    assert_eq!(
        details,
        [
            "the protected file nook.toml changed (it sets how nook runs and checks tasks)",
            "the protected file specs/changed changed (all; specs)",
            "the protected file specs/new changed (specs)",
            "the protected file tests/changed changed (all)",
        ]
    );
    // The screens show only the rest beside the path.
    assert_eq!(found[1].special().as_deref(), Some("all; specs"));
}

#[test]
fn each_protected_file_has_one_signal_with_the_reason_of_every_rule() {
    let file = |path: &str| FileChange {
        path: path.to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(0),
    };
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: [
            ".gitattributes",
            "docs/a.md",
            "docs/b.md",
            "nook.toml",
            "sub/.gitattributes",
            "sub/nook.toml",
        ]
        .map(file)
        .to_vec(),
        skips_ci: Some(false),
    };
    let found = facts(&changes, |facts| {
        let mut config = facts.config.clone();
        config.config.protect = vec![
            rule(&["docs/a.md", "docs/*"], "specs"),
            rule(&["**/a.md"], "first"),
            rule(&["docs"], "specs"),
        ];
        let config = &config;
        detect(&Facts { config, ..*facts })
    });
    let details: Vec<_> = found.iter().map(|signal| signal.detail.as_str()).collect();
    assert_eq!(
        details,
        [
            "the protected file .gitattributes changed (it sets how Git converts files when \
             it commits them)",
            "the protected file docs/a.md changed (specs; first)",
            "the protected file docs/b.md changed (specs)",
            "the protected file nook.toml changed (it sets how nook runs and checks tasks)",
            "the protected file sub/.gitattributes changed (it sets how Git converts files \
             when it commits them)",
        ]
    );
}
