use std::time::Duration;

use super::RetryRule;

#[test]
fn each_retry_waits_twice_as_long_as_the_one_before() {
    let rule = RetryRule {
        wait: Duration::from_secs(90),
        ..RetryRule::default()
    };
    let waits = [0, 1, 2, 3].map(|had| rule.wait_after(had).as_secs());
    assert_eq!(waits, [90, 180, 360, 720]);
    assert!(rule.wait_after(u32::MAX) >= rule.wait_after(31));
}
