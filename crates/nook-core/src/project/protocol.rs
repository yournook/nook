//! What a client gets about the projects. Every path is one of the machine of the daemon.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use super::group::{GroupId, GroupKey, GroupName, ProjectGroup, ToGroup};
use super::{Project, ProjectName, Registration};
use crate::init::{Draft, NookToml};
use crate::lead::protocol::LeadMark;

/// How a client names a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKey {
    /// It is the one of the repository that contains this directory.
    Dir(PathBuf),
    /// What a person calls it, see [`Registry::find`](super::Registry::find).
    Name(String),
}

/// A registered project, and how to name it to a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedProject {
    #[serde(flatten)]
    pub project: Project,
    /// See [`Registry::label`](super::Registry::label).
    pub label: String,
}

/// The registered projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectList {
    /// In the order in which they were added.
    pub projects: Vec<ListedProject>,
    /// See [`Registry::groups`](super::Registry::groups).
    #[serde(default)]
    pub groups: Vec<ProjectGroup>,
    /// What the directory that the client asked about is to nook.
    pub place: Place,
    /// The home directory, for which a person writes `~`.
    pub home: Option<PathBuf>,
    /// How their leads stand, only for a client that follows the projects. One is missing that no agent
    /// can be, or of which nobody knows that yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leads: Vec<LeadMark>,
}

/// A project after its name or its group was changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrangedProject {
    #[serde(flatten)]
    pub listed: ListedProject,
    /// The group that it is in now.
    pub group: Option<GroupName>,
    /// The group that is gone, because this was its last project.
    pub removed_group: Option<GroupName>,
}

/// A group that was made, renamed, or removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedGroup {
    /// As it is now, or as it was if it was removed.
    pub group: ProjectGroup,
    /// The name it had, if it was renamed.
    pub old_name: Option<GroupName>,
    /// The groups that are gone, because their last project went to a new one.
    pub removed_groups: Vec<GroupName>,
}

/// What a directory is to nook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// It is in the repository of this project.
    Project(ProjectName),
    /// It is in a repository that is not registered, whose working tree has this
    /// root.
    Unregistered(PathBuf),
    /// It is in no repository that nook can use.
    Elsewhere,
}

/// The `nook.toml` that a repository without one can get.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedFile {
    /// Where it will be.
    pub path: PathBuf,
    /// The names of the kinds of project that it is for.
    pub presets: Vec<String>,
    pub draft: Draft,
}

/// What adding a repository did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedProject {
    pub project: ProjectName,
    pub how: HowAdded,
    /// What happened to its `nook.toml`, or why it could not be written. The project is
    /// registered also then.
    pub nook_toml: Result<NookToml, String>,
    /// What to add to `nook.toml` for the agents whose kind is missing.
    pub kind_hints: Vec<String>,
}

/// How a repository came to be registered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HowAdded {
    /// It was not known.
    New,
    /// It was removed before, and now has its tasks again.
    Again,
    /// It was registered already.
    Already,
}

impl Registration {
    pub(crate) fn into_parts(self) -> (Project, HowAdded) {
        match self {
            Self::Added(project) => (project, HowAdded::New),
            Self::Restored(project) => (project, HowAdded::Again),
            Self::AlreadyRegistered(project) => (project, HowAdded::Already),
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{
        AddedProject, HowAdded, ListedProject, Place, ProjectKey, ProjectList, ProposedFile,
    };
    use crate::init::{Draft, NookToml};
    use crate::project::Project;
    use crate::protocol::samples::Samples;
    use crate::protocol::{LeadKey, LeadMark, LeadState, Request, Response};

    /// What a client that follows the projects hears once their leads are known.
    fn with_leads() -> Response {
        let mark = |of, state| LeadMark { of, state };
        Response::Projects(ProjectList {
            projects: Vec::new(),
            groups: Vec::new(),
            place: Place::Elsewhere,
            home: None,
            leads: vec![
                mark(
                    LeadKey::Project("app-k3x9".parse().unwrap()),
                    LeadState::Working,
                ),
                mark(LeadKey::Group("shop".parse().unwrap()), LeadState::Answered),
            ],
        })
    }

    pub(crate) fn all() -> Samples {
        let name = || "app-k3x9".parse().unwrap();
        let dir = "/home/me/app";
        let file = "/home/me/app/nook.toml";
        let draft = Draft {
            text: "# A file\n".to_owned(),
            has_gate: true,
            copied: vec![".env".to_owned()],
        };
        let listed = ListedProject {
            project: Project {
                name: name(),
                display_name: "App".parse().unwrap(),
                git_dir: "/home/me/app/.git".into(),
            },
            label: "App (/home/me/app)".to_owned(),
        };
        let places = [
            Place::Project(name()),
            Place::Unregistered(dir.into()),
            Place::Elsewhere,
        ];
        let lists = places.map(|place| {
            Response::Projects(ProjectList {
                projects: vec![listed.clone()],
                groups: vec![crate::protocol::samples::group::sample_group()],
                place,
                home: Some("/home/me".into()),
                leads: Vec::new(),
            })
        });
        let added = [
            (HowAdded::New, Ok(NookToml::Created(file.into()))),
            (HowAdded::Again, Ok(NookToml::Kept(file.into()))),
            (HowAdded::Already, Ok(NookToml::NotNeeded)),
            (HowAdded::New, Ok(NookToml::Declined)),
            (HowAdded::New, Err("the disk is full".to_owned())),
        ];
        let added = added.map(|(how, nook_toml)| {
            Response::ProjectAdded(AddedProject {
                project: name(),
                how,
                nook_toml,
                kind_hints: vec!["add a kind".to_owned()],
            })
        });
        let others = [
            Response::Project(listed),
            Response::Agents {
                agents: vec!["claude".to_owned(), "codex".to_owned()],
            },
            Response::Repositories {
                folders: vec![dir.into()],
            },
            Response::ProjectProposed {
                file: Some(ProposedFile {
                    path: file.into(),
                    presets: vec!["rust".to_owned()],
                    draft: draft.clone(),
                }),
            },
            Response::ProjectProposed { file: None },
        ];
        let responses = lists.into_iter().chain([with_leads()]).chain(added);
        Samples {
            requests: vec![
                Request::ListProjects {
                    dir: Some(dir.into()),
                },
                Request::ListProjects { dir: None },
                Request::FindProject {
                    key: ProjectKey::Dir(dir.into()),
                },
                Request::FindProject {
                    key: ProjectKey::Name("App".to_owned()),
                },
                Request::RenameProject {
                    project: name(),
                    name: "Shop".parse().unwrap(),
                },
                Request::ListAgents { project: name() },
                Request::FindRepositories {
                    first: Some(dir.into()),
                },
                Request::ProposeProject {
                    dir: dir.into(),
                    presets: Some(vec!["rust".to_owned()]),
                },
                Request::AddProject {
                    dir: dir.into(),
                    nook_toml: Some(draft),
                },
                Request::AddProject {
                    dir: dir.into(),
                    nook_toml: None,
                },
            ],
            responses: responses.chain(others).collect(),
            ..Samples::default()
        }
    }
}
