//! Who has the turn of the exclusive checks.

use crate::project::ProjectName;
use crate::task::TaskId;

/// A task, with its project, because IDs are only unique within one. Without an ID, it is
/// the [trial](crate::trial) of the project, which has at most one at a time.
pub type Holder = (ProjectName, Option<TaskId>);
