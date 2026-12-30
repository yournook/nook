//! The task changed a file that only people should change.

use nook_protocol::event::{FileChange, Signal, SignalKind, Subject};

use super::Facts;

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
mod tests;
