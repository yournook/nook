//! The parts of what an agent is told about a task that has stopped.
//!
//! It gets all of them as one argument of its program. What the user asked for was accepted
//! because it fits in there, so it is always whole. What Nook says about the task shares the rest:
//! a reason can name many files, and other people write the comments on a pull request.

use std::fmt::Write as _;

/// How many bytes all parts have together. The rest of an argument is for what follows them and for
/// what the settings of the agent put around it.
const LIMIT: usize = 124 * 1024;

/// The heading of how the gates ended that did not pass.
pub(crate) const GATES: &str = "Gates that did not pass";

/// The heading of the reason with which the user rejected the task.
pub(crate) const REJECTED: &str = "Why the user rejected it";

/// Whether `text`, which Nook wrote, has a part with this `heading`.
pub(crate) fn has_part(text: &str, heading: &str) -> bool {
    text.contains(&format!("\n## {heading}\n"))
}

/// What a part ends with that has no room.
const CUT: &str = "\n\nThere is no room here for the rest of this part.";

struct Part {
    heading: &'static str,
    body: String,
    /// Whether the user asked for this.
    is_asked: bool,
}

/// The parts, in order.
#[derive(Default)]
pub(crate) struct Parts(Vec<Part>);

impl Parts {
    /// Adds what the user asked for.
    pub(crate) fn ask(&mut self, heading: &'static str, body: impl Into<String>) {
        self.add(heading, body.into(), true);
    }

    /// Adds what Nook knows about the task.
    pub(crate) fn tell(&mut self, heading: &'static str, body: impl Into<String>) {
        self.add(heading, body.into(), false);
    }

    fn add(&mut self, heading: &'static str, mut body: String, is_asked: bool) {
        body.truncate(body.trim_end().len());
        self.0.push(Part {
            heading,
            body,
            is_asked,
        });
    }

    /// The text with all parts between its `beginning` and its `end`.
    pub(crate) fn between(self, beginning: &str, end: &str) -> String {
        let mut told = Vec::new();
        let mut there = beginning.len() + end.len();
        for part in &self.0 {
            there += "\n## \n\n\n".len() + part.heading.len();
            if part.is_asked {
                there += part.body.len();
            } else {
                told.push(part.body.len());
            }
        }
        let most = share_of(told, LIMIT.saturating_sub(there));

        let mut text = beginning.to_owned();
        for Part {
            heading,
            mut body,
            is_asked,
        } in self.0
        {
            if !is_asked {
                body = shortened(body, most);
            }
            let _ = write!(text, "\n## {heading}\n\n{body}\n");
        }
        text + end
    }
}

/// How many bytes each part can have at most if all of them, which have these `sizes`, share `room`.
/// What the short ones do not need is for the long ones.
fn share_of(mut sizes: Vec<usize>, mut room: usize) -> usize {
    sizes.sort_unstable();
    for (at, size) in sizes.iter().enumerate() {
        let share = room / (sizes.len() - at);
        if *size > share {
            return share;
        }
        room -= size;
    }
    usize::MAX
}

/// `body`, or its beginning if it has more than `room` bytes.
fn shortened(mut body: String, room: usize) -> String {
    if body.len() > room {
        body.truncate(body.floor_char_boundary(room.saturating_sub(CUT.len())));
        body += CUT;
    }
    body
}

#[cfg(test)]
mod tests;
