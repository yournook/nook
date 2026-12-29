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
        Fault::BaseConflict { base: name() },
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
