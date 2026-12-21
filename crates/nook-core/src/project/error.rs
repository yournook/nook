use std::path::PathBuf;

use super::Project;
use crate::task::{TaskId, TaskState};

/// An error about a project, its repository, or the registry of the projects.
#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    /// An internal project name is not valid.
    #[error("invalid project name {name:?}: {reason}")]
    InvalidProjectName { name: String, reason: &'static str },
    /// A name to show for a project is not valid.
    #[error("invalid project name {name:?}: {reason}")]
    InvalidDisplayName { name: String, reason: &'static str },
    /// The path does not name a directory.
    #[error("{} is not a directory", path.display())]
    DirectoryNotFound { path: PathBuf },
    /// The directory is not inside a Git repository.
    #[error(
        "{} is not in a Git repository; nook needs Git, so run `git init` there first",
        path.display()
    )]
    NotGitRepository { path: PathBuf },
    /// The repository is bare, so it has no worktree to register.
    #[error("{} is a bare repository; register a repository that has a worktree", path.display())]
    BareRepository { path: PathBuf },
    /// No project is registered under the name.
    #[error("no project named \"{name}\" is registered")]
    ProjectNotFound { name: String },
    /// Several projects are shown under the name.
    #[error(
        "{} projects are named {name:?}; use the internal name of one of them: {}",
        .projects.len(),
        format_projects(.projects)
    )]
    AmbiguousProject {
        name: String,
        projects: Vec<Project>,
    },
    /// The project was to be removed, but some of its tasks have not ended or are
    /// being pushed.
    #[error(
        "the project was not removed, because {}; wait until every task has ended and every \
         push is done, stop an active task with `nook task stop <task-id>`, or cancel a \
         queued one with `nook task drop <task-id>`",
        format_busy(.tasks, .pushing)
    )]
    ProjectBusy {
        /// The tasks that are queued or active, by task ID.
        tasks: Vec<(TaskId, TaskState)>,
        /// The tasks that are being pushed to GitHub, by task ID. A finished task
        /// can be among them.
        pushing: Vec<TaskId>,
    },
    /// The project was to be re-pointed to the repository of another one.
    #[error(
        "the repository {} is already registered as the project \"{}\"; to use it for this \
         project, first run `nook project remove {}`",
        repository.display(),
        project.display_name,
        project.name
    )]
    RepositoryInUse {
        repository: PathBuf,
        project: Project,
    },
    /// The repository is not registered as a project.
    #[error(
        "the repository {} is not registered with nook; run `nook init` in it, or \
         `nook project relocate <project>` if it is the repository of a project and was moved",
        repository.display()
    )]
    ProjectNotRegistered { repository: PathBuf },
    /// The project registry could not be read.
    #[error("could not read {}", path.display())]
    ReadRegistry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The project registry is not valid.
    #[error("invalid {}: {reason}", path.display())]
    InvalidRegistry { path: PathBuf, reason: String },
    /// The project registry could not be written.
    #[error("could not write {}", path.display())]
    WriteRegistry {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn format_projects(projects: &[Project]) -> String {
    projects
        .iter()
        .map(|project| format!("{} ({})", project.name, project.git_dir.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_busy(tasks: &[(TaskId, TaskState)], pushing: &[TaskId]) -> String {
    tasks
        .iter()
        .map(|(id, state)| format!("task {id} is {state}"))
        .chain(
            pushing
                .iter()
                .map(|id| format!("task {id} is being pushed")),
        )
        .collect::<Vec<_>>()
        .join(", ")
}
