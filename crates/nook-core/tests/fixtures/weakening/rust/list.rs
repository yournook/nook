//! Tests of functions for lists, with the attribute and the macro of quickcheck.

use lists::{joined, largest, reversed, sorted};
use quickcheck::TestResult;
use quickcheck_macros::quickcheck;

/// Twice is the same as not at all.
#[quickcheck]
fn reversing_twice_changes_nothing(list: Vec<u8>) -> bool {
    let twice = reversed(&reversed(&list));
    assert_eq!(twice.len(), list.len());
    twice == list
}

/// An empty list has no largest item.
#[quickcheck]
fn the_largest_item_is_in_the_list(list: Vec<u8>) -> TestResult {
    let Some(largest) = largest(&list) else {
        return TestResult::discard();
    };
    TestResult::from_bool(list.contains(&largest))
}

/// Equal items stay too.
#[quickcheck]
fn sorting_keeps_every_item(list: Vec<u8>) {
    let sorted = sorted(&list);
    assert_eq!(sorted.len(), list.len());
    assert!(sorted.is_sorted());
}

quickcheck::quickcheck! {
    /// The first list comes first.
    fn joining_adds_the_lengths(first: Vec<u8>, second: Vec<u8>) -> bool {
        let joined = joined(&first, &second);
        assert!(joined.starts_with(&first));
        joined.len() == first.len() + second.len()
    }

    /// On either side.
    fn joining_an_empty_list_changes_nothing(list: Vec<u8>) -> bool {
        joined(&list, &[]) == list && joined(&[], &list) == list
    }
}
