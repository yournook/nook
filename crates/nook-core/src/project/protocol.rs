//! What a client sends to remove a project.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::project::ProjectName;
use crate::protocol::Response;
use crate::scheduler::Scheduler;

/// Makes nook forget a project, whose repository and data stay. It is
/// refused while a task is queued or active. It answers
/// [`Response::ProjectRemoved`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveProject {
    /// The project to remove.
    pub project: ProjectName,
}

impl RemoveProject {
    pub(crate) async fn handle(self, scheduler: &Scheduler) -> Result<Response, Error> {
        scheduler
            .remove_project(self.project)
            .await
            .map(|()| Response::ProjectRemoved)
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::RemoveProject;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};

    pub(crate) fn all() -> Samples {
        Samples {
            requests: vec![Request::RemoveProject(RemoveProject {
                project: "app".parse().unwrap(),
            })],
            responses: vec![Response::ProjectRemoved],
            ..Samples::default()
        }
    }
}
