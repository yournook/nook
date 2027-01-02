//! The terminal of a person: where it is offered, and how they type straight into it.

use nook_app_model::clean::sentence;
use nook_app_model::nook_protocol::open_terminal::{self, TerminalOf};
use nook_app_model::nook_protocol::task::TaskId;
use nook_app_model::talk::Direct;
use nook_app_model::terminal::keys::Modifiers;
use nook_app_model::{ProjectView, Snapshot, TaskKey};

use crate::talk::TalkScreen;

/// The button that opens a terminal, where the daemon has one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalOffer {
    pub name: String,
    /// What to say of it while it is open.
    pub is_open: Option<String>,
}

impl TerminalOffer {
    fn new(is_open: bool) -> Self {
        Self {
            name: open_terminal::open().to_owned(),
            is_open: is_open.then(says_open),
        }
    }

    /// For the clone.
    pub(crate) fn of_project(project: &ProjectView) -> Option<Self> {
        let knows = project.knows_terminals;
        knows.then(|| Self::new(project.has_terminal()))
    }

    pub(crate) fn of_task(snapshot: &Snapshot, key: &TaskKey) -> Option<Self> {
        let task = snapshot.task(key)?;
        let offers = snapshot.offers_terminal(key);
        offers.then(|| Self::new(task.has_terminal))
    }
}

/// As a sentence of its own.
pub(crate) fn says_open() -> String {
    sentence(open_terminal::is_open())
}

/// Where a terminal is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TerminalPlace {
    pub project: String,
    /// Of the task. `None` for the clone.
    pub number: Option<u64>,
}

impl TerminalPlace {
    /// `None` where no terminal is offered.
    pub(crate) fn offered(of: &TerminalOf, snapshot: &Snapshot) -> Option<Self> {
        let project = snapshot.project(&of.project)?;
        let is_offered = match of.task {
            Some(task) => snapshot.offers_terminal(&project.key.task(task)),
            None => project.knows_terminals,
        };
        is_offered.then(|| Self {
            project: of.project.to_string(),
            number: of.task.map(TaskId::get),
        })
    }
}

/// What is pressed together with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
#[expect(clippy::struct_excessive_bools, reason = "as the keys are")]
pub struct Held {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on a keyboard of Apple.
    pub command: bool,
}

/// Straight into the terminal, where the person sees whether it arrived. Each returns whether
/// anything was typed.
#[uniffi::export]
impl TalkScreen {
    /// From the keyboard of the system or an input method.
    pub fn type_text(&self, text: &str) -> bool {
        self.talk.type_in(direct(text)) == Some(true)
    }

    /// `name` is as in `escape`, `backspace`, `up`, `f5`, or `c`.
    pub fn type_key(&self, name: &str, held: Held) -> bool {
        let modifiers = Modifiers {
            control: held.control,
            alt: held.alt,
            shift: held.shift,
            platform: held.command,
        };
        self.talk.type_in(Direct::Key(name, modifiers)) == Some(true)
    }

    pub fn paste(&self, text: &str) -> bool {
        self.talk.type_in(Direct::Paste(text)) == Some(true)
    }
}

/// A keyboard tells these two keys as text, and dictation can have several lines at once.
fn direct(text: &str) -> Direct<'_> {
    match text {
        "\n" => Direct::Key("enter", Modifiers::default()),
        "\t" => Direct::Key("tab", Modifiers::default()),
        _ if text.contains(char::is_control) => Direct::Paste(text),
        _ => Direct::Text(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_keyboard_tells_as_text_can_be_a_key_or_several_lines() {
        for (text, expected) in [
            ("ls", "Text(\"ls\")"),
            ("五", "Text(\"五\")"),
            ("\n", "Key(\"enter\""),
            ("\t", "Key(\"tab\""),
            ("one\ntwo", "Paste("),
            ("\u{3}", "Paste("),
        ] {
            let typed = format!("{:?}", direct(text));
            assert!(typed.starts_with(expected), "{typed}");
        }
    }
}
