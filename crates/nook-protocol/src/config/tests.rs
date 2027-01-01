use std::time::Duration;

#[test]
fn durations_need_a_positive_count_and_a_known_unit() {
    assert_eq!(crate::limit::parse("90s"), Ok(Duration::from_secs(90)));
    assert_eq!(crate::limit::parse("60m"), Ok(Duration::from_secs(3600)));
    assert_eq!(crate::limit::parse("2h"), Ok(Duration::from_secs(7200)));
    for bad in [
        "",
        "m",
        "10",
        "0s",
        "-5m",
        "1.5h",
        "10d",
        "1 m",
        "+3m",
        "10µ",
        "5分",
        "99999999999999999999h",
    ] {
        assert!(
            crate::limit::parse(bad).is_err(),
            "{bad:?} should be rejected"
        );
    }
}
