//! What a daemon keeps about a run that is still on, for the one that starts after it, see
//! [store](crate::records::store::EventStore::kept).

use nook_protocol::event::{RefsRead, StateChanged};
use serde::{Deserialize, Serialize};

/// Each part is kept as soon as it is known, so any of them can be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kept {
    /// `None` before they were read, and once what changed since is recorded.
    pub(crate) read: Option<RefsRead>,
    /// This is kept until the end of the step is recorded for the task. What changed is compared
    /// meanwhile, which can take a while.
    pub(crate) ended: Option<StateChanged>,
    /// This is kept before the process is signalled. `ended` says more once it is there.
    pub(crate) stopped: Option<StopOf>,
    /// Who else asked for that after `stopped`. It counts once that is forgotten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stopped_too: Option<StopOf>,
}

impl Kept {
    pub(crate) fn stop(&mut self, by: StopOf) {
        if *self.stopped.get_or_insert(by) != by {
            self.stopped_too = Some(by);
        }
    }

    pub(crate) fn forget_stop_of_user(&mut self) {
        let both = [self.stopped.take(), self.stopped_too.take()];
        self.stopped = { both.into_iter().flatten() }.find(|by| *by != StopOf::User);
    }
}

/// Nothing goes on by itself after such a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopOf {
    User,
    Daemon,
}
