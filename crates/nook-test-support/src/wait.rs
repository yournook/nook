use std::fmt::Debug;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Polls `condition` until it returns `Ok`, and returns that value.
///
/// The condition is called once immediately and then about every 10 ms. Use it
/// instead of a fixed sleep to wait for a state.
///
/// # Panics
///
/// Panics if the condition has not held after `timeout`. The message contains
/// the last `Err` the condition returned.
#[track_caller]
pub fn wait_until<T, E: Debug>(
    timeout: Duration,
    mut condition: impl FnMut() -> Result<T, E>,
) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        match condition() {
            Ok(value) => return value,
            Err(last) => {
                assert!(
                    Instant::now() < deadline,
                    "condition not met within {timeout:?}; last observed: {last:?}"
                );
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}
