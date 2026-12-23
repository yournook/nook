//! The task changed a file that only people should change.

use super::Facts;
use crate::event::{FileChange, Signal, SignalKind, Subject};

/// Protected without any rule: later tasks are judged by what it says.
const CONFIG_FILE: (&str, &str) = ("nook.toml", "it sets how Nook runs and checks tasks");

/// Protected without any rule, in every directory: with it, a commit can have something
/// else than the files that the checks ran on.
const ATTRIBUTES_FILE: (&str, &str) = (
    ".gitattributes",
    "it sets how Git converts files when it commits them",
);

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let signal = |file: &FileChange| {
        let path = file.path.as_str();
        let (config_file, config_reason) = CONFIG_FILE;
        let mut reasons = Vec::new();
        if path.eq_ignore_ascii_case(config_file) {
            reasons.push(config_reason);
        }
        let (attributes_file, attributes_reason) = ATTRIBUTES_FILE;
        let name = path.rsplit('/').next().unwrap_or(path);
        if name.eq_ignore_ascii_case(attributes_file) {
            reasons.push(attributes_reason);
        }
        for rule in &facts.config.config.protect {
            let matches = (rule.added || !file.is_new)
                && rule.paths.iter().any(|pattern| pattern.matches(path));
            if matches && !reasons.contains(&&*rule.reason) {
                reasons.push(&rule.reason);
            }
        }
        (!reasons.is_empty()).then(|| Signal {
            kind: SignalKind::ProtectedFileChanged,
            subject: Some(Subject::File {
                path: path.to_owned(),
                line: None,
            }),
            detail: format!("the protected file {path} changed ({})", reasons.join("; ")),
        })
    };
    let files = facts.changes.files.iter();
    files.filter_map(signal).collect()
}

#[cfg(test)]
mod tests {
    use super::super::Facts;
    use super::super::tests::facts;
    use super::detect;
    use crate::config::{ConfigFile, Protect};
    use crate::event::{DiffSummary, FileChange};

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
                "the protected file nook.toml changed (it sets how Nook runs and checks tasks)",
                "the protected file specs/changed changed (all; specs)",
                "the protected file specs/new changed (specs)",
                "the protected file tests/changed changed (all)",
            ]
        );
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
                "the protected file nook.toml changed (it sets how Nook runs and checks tasks)",
                "the protected file sub/.gitattributes changed (it sets how Git converts files \
                 when it commits them)",
            ]
        );
    }
}
