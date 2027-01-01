//! Every path in here is one of the machine of the daemon.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use super::group::{GroupId, GroupKey, GroupName, ProjectGroup, ToGroup};
use super::{Project, ProjectName};
use crate::init::{Draft, NookToml};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectKey {
    /// A directory of its repository.
    Dir(PathBuf),
    Name(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedProject {
    #[serde(flatten)]
    pub project: Project,
    /// See `Registry::label`.
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectList {
    /// In the order in which they were added.
    pub projects: Vec<ListedProject>,
    #[serde(default)]
    pub groups: Vec<ProjectGroup>,
    pub place: Place,
    pub home: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrangedProject {
    #[serde(flatten)]
    pub listed: ListedProject,
    pub group: Option<GroupName>,
    /// It is gone, because this was its last project.
    pub removed_group: Option<GroupName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedGroup {
    /// As it was, if it was removed.
    pub group: ProjectGroup,
    /// If it was renamed.
    pub old_name: Option<GroupName>,
    /// They are gone, because their last project went to a new one.
    pub removed_groups: Vec<GroupName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Project(ProjectName),
    /// The root of the working tree of a repository that is not registered.
    Unregistered(PathBuf),
    /// In no repository that nook can use.
    Elsewhere,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedFile {
    pub path: PathBuf,
    /// The kinds of project that it is for.
    pub presets: Vec<String>,
    pub draft: Draft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedProject {
    pub project: ProjectName,
    pub how: HowAdded,
    /// The error says why it could not be written. The project is registered also then.
    pub nook_toml: Result<NookToml, String>,
    /// What to add to `nook.toml` for the agents whose kind is missing.
    pub kind_hints: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HowAdded {
    New,
    Again,
    Already,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{
        AddedProject, HowAdded, ListedProject, Place, ProjectKey, ProjectList, ProposedFile,
    };
    use crate::init::{Draft, NookToml};
    use crate::project::Project;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};

    #[must_use]
    pub fn all() -> Samples {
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
        let responses = lists.into_iter().chain(added);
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
