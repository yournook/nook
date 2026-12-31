use super::{Project, Registration};

pub use nook_protocol::project::protocol::*;

impl Registration {
    pub(crate) fn into_parts(self) -> (Project, HowAdded) {
        match self {
            Self::Added(project) => (project, HowAdded::New),
            Self::Restored(project) => (project, HowAdded::Again),
            Self::AlreadyRegistered(project) => (project, HowAdded::Already),
        }
    }
}
