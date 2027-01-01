use crate::project::ProjectName;
use crate::task::TaskId;

/// IDs are only unique within a project.
pub type Holder = (ProjectName, TaskId);
