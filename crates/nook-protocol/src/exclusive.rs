//! Who has the turn of the exclusive checks.

use crate::project::ProjectName;
use crate::task::TaskId;

/// A task, with its project, because IDs are only unique within one.
pub type Holder = (ProjectName, TaskId);
