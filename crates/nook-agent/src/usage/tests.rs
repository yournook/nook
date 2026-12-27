use std::time::{Duration, UNIX_EPOCH};

use serde_json::json;

use super::{Limit, LimitKind};

#[test]
fn a_limit_is_over_from_its_time_on_and_reads_back_as_it_was_written() {
    let at = UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
    let limit = |resets_at| Limit {
        kind: LimitKind::Week,
        name: "week".to_owned(),
        percent: 5,
        resets_at,
        is_active: true,
        is_near: false,
    };
    assert!(limit(Some(at)).is_over(at));
    assert!(!limit(Some(at)).is_over(at.checked_sub(Duration::from_millis(1)).unwrap()));
    assert!(!limit(None).is_over(at));

    for (time, millis) in [
        (Some(at), json!(1_700_000_000_123_u64)),
        (None, json!(null)),
    ] {
        let written = serde_json::to_value(limit(time)).unwrap();
        assert_eq!(written["resets_at_ms"], millis);
        let read: Limit = serde_json::from_value(written).unwrap();
        assert_eq!(read, limit(time));
    }
}
