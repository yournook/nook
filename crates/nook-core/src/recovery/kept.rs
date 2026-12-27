//! What a daemon keeps about a run that is still on, for the one that starts after it. It is no
//! event: the [store](crate::store::EventStore::kept) has it until the run ends.

use serde::{Deserialize, Serialize};

use crate::event::{RefsRead, StateChanged};
use crate::reach::compare::CloneRead;

/// What is known of a run beyond its events. Each part is kept as soon as it is known, so any of
/// them can be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Kept {
    /// What the refs and the settings were. `None` before they were read, and once what changed
    /// since is recorded.
    pub(crate) read: Option<RefsRead>,
    /// How the agent ended, or the checks if something stopped them, from then until that is
    /// recorded for the task. What changed is compared meanwhile, which can take a while.
    pub(crate) ended: Option<StateChanged>,
    /// Who asked for the run to stop, from before its process is signalled. `ended` says more
    /// once it is there.
    pub(crate) stopped: Option<StopOf>,
    /// The clones of other projects as they were before the agent started that can read them.
    #[serde(default)]
    pub(crate) others: Vec<CloneRead>,
}

/// Who stops a run on purpose. Nothing goes on by itself then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StopOf {
    /// The user stopped the task, or its project with the tasks that run.
    User,
    /// The daemon stops in order, and everything that runs with it.
    Daemon,
}
