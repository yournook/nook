use std::fs;

use nook_test_support::TempHome;

use super::{Mark, TOLD_BY};

/// What counts as added if the record was `before` at the mark and is `after` now, in
/// another file with the same name.
fn added(before: &str, after: &str, limit: u64) -> Option<String> {
    let home = TempHome::new();
    let [record, new] = ["record.jsonl", "new"].map(|name| home.path().join(name));
    fs::write(&record, before).unwrap();
    let mark = Mark::at_end_of(&record).unwrap();
    fs::write(&new, after).unwrap();
    fs::rename(&new, &record).unwrap();
    let added = mark.added_to(&record, limit).unwrap();
    added.map(|added| String::from_utf8(added).unwrap())
}

#[test]
fn only_what_comes_after_the_mark_was_added() {
    // The mark keeps only the end of a long one.
    let long = "x".repeat(usize::try_from(TOLD_BY).unwrap()) + "old\n";
    for before in ["", "old\n", "cut off", &long] {
        let is = |more: &str, limit| added(before, &format!("{before}{more}"), limit);
        assert_eq!(is("", 100).as_deref(), Some(""));
        assert_eq!(is("new\n", 100).as_deref(), Some("new\n"));
        assert_eq!(is("new\n", 3).as_deref(), Some("ew\n"));
    }
}

#[test]
fn nothing_counts_as_added_to_a_record_that_lost_what_it_had() {
    for after in ["", "one\n", "one\ntw", "one\ntoo\nnew\n", "two\none\ntwo\n"] {
        assert_eq!(added("one\ntwo\n", after, 100), None, "{after:?}");
    }
}

#[test]
fn nothing_counts_as_added_to_another_record() {
    let home = TempHome::new();
    let [record, copy] = ["record.jsonl", "copy.jsonl"].map(|name| home.path().join(name));
    fs::write(&record, "old\n").unwrap();
    fs::write(&copy, "old\nnew\n").unwrap();
    let mark = Mark::at_end_of(&record).unwrap();
    assert_eq!(mark.added_to(&copy, 100).unwrap(), None);
}

#[test]
fn the_whole_record_of_a_new_conversation_was_added() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    assert!(Mark::default().added_to(&record, 100).is_err());
    fs::write(&record, "new\n").unwrap();
    let added = Mark::default().added_to(&record, 100).unwrap();
    assert_eq!(added.as_deref(), Some(&b"new\n"[..]));
}

#[test]
fn a_directory_is_no_record() {
    let home = TempHome::new();
    assert!(Mark::at_end_of(home.path()).is_err());
    let added = Mark::default().added_to(home.path(), 100).unwrap();
    assert_eq!(added, None);
}
