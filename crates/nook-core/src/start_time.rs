//! How the time of a daemon's start is shared out.
//!
//! A client waits [`START_TIMEOUT`] for the first answer of a daemon that it started. Before that
//! answer, the daemon waits for the login shell of the user, for the system to say what runs, and for
//! the processes of an earlier daemon to end. Each of them can hang. So there is one end for all of
//! them, set when the daemon starts, and whoever waits gets a share of what is left until then.
//!
//! What the daemon does itself, such as reading its databases and running Git, has no limit. It would
//! be wrong to leave it half done. It usually takes some milliseconds, for which there is [`ROOM`]. If
//! it takes longer, the client says that the daemon is still starting.

use std::time::Duration;

use tokio::time::Instant;

/// How long a client waits for a daemon to come up.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);

/// What is kept of [`START_TIMEOUT`] for everything that is not waited for.
const ROOM: Duration = Duration::from_secs(2);

/// What there always is to stop processes, however late it is. The client may give up then, but a
/// slow disk must not be why the processes of an earlier daemon go on.
const LEAST: Duration = Duration::from_secs(2);

/// Until when a daemon that starts may wait for others.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartTime {
    end: Instant,
}

/// Until when each part of stopping the processes of an earlier daemon may take. None can use up the
/// time of the next one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ToStop {
    /// Finding out which of them are still those of the earlier daemon.
    pub(crate) ask: Instant,
    /// Letting them end by themselves. What still runs then is killed.
    pub(crate) kill: Instant,
    /// Everything.
    pub(crate) end: Instant,
}

impl StartTime {
    /// That of a daemon that starts now.
    pub(crate) fn begin() -> Self {
        Self {
            end: Instant::now() + START_TIMEOUT.saturating_sub(ROOM),
        }
    }

    /// What is left once `wait` has passed from now on.
    pub(crate) fn left_after(self, wait: Duration) -> Duration {
        let end = self.end.saturating_duration_since(Instant::now());
        end.saturating_sub(wait)
    }

    /// Shares out what is left.
    pub(crate) fn to_stop(self) -> ToStop {
        let now = Instant::now();
        let end = self.end.max(now + LEAST);
        let eighth = (end - now) / 8;
        ToStop {
            ask: now + eighth * 4,
            kill: now + eighth * 5,
            end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each share of `time` in milliseconds from now on.
    fn shares(time: StartTime) -> [u128; 3] {
        let ToStop { ask, kill, end } = time.to_stop();
        [ask, kill, end].map(|it| (it - Instant::now()).as_millis())
    }

    #[tokio::test(start_paused = true)]
    async fn each_part_gets_its_share_of_what_is_left_until_the_one_end() {
        let time = StartTime::begin();
        assert_eq!(shares(time), [4000, 5000, 8000]);

        tokio::time::advance(Duration::from_secs(4)).await;
        assert_eq!(shares(time), [2000, 2500, 4000]);
        assert_eq!(time.left_after(Duration::ZERO).as_secs(), 4);
        assert_eq!(time.left_after(Duration::from_secs(3)).as_secs(), 1);
        assert_eq!(time.left_after(Duration::from_secs(5)), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn there_is_time_to_stop_processes_also_if_the_start_was_slow() {
        let time = StartTime::begin();
        for late in [7, 60] {
            tokio::time::advance(Duration::from_secs(late)).await;
            assert_eq!(shares(time), [1000, 1250, 2000]);
        }
        assert_eq!(time.left_after(Duration::ZERO), Duration::ZERO);
    }
}
