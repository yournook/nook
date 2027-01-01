use std::time::Duration;

use super::{parse, show, suggested};

#[test]
fn a_limit_is_shown_in_the_largest_unit_that_fits_and_reads_back() {
    for (secs, text) in [
        (1, "1s"),
        (59, "59s"),
        (60, "1m"),
        (61, "61s"),
        (2700, "45m"),
        (3599, "3599s"),
        (3600, "1h"),
        (5400, "90m"),
        (7200, "2h"),
        (604_800, "168h"),
    ] {
        let limit = Duration::from_secs(secs);
        assert_eq!(show(limit), text);
        assert_eq!(parse(text), Ok(limit));
    }
    assert_eq!(show(Duration::from_millis(1500)), "1500ms");
    assert_eq!(show(Duration::ZERO), "0ms");
}

#[test]
fn the_suggestion_is_twice_the_limit_up_to_a_week() {
    let hours = Duration::from_hours;
    assert_eq!(suggested(Duration::from_mins(45)), Duration::from_mins(90));
    assert_eq!(suggested(hours(84)), hours(168));
    assert_eq!(suggested(hours(85)), hours(168));
    assert_eq!(suggested(hours(168)), hours(168));
}
