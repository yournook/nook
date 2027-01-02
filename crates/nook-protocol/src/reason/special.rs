//! What is special about a signal, for a place that shows its kind and what it is about anyway.

use nook_words::{said_by_daemon, say};

use crate::event::{Signal, SignalKind, Subject};

impl Signal {
    /// In the language of the person, without the path or the name of the gate. For a file that a
    /// rule names, only the words of that rule. `None` if there is nothing more to say.
    #[must_use]
    pub fn special(&self) -> Option<String> {
        let whole = || said_by_daemon(&self.detail).into_owned();
        let said = match (&self.subject, self.kind) {
            (_, SignalKind::NoTestRan) => return None,
            (Some(Subject::File { path, .. }), SignalKind::ProtectedFileChanged) => {
                self.rule(&format!("the protected file {path} changed ("))?
            }
            (Some(Subject::File { path, .. }), SignalKind::HighRisk) => {
                self.rule(&format!("the risk is high because {path} changed ("))?
            }
            (Some(Subject::File { path, line }), _) => {
                let mut said = whole();
                if let Some(line) = line {
                    let here = say!("line {line}", line);
                    said = replaced(&said, &format!("{path}:{line}"), &here);
                }
                replaced(&said, path, say!("this file"))
            }
            (Some(Subject::Check { name }), _) => {
                let (said, name) = (whole(), format!("{name:?}"));
                said.replace(&format!(" {name}"), "").replace(&name, "")
            }
            _ => whole(),
        };
        Some(said).filter(|said| !said.trim().is_empty())
    }

    /// The words of a person in `nook.toml`, or those of nook if the rule is its own. `None` also
    /// if an older nook recorded it in other words.
    fn rule(&self, before: &str) -> Option<String> {
        let rule = self.detail.strip_prefix(before)?.strip_suffix(')')?;
        Some(said_by_daemon(rule).into_owned())
    }
}

/// Only where `what` is not a part of a longer path or word.
fn replaced(text: &str, what: &str, by: &str) -> String {
    let goes_on = |next: Option<char>| {
        next.is_some_and(|it| it.is_ascii_alphanumeric() || matches!(it, '/' | '_' | '-'))
    };
    let mut all = String::new();
    let mut from = 0;
    for (at, _) in text.match_indices(what) {
        let end = at + what.len();
        if goes_on(text[..at].chars().next_back()) || goes_on(text[end..].chars().next()) {
            continue;
        }
        all.push_str(&text[from..at]);
        all.push_str(by);
        from = end;
    }
    all + &text[from..]
}

#[cfg(test)]
mod tests;
