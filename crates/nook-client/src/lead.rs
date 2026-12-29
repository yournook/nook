//! Talking with the lead of a project or a group, reading what was said, and the words that the
//! clients share about it.

use nook_core::protocol::{LeadChange, LeadDid, LeadKey, Request};
use nook_core::terminal::TerminalSize;

use crate::clock::Now;
use crate::task_text::TextReader;
use crate::text::one_line;
use crate::{Connection, SessionWriter, Subscription};

/// The paths of a change in which Claude Code can have kept an answer of the person. The first one is
/// the directory if the repository has none.
const ANSWERS: [&str; 2] = [".claude/", ".claude/settings.local.json"];

/// What a person reads about a `change` that `lead` made and Nook took away: each a line. `machine` is
/// that of the daemon, if it is another one.
#[must_use]
pub fn change(lead: &LeadKey, change: &LeadChange, machine: Option<&str>) -> Vec<String> {
    let mut paths = change.paths.clone();
    if change.more_paths > 0 {
        paths.push(format!("{} more", change.more_paths));
    }
    // The lead of a project has one copy, and nothing beside it.
    let (changed, all) = match (lead, &change.label) {
        (LeadKey::Project(_), _) => ("changed".to_owned(), "in the copy".to_owned()),
        (LeadKey::Group(_), Some(label)) => (
            format!("changed in {label}"),
            format!("in the copy of {label}"),
        ),
        (LeadKey::Group(_), None) => (
            "wrote beside the copies".to_owned(),
            "beside the copies".to_owned(),
        ),
    };
    let what = match &change.not_compared {
        None => format!(
            "Nook took away what the lead {changed}: {}",
            paths.join(", ")
        ),
        Some(why) => format!(
            "Nook took away all that was {all}, because nobody can tell what the lead changed: {why}"
        ),
    };
    let machine = machine.map_or_else(String::new, |machine| format!(" on {machine}"));
    let kept = change.files.display();
    let hidden = if change.repositories.is_empty() {
        String::new()
    } else {
        let repositories = change.repositories.join(", ");
        format!(", and Git does not see {repositories} there")
    };
    let mut lines = vec![one_line(&format!(
        "{what}; it is kept in {kept}{machine}{hidden}"
    ))];
    if { change.paths.iter() }.any(|path| ANSWERS.contains(&path.as_str())) {
        let answers = "Claude Code keeps answers of yours in .claude/settings.local.json, such as one \
                       about a server of .mcp.json. So that change can be yours, and Claude Code asks \
                       again.";
        lines.push(answers.to_owned());
    }
    lines.extend(change.problems.iter().map(|it| one_line(it)));
    if change.more_problems > 0 {
        let more = change.more_problems;
        lines.push(format!("There are {more} more problems of this kind."));
    }
    lines
}

/// What a person reads about something that a lead `did` without being asked: when, what, and why.
#[must_use]
pub fn did(did: &LeadDid, now: Now<'_>) -> String {
    let time = now.clock(did.at).unwrap_or_else(|| "--:--".to_owned());
    format!("{time}  {}", one_line(&did.text))
}

impl Connection {
    /// Attaches to the terminal of `lead`, which gets `size`. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon is the first message
    /// of the session.
    pub fn attach_lead(
        self,
        lead: LeadKey,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AttachLead { lead, size })
    }

    /// Reads what was on the screen in the `conversation` with `lead`, or in the last one. The same
    /// holds for the connection as with [`Connection::read_text`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the daemon answers with, for
    /// example that there is no such conversation.
    pub fn read_lead_log(
        &mut self,
        lead: LeadKey,
        conversation: Option<u32>,
    ) -> anyhow::Result<TextReader<'_>> {
        let request = Request::ReadLeadLog { lead, conversation };
        self.read_pieces(&request, Box::new(|| true))
    }
}
