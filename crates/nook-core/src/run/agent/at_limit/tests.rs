use std::time::{Duration, UNIX_EPOCH};

use nook_agent::ReachedLimit;

use super::stays;
use crate::records::task::event::samples::sample_limit;

#[test]
fn an_agent_has_nothing_to_do_once_two_looks_in_a_row_find_the_same_limit() {
    let limit = sample_limit();
    let later = ReachedLimit {
        ends_at: Some(UNIX_EPOCH + Duration::from_hours(500_000)),
        ..limit
    };
    for (looks, expected) in [
        // It works, or its record cannot be read.
        (vec![None, None, None], None),
        (vec![Some(limit)], None),
        (vec![Some(limit), Some(limit)], Some(limit)),
        // It went on after the first look.
        (vec![Some(limit), None, Some(limit)], None),
        (
            vec![Some(limit), None, Some(limit), Some(limit)],
            Some(limit),
        ),
        (vec![Some(limit), Some(later)], None),
        (vec![Some(limit), Some(later), Some(later)], Some(later)),
    ] {
        let mut last = None;
        let found: Vec<_> = looks.iter().map(|look| stays(&mut last, *look)).collect();
        let (end, before) = found.split_last().unwrap();
        assert_eq!(*end, expected, "{looks:?}");
        assert!(before.iter().all(Option::is_none), "{looks:?}: {found:?}");
    }
}
