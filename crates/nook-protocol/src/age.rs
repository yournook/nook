//! How long ago something was, in one short word.

use std::time::SystemTime;

use nook_words::say;

/// Only the largest whole unit: `40s`, `12m`, `5h`, `3d`. A time in the future is `0s`.
#[must_use]
pub fn age(since: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(since).map_or(0, |ago| ago.as_secs());
    match seconds {
        0..60 => say!("{seconds}s", seconds),
        60..3600 => say!("{minutes}m", minutes = seconds / 60),
        3600..86400 => say!("{hours}h", hours = seconds / 3600),
        _ => say!("{days}d", days = seconds / 86400),
    }
}
