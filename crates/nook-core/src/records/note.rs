//! What an agent that nobody talks to tells the user.
//!
//! Its last message is the end of what it prints. Some agents print nothing else, and
//! others print all that they do, so only the last [`MESSAGE_LIMIT`] bytes count.
//!
//! In that message the agent can leave a note: something that a person has to deal with.
//! It stands between a line that starts with [`OPENING`] and a line that ends with
//! [`CLOSING`]. [`FORM`] tells the agent so, after its prompt. A note is one of the
//! signals ([`crate::run::judgment`]), so it keeps a task from being Passed until a person has
//! read it, and can do nothing else.
//!
//! An agent that gets the form wrong still has something to say. What is doubtful
//! therefore counts as a note that is not complete, and never as none.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::Path;

use nook_agent::Kind;
use nook_protocol::event::AgentNote;
use nook_protocol::text::{last_bytes, plain};

pub use nook_protocol::note::*;

pub mod event;

/// The most bytes of the end of the output that count as the last message.
const MESSAGE_LIMIT: usize = 16 * 1024;

/// In how many bytes of the end of the output a message in JSON is looked for. It is found only
/// if its whole line is in there, and a character can take several bytes.
const JSON_LIMIT: usize = 1 << 20;

/// The most bytes of a note that are recorded.
const NOTE_LIMIT: usize = 4 * 1024;

const OPENING: &str = "<nook-note>";
const CLOSING: &str = "</nook-note>";

/// The text for an agent that nobody talks to: its whole `prompt`, and then [`FORM`].
pub(crate) fn with_form(prompt: &str) -> String {
    format!("{prompt}\n\n{FORM}")
}

/// The last message in the log `stdout`, or `None` if the agent printed nothing.
pub(crate) fn last_message(stdout: &Path) -> io::Result<Option<LastMessage>> {
    let (printed, starts_later) = end_of(stdout, MESSAGE_LIMIT)?;
    let (text, is_cut) = last_bytes(&printed, MESSAGE_LIMIT);
    let text = text.trim_end().trim_start_matches('\n');
    Ok((!text.is_empty()).then(|| LastMessage {
        text: text.to_owned(),
        is_cut: is_cut || starts_later,
    }))
}

/// The note in the last message in the log `stdout` of an agent of this `kind` that got `prompt`.
/// If the agent printed its prompt, only what comes after that is searched. No line of a message
/// begins a line of the log if the agent prints JSON, so its adapter then has to find it.
pub(crate) fn read(
    stdout: &Path,
    prompt: &str,
    kind: Option<Kind>,
) -> io::Result<Option<AgentNote>> {
    if let Some(note) = read_text(stdout, prompt)? {
        return Ok(Some(note));
    }
    let Some(kind) = kind else {
        return Ok(None);
    };
    let (printed, _) = read_end(stdout, JSON_LIMIT)?;
    let message = kind.last_message(&printed);
    Ok(message.and_then(|message| find_in(&message)))
}

/// The note in the whole `message` of an agent, of which only as much counts as of any other.
fn find_in(message: &str) -> Option<AgentNote> {
    find(last_bytes(&clean(message), MESSAGE_LIMIT).0)
}

/// The same for a log in which the message is as the agent wrote it.
fn read_text(stdout: &Path, prompt: &str) -> io::Result<Option<AgentNote>> {
    let prompt = clean(prompt);
    let prompt = prompt.trim();
    let (printed, _) = end_of(stdout, MESSAGE_LIMIT + prompt.len())?;
    let after_prompt = match printed.rfind(prompt) {
        Some(start) if !prompt.is_empty() => &printed[start + prompt.len()..],
        _ => &*printed,
    };
    Ok(find(last_bytes(after_prompt, MESSAGE_LIMIT).0))
}

/// The note in `message`, from its first line that opens one to the last that closes one,
/// so that a form inside the form and a second note are part of it.
fn find(message: &str) -> Option<AgentNote> {
    let lines: Vec<&str> = message.lines().map(str::trim_end).collect();
    let opening = lines
        .iter()
        .position(|line| line.trim_start().starts_with(OPENING));
    let closing = lines.iter().rposition(|line| line.ends_with(CLOSING));
    let (note, is_complete) = match (opening, closing) {
        (Some(opening), Some(closing)) if opening <= closing => (&lines[opening..=closing], true),
        (Some(opening), _) => (&lines[opening..], false),
        // A line with both only mentions the form.
        (None, Some(closing)) if !lines[closing].contains(OPENING) => (&lines[..=closing], false),
        (None, _) => return None,
    };
    let note = note.join("\n");
    let note = note.trim();
    let note = note.strip_prefix(OPENING).unwrap_or(note);
    let note = note.strip_suffix(CLOSING).unwrap_or(note).trim();
    let mut end = note.len().min(NOTE_LIMIT);
    while !note.is_char_boundary(end) {
        end -= 1;
    }
    (!note.is_empty()).then(|| AgentNote {
        text: note[..end].trim_end().to_owned(),
        is_cut: end < note.len(),
        is_complete,
    })
}

/// At least the last `limit` bytes of the file at `path` as clean text, and whether the
/// file has more before them.
pub(crate) fn end_of(path: &Path, limit: usize) -> io::Result<(String, bool)> {
    let (bytes, is_cut) = read_end(path, limit)?;
    // The rest of a character whose beginning was cut off.
    let rest = bytes.iter().take(3).take_while(|byte| *byte & 0xc0 == 0x80);
    let from = if is_cut { rest.count() } else { 0 };
    Ok((clean(&String::from_utf8_lossy(&bytes[from..])), is_cut))
}

/// The last `limit` bytes of the file at `path`, and whether it has more before them.
pub(crate) fn read_end(path: &Path, limit: usize) -> io::Result<(Vec<u8>, bool)> {
    let mut file = File::open(path)?;
    let limit = u64::try_from(limit).unwrap_or(u64::MAX);
    let start = file.metadata()?.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok((bytes, start > 0))
}

/// `text` without escape sequences, and without control characters other than line breaks.
fn clean(text: &str) -> String {
    plain(text).replace('\t', "    ")
}

#[cfg(test)]
mod tests;
