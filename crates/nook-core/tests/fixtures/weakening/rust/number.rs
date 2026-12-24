//! Tests of functions for numbers, with proptest.

use numbers::{add, to_text};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// The sum stops at the largest number.
    #[test]
    fn adding_works_in_both_directions(a in any::<u32>(), b in any::<u32>()) {
        prop_assert_eq!(add(a, b), add(b, a));
        prop_assert!(add(a, b) >= a);
    }

    /// The text has no separators.
    #[test]
    fn a_number_survives_as_text(a in 0..1_000_000u32) {
        prop_assert_eq!(to_text(a).parse::<u32>().unwrap(), a);
    }
}
