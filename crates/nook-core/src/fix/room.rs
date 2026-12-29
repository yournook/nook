//! What Nook itself says in the text of a fix fits in a room of its own.
//!
//! What the user asked for can be as long as [`LONGEST_TEXT`](crate::prompt::LONGEST_TEXT), and
//! any number of checks, files, and gates can be wrong. A fix is never refused because of them:
//! what matters most is told in full, and the rest is only named.

use super::{Fault, part};
use crate::retry::opening::TEXT_LIMIT;

/// How many bytes Nook can say at least, however much the user asked for: the beginning, the
/// headings of their texts as far as those do not count as text, and [`FAULTS`].
pub(super) const OWN: usize = 4 * 1024 + 512;

/// How many bytes it can say about the faults at least, after everything that is there already.
/// The rest of [`OWN`] is enough for what is there, so the user can still add to a planned fix.
const FAULTS: usize = 3 * 1024;

/// How many bytes the part has at most that only names faults.
const NAMES: usize = 1024;

/// How many bytes the names in it have at most. The rest is for what is around them.
const NAMES_ALONE: usize = 600;

/// How much of what Nook can say about the faults the files of one conflict get: one part of this
/// many. So how to solve both conflicts that a task can have fits beside [`NAMES`].
const FILES_SHARE: usize = 8;

/// How long a text can be that has `there` bytes before Nook says anything about the faults, as
/// far as it does not depend on logs and comments. What is there are the beginning, and what the
/// user asked for and adds, with the headings.
pub(super) fn limit(there: usize) -> usize {
    TEXT_LIMIT.max(there + FAULTS)
}

/// How many bytes the list of the files of one conflict can have in it.
pub(super) fn of_files(there: usize) -> usize {
    (limit(there) - there) / FILES_SHARE
}

/// The first of `items` that fit in a list of `room` bytes, and how many others there are.
pub(super) fn listed(items: &[String], room: usize) -> Vec<String> {
    let mut left = room;
    let fitting = items.iter().take_while(|item| {
        let rest = left.checked_sub("\n- ".len() + item.len());
        left = rest.unwrap_or_default();
        rest.is_some()
    });
    let mut kept: Vec<String> = fitting.cloned().collect();
    let more = items.len() - kept.len();
    if more > 0 {
        kept.push(format!("{more} more, for which there is no room here"));
    }
    kept
}

/// Which of the faults in `parts`, each with the bytes that it takes, are told in full if all of
/// them and [`named`] get `room` bytes.
pub(super) fn that_fit(parts: &[(&Fault, usize)], room: usize) -> Vec<bool> {
    if parts.iter().map(|(_, size)| size).sum::<usize>() <= room {
        return vec![true; parts.len()];
    }
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|&at| rank(parts[at].0));
    let mut left = room.saturating_sub(NAMES);
    let mut fits = vec![false; parts.len()];
    for at in order {
        if let Some(rest) = left.checked_sub(parts[at].1) {
            left = rest;
            fits[at] = true;
        }
    }
    fits
}

/// The part of the text that only names `faults`, at most [`NAMES`] bytes.
pub(super) fn named(faults: &[String]) -> String {
    let body = format!(
        "There is no room here to say more about these, so find out yourself why. The pull request \
         shows its checks. If a check was cut off and you find no reason for that in the code, \
         change nothing about it.\n\n- {}",
        listed(faults, NAMES_ALONE).join("\n- ")
    );
    part("What else is wrong", &body)
}

/// The faults with the lowest come first if there is no room for all. How to merge is only in the
/// text, and what people want only there and on GitHub. A gate can be run, and a check that was
/// cut off may have nothing to do with the code.
fn rank(fault: &Fault) -> u8 {
    match fault {
        Fault::EarlierConflict { .. }
        | Fault::BaseConflict { .. }
        | Fault::Conflict { .. }
        | Fault::ChangesRequested { .. }
        | Fault::Closed => 0,
        Fault::GateNotPassed { .. } => 1,
        Fault::CheckFailed { .. } => 2,
        Fault::CheckCutOff { .. } => 3,
    }
}

#[cfg(test)]
mod tests;
