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
        | Fault::Conflict { .. }
        | Fault::ChangesRequested { .. }
        | Fault::Closed => 0,
        Fault::GateNotPassed { .. } => 1,
        Fault::CheckFailed { .. } => 2,
        Fault::CheckCutOff { .. } => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::{FAULTS, NAMES, limit, listed, named, of_files, that_fit};
    use crate::fix::{Fault, LONGEST_FIX};
    use crate::prompt::LONGEST_TEXT;
    use crate::retry::opening::TEXT_LIMIT;

    #[test]
    fn nook_has_room_for_its_own_words_however_much_the_user_asked_for() {
        let edge = TEXT_LIMIT - FAULTS;
        let limits = [0, edge, edge + 1].map(limit);
        assert_eq!(limits, [TEXT_LIMIT, TEXT_LIMIT, TEXT_LIMIT + 1]);
        assert_eq!([0, edge].map(of_files), [TEXT_LIMIT / 8, FAULTS / 8]);
        // The most that can be there, with a branch of 255 bytes: 16 earlier headings and the last
        // one do not count as text.
        let beginning = 400 + 255;
        let most = LONGEST_TEXT + beginning + 17 * 48;
        assert!(limit(most) <= LONGEST_FIX);
    }

    #[test]
    fn a_list_has_what_fits_and_the_number_of_the_others() {
        let items = ["a", "bb", "c"].map(str::to_owned);
        let more = |count| format!("{count} more, for which there is no room here");
        assert_eq!(listed(&items, 13), items);
        assert_eq!(listed(&items, 12), ["a", "bb", &more(1)]);
        // Not a later one that is shorter.
        assert_eq!(listed(&items, 8), ["a", &more(2)]);
        assert_eq!(listed(&items, 3), [more(3)]);
        assert_eq!(listed(&[], 0), [""; 0]);
    }

    #[test]
    fn what_matters_most_is_told_in_full_and_a_smaller_one_can_still_fit() {
        let name = || "a".to_owned();
        let cut_off = Fault::CheckCutOff {
            name: name(),
            times: 1,
        };
        let failed = Fault::CheckFailed { name: name() };
        let gate = Fault::GateNotPassed { name: name() };
        let people = [
            Fault::EarlierConflict { tasks: name() },
            Fault::Conflict { base: name() },
            Fault::ChangesRequested { by: vec![name()] },
            Fault::Closed,
        ];
        for first in &people {
            let parts = [(&cut_off, 900), (&failed, 900), (&gate, 900), (first, 900)];
            assert_eq!(that_fit(&parts, 3600), [true; 4]);
            assert_eq!(that_fit(&parts, 3599), [false, false, true, true]);
            assert_eq!(that_fit(&parts, NAMES + 900), [false, false, false, true]);
        }
        let parts = [(&cut_off, 2000), (&failed, 100), (&gate, 100), (&gate, 90)];
        let fits = |room| that_fit(&parts, NAMES + room);
        assert_eq!(fits(100), [false, false, true, false]);
        assert_eq!(fits(165), [false, false, true, false]);
        assert_eq!(fits(190), [false, false, true, true]);
        assert_eq!(that_fit(&parts, 0), [false; 4]);
        let parts = [(&cut_off, 90), (&failed, 2000), (&gate, 100)];
        assert_eq!(that_fit(&parts, NAMES + 190), [true, false, true]);
    }

    #[test]
    fn the_names_of_any_number_of_faults_have_their_room() {
        let one = named(&["CI failed: lint".to_owned()]);
        assert!(one.ends_with("\n\n- CI failed: lint\n"), "{one}");
        for length in [1, 40, 700] {
            let many = named(&vec!["x".repeat(length); 5000]);
            assert!(many.len() <= NAMES, "{}", many.len());
            assert!(many.contains(" more, for which"), "{many}");
        }
    }
}
