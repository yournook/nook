use std::fmt::Debug;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Calls `condition` at once and then about every 10 ms. Use it instead of a fixed sleep.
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
