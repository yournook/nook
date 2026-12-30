//! A test or a group of tests was focused, so that the others do not run.
//!
//! The others are as they were, so comparing them shows nothing, and there can be very many.
//! So each focus is one signal, whether or not a test is seen in it. One that was there
//! before, also with another name, is none. In a file that is new it is one, because nothing
//! here tells which file it came from.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;
use super::event::quoted;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals = Vec::new();
    for file in facts.other_files {
        let (Ok(before), Ok(after)) = (&file.before, &file.after) else {
            continue;
        };
        for new in &after.focused {
            let mut before = before.focused.iter();
            if before.any(|old| old.name == new.name || old.code == new.code) {
                continue;
            }
            let (path, line) = (&file.path, new.line);
            let name = quoted(&new.name);
            signals.push(Signal {
                kind: SignalKind::TestFocused,
                subject: Some(Subject::File {
                    path: path.clone(),
                    line: Some(line),
                }),
                // A card has room only for the first words.
                detail: format!(
                    "only focused tests run, because {name} at {path}:{line} is focused"
                ),
            });
        }
    }
    signals
}

#[cfg(test)]
mod tests;
