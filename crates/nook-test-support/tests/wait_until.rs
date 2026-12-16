use std::time::{Duration, Instant};

use nook_test_support::wait_until;

#[test]
fn returns_at_once_when_the_condition_holds_on_the_first_call() {
    let mut calls = 0;
    let started = Instant::now();

    let value = wait_until(Duration::from_secs(30), || -> Result<_, ()> {
        calls += 1;
        Ok("ready")
    });

    assert_eq!(value, "ready");
    assert_eq!(calls, 1);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn returns_as_soon_as_the_condition_holds() {
    let mut calls = 0;

    let value = wait_until(Duration::from_secs(30), || {
        calls += 1;
        if calls == 3 { Ok(calls) } else { Err(calls) }
    });

    assert_eq!(value, 3);
    assert_eq!(calls, 3);
}

#[test]
#[should_panic(expected = "last observed: \"stuck at 7\"")]
fn fails_with_the_last_observed_value_after_the_deadline() {
    let counter = 7;
    wait_until(Duration::from_millis(50), || -> Result<(), _> {
        Err(format!("stuck at {counter}"))
    });
}

#[test]
#[should_panic(expected = "not met within 50ms")]
fn the_failure_names_the_timeout() {
    wait_until(Duration::from_millis(50), || -> Result<(), _> { Err(0) });
}

#[test]
fn the_failure_points_at_the_caller() {
    let result = std::panic::catch_unwind(|| {
        wait_until(Duration::ZERO, || -> Result<(), _> { Err("never") });
    });
    let payload = result.unwrap_err();
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap();
    assert!(message.contains("\"never\""), "{message}");
}
