//! How long the start of a daemon may take.

use std::time::Duration;

/// How long a client waits for a daemon to come up.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);
