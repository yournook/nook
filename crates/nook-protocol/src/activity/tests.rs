use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::Activity;

fn at(millis: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(1) + Duration::from_millis(millis)
}

#[test]
fn it_is_quiet_one_minute_after_its_last_sign_and_never_if_it_has_given_none() {
    let activity = |last_output, last_operation| Activity {
        last_output,
        last_operation,
        waits_for_user: false,
    };
    let (long_ago, last) = (Some(at(0)), Some(at(60_000)));
    for activity in [
        activity(last, None),
        activity(None, last),
        activity(long_ago, last),
        activity(last, long_ago),
    ] {
        assert_eq!(activity.quiet_for(at(59_999)), None);
        assert_eq!(activity.quiet_for(at(119_999)), None);
        let quiet = Some(Duration::from_secs(60));
        assert_eq!(activity.quiet_for(at(120_000)), quiet);
    }
    assert_eq!(activity(None, None).quiet_for(at(600_000)), None);
}

#[test]
fn it_is_the_same_after_it_was_sent() {
    for (last_output, last_operation, text) in [
        (
            Some(at(5)),
            Some(at(6)),
            r#"{"last_output_ms":3600005,"last_operation_ms":3600006,"waits_for_user":true}"#,
        ),
        (
            None,
            None,
            r#"{"last_output_ms":null,"last_operation_ms":null,"waits_for_user":true}"#,
        ),
    ] {
        let activity = Activity {
            last_output,
            last_operation,
            waits_for_user: true,
        };
        assert_eq!(serde_json::to_string(&activity).unwrap(), text);
        assert_eq!(serde_json::from_str::<Activity>(text).unwrap(), activity);
    }
}
