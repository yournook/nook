//! The thread that asks the daemon to do something, and reads what a dialog offers.
//!
//! Each request has a connection and a thread of its own, because stopping a task is
//! answered only once the task has ended.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use anyhow::bail;
use nook_client::{Attempt, attempt, unexpected};
use nook_core::Error;
use nook_core::config::load_project;
use nook_core::fix::FixPlan;
use nook_core::init::{self, Initialized};
use nook_core::issue::OpenIssues;
use nook_core::note_issue::IssueDraft;
use nook_core::paths::NookDir;
use nook_core::project::{
    self, DisplayName, Project, ProjectError, ProjectName, Registration, Registry,
};
use nook_core::protocol::{
    DraftIssue, ListIssues, PlanFix, PlanMerge, PlanPullRequest, RemoveProject, Request, Response,
    ShownChanges,
};
use nook_core::pull_request::{MergePlan, Plan};
use nook_core::repositories;
use nook_core::task::TaskId;

use crate::Message;
use crate::daemon::RUNS_OTHER_VERSION;
use crate::form::Purpose;
use crate::project_form::{Added, Change, Changed, How};
use crate::talk_changes::Answered;

/// What the UI wants. `form` is the number of the dialog that asks.
#[derive(Debug)]
pub(crate) enum Ask {
    /// Send `request` to the daemon.
    Do {
        form: u64,
        project: ProjectName,
        purpose: Purpose,
        request: Request,
    },
    /// Read the names of the agents of `project`.
    Agents { form: u64, project: ProjectName },
    /// Ask the daemon what a pull request of `task` would be.
    Plan {
        form: u64,
        project: ProjectName,
        task: TaskId,
    },
    /// Ask the daemon what merging the pull request of `task` would do.
    MergePlan {
        form: u64,
        project: ProjectName,
        task: TaskId,
    },
    /// Ask the daemon what is wrong with `task` and what its agent would be told.
    FixPlan {
        form: u64,
        project: ProjectName,
        task: TaskId,
    },
    /// Ask the daemon what an issue from the note of `task` in `run` would be.
    IssueDraft {
        form: u64,
        project: ProjectName,
        task: TaskId,
        run: Option<u32>,
    },
    /// Ask the daemon for the open issues of the repository of `project`.
    Issues { form: u64, project: ProjectName },
    /// Look for the Git repositories that can be added as projects, below `home`.
    /// The one in the folder `first` is the first of them.
    Repositories {
        form: u64,
        home: Option<PathBuf>,
        first: Option<PathBuf>,
    },
    /// Change the projects. `form` is the number of the dialog about a project.
    Project { form: u64, work: Work },
    /// Have the daemon ask for the usage of Claude Code now.
    RefreshUsage,
    /// Open a page in the browser.
    Open { url: String },
    /// Start a conversation about `task`.
    Talk {
        project: ProjectName,
        task: TaskId,
        request: Request,
    },
    /// End the session of an open conversation, which has the number `talk`.
    Finish { talk: u64, request: Request },
    /// Read what the agent of an open conversation has changed.
    Changes { talk: u64, request: Request },
}

/// What is done to the projects. The daemon decides what can be removed, and
/// `nook-core` what a name and a repository are.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Work {
    /// Register the repository that has this folder, and give it a `nook.toml`.
    Add(PathBuf),
    /// Change the name that is shown for a project.
    Rename(ProjectName, DisplayName),
    /// Make nook forget a project, if the daemon allows it.
    Remove(ProjectName),
}

impl Work {
    /// The dialog that this belongs to.
    fn change(&self) -> Change {
        match self {
            Self::Add(_) => Change::Add,
            Self::Rename(project, _) => Change::Rename(project.clone()),
            Self::Remove(project) => Change::Remove(project.clone()),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Answer {
    Done {
        form: u64,
        project: ProjectName,
        purpose: Purpose,
        /// What the daemon answered, or why it did not do it.
        result: Result<Box<Response>, String>,
    },
    Agents {
        form: u64,
        /// The first one is the default.
        agents: Result<Vec<String>, String>,
    },
    Plan {
        form: u64,
        /// What would be done, or what is missing.
        plan: Result<Box<Plan>, String>,
    },
    MergePlan {
        form: u64,
        /// What would be merged, or why nothing can be.
        plan: Result<Box<MergePlan>, String>,
    },
    FixPlan {
        form: u64,
        /// What would be fixed, or why nothing can be.
        plan: Result<Box<FixPlan>, String>,
    },
    IssueDraft {
        form: u64,
        /// What would be sent, or why there is nothing to send.
        draft: Result<Box<IssueDraft>, String>,
    },
    Issues {
        form: u64,
        /// The issues, or what is missing.
        issues: Result<OpenIssues, String>,
    },
    Repositories {
        form: u64,
        /// The folders of the repositories, or what is missing.
        found: Result<Vec<PathBuf>, String>,
    },
    Project {
        form: u64,
        change: Change,
        /// The projects as the registry has them afterwards, or why it was not
        /// done.
        result: Result<Changed, String>,
    },
    /// Of something that shows by itself that it worked: what went wrong.
    Tried(Result<(), String>),
    Started {
        project: ProjectName,
        task: TaskId,
        result: Result<(), String>,
    },
    Finished {
        talk: u64,
        result: Result<(), String>,
    },
    Changes {
        talk: u64,
        answer: Answered,
    },
}

fn refresh_usage(nook: &NookDir) -> Result<(), String> {
    match send(nook, &Request::RefreshUsage) {
        Ok(Response::RefreshRequested) => Ok(()),
        Ok(other) => Err(unexpected(other).to_string()),
        Err(error) => Err(format!("{error:#}")),
    }
}

/// Does what `asks` asks for until the UI is gone.
#[expect(
    clippy::too_many_lines,
    reason = "it has one arm for each kind of request"
)]
pub(crate) fn serve(nook: &NookDir, asks: &Receiver<Ask>, updates: &Sender<Message>) {
    for ask in asks {
        let (nook, updates) = (nook.clone(), updates.clone());
        thread::spawn(move || {
            let answer = match ask {
                Ask::Do {
                    form,
                    project,
                    purpose,
                    request,
                } => Answer::Done {
                    form,
                    project,
                    purpose,
                    result: send(&nook, &request).map(Box::new).map_err(said),
                },
                Ask::Agents { form, project } => Answer::Agents {
                    form,
                    agents: load_project(&nook, &project)
                        .map(|(_, loaded)| loaded.config.agents)
                        .map(|agents| agents.into_iter().map(|agent| agent.name).collect())
                        .map_err(|error| format!("{:#}", anyhow::Error::from(error))),
                },
                Ask::Plan {
                    form,
                    project,
                    task,
                } => Answer::Plan {
                    form,
                    plan: send(
                        &nook,
                        &Request::PlanPullRequest(PlanPullRequest { project, task }),
                    )
                    .and_then(|response| match response {
                        Response::PullRequestPlan(plan) => Ok(plan),
                        other => Err(unexpected(other)),
                    })
                    .map_err(|error| format!("{error:#}")),
                },
                Ask::MergePlan {
                    form,
                    project,
                    task,
                } => Answer::MergePlan {
                    form,
                    plan: plan_merge(&nook, project, task),
                },
                Ask::FixPlan {
                    form,
                    project,
                    task,
                } => Answer::FixPlan {
                    form,
                    plan: plan_fix(&nook, project, task),
                },
                Ask::IssueDraft {
                    form,
                    project,
                    task,
                    run,
                } => Answer::IssueDraft {
                    form,
                    draft: draft_issue(&nook, project, task, run),
                },
                Ask::Issues { form, project } => Answer::Issues {
                    form,
                    issues: send(&nook, &Request::ListIssues(ListIssues { project }))
                        .and_then(|response| match response {
                            Response::OpenIssues(issues) => Ok(issues),
                            other => Err(unexpected(other)),
                        })
                        .map_err(|error| format!("{error:#}")),
                },
                Ask::Repositories { form, home, first } => Answer::Repositories {
                    form,
                    found: find_repositories(&nook, home.as_deref(), first),
                },
                Ask::Project { form, work } => Answer::Project {
                    form,
                    change: work.change(),
                    result: change_projects(&nook, work),
                },
                Ask::RefreshUsage => Answer::Tried(refresh_usage(&nook)),
                Ask::Open { url } => Answer::Tried(open(&url)),
                Ask::Talk {
                    project,
                    task,
                    request,
                } => Answer::Started {
                    project,
                    task,
                    result: match send(&nook, &request) {
                        Ok(Response::Task(_)) => Ok(()),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(error) => Err(format!("{error:#}")),
                    },
                },
                Ask::Finish { talk, request } => Answer::Finished {
                    talk,
                    result: match send(&nook, &request) {
                        Ok(Response::FinishRequested) => Ok(()),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(error) => Err(format!("{error:#}")),
                    },
                },
                Ask::Changes { talk, request } => Answer::Changes {
                    talk,
                    answer: match send(&nook, &request) {
                        Ok(Response::Changes(ShownChanges {
                            computation,
                            changes,
                        })) => Ok((computation, changes)),
                        Ok(other) => Err(unexpected(other).to_string()),
                        Err(error) => Err(format!("{error:#}")),
                    },
                },
            };
            // The UI may be gone.
            let _ = updates.send(Message::Answer(answer));
        });
    }
}

fn draft_issue(
    nook: &NookDir,
    project: ProjectName,
    task: TaskId,
    run: Option<u32>,
) -> Result<Box<IssueDraft>, String> {
    let request = Request::DraftIssue(DraftIssue { project, task, run });
    match send(nook, &request).map_err(said)? {
        Response::IssueDraft(draft) => Ok(draft),
        other => Err(unexpected(other).to_string()),
    }
}

fn plan_merge(
    nook: &NookDir,
    project: ProjectName,
    task: TaskId,
) -> Result<Box<MergePlan>, String> {
    match send(nook, &Request::PlanMerge(PlanMerge { project, task })).map_err(said)? {
        Response::MergePlan(plan) => Ok(plan),
        other => Err(unexpected(other).to_string()),
    }
}

fn plan_fix(nook: &NookDir, project: ProjectName, task: TaskId) -> Result<Box<FixPlan>, String> {
    match send(nook, &Request::PlanFix(PlanFix { project, task })).map_err(said)? {
        Response::FixPlan(plan) => Ok(plan),
        other => Err(unexpected(other).to_string()),
    }
}

/// Why something failed, with what caused it.
fn said(error: impl Into<anyhow::Error>) -> String {
    format!("{:#}", error.into())
}

/// The Git repositories to offer: the one in the folder `first` unless it is
/// registered, and then those beside the registered ones and below `home`.
pub(crate) fn find_repositories(
    nook: &NookDir,
    home: Option<&Path>,
    first: Option<PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let home = home.ok_or("The home directory is not known.")?;
    let registry = Registry::load(nook).map_err(said)?;
    let registered: Vec<PathBuf> = registry.projects().map(|project| project.git_dir).collect();
    let mut found = repositories::find(home, &registered);
    if let Some(first) = first
        && let Err(Error::Project(ProjectError::ProjectNotRegistered { repository })) =
            registry.resolve(&first)
    {
        // The folder may be another worktree of a repository that was found.
        found.retain(|folder| {
            !fs::canonicalize(folder.join(".git")).is_ok_and(|git_dir| git_dir == repository)
        });
        found.insert(0, first);
    }
    Ok(found)
}

/// The projects as the registry has them, in the order they were added, each with
/// the name that shows it to a person.
fn listed(nook: &NookDir) -> Result<Vec<(Project, String)>, String> {
    let registry = Registry::load(nook).map_err(said)?;
    let projects = registry.in_order_added();
    Ok(projects
        .into_iter()
        .map(|project| {
            let label = registry.label(&project);
            (project, label)
        })
        .collect())
}

/// Does `work`, and reads the projects again, because a label changes when another
/// project with the same name comes or goes.
pub(crate) fn change_projects(nook: &NookDir, work: Work) -> Result<Changed, String> {
    let added = match work {
        Work::Add(folder) => Some(add(nook, &folder)?),
        Work::Rename(project, name) => {
            project::rename(nook, &project, name).map_err(said)?;
            None
        }
        Work::Remove(project) => {
            match send(nook, &Request::RemoveProject(RemoveProject { project })).map_err(said)? {
                Response::ProjectRemoved => {}
                other => return Err(unexpected(other).to_string()),
            }
            None
        }
    };
    let projects = listed(nook).map_err(|error| {
        format!("It is done, but the list of projects could not be read: {error}")
    })?;
    Ok(Changed { projects, added })
}

/// Registers the repository in `folder` as `nook init` does.
fn add(nook: &NookDir, folder: &Path) -> Result<Added, String> {
    let Initialized {
        registration,
        nook_toml,
    } = init::init(nook, folder, None).map_err(said)?;
    let (project, how) = match registration {
        Registration::Added(project) => (project, How::New),
        Registration::Restored(project) => (project, How::Again),
        Registration::AlreadyRegistered(project) => (project, How::Already),
    };
    Ok(Added {
        project: project.name,
        how,
        nook_toml: nook_toml.map_err(said),
    })
}

/// Opens `url` with the program that the system has for it.
fn open(url: &str) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let ended = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match ended {
        Ok(status) if status.success() => Ok(()),
        _ => Err(format!("No browser could be opened. The page is {url}")),
    }
}

/// Never starts a daemon, like the rest of the UI.
fn send(nook: &NookDir, request: &Request) -> anyhow::Result<Response> {
    let mut connection = match attempt(nook)? {
        Attempt::Ready(connection) => connection,
        Attempt::NotRunning | Attempt::Stopping => bail!("the daemon does not run"),
        Attempt::OtherVersion { .. } => bail!(RUNS_OTHER_VERSION),
    };
    match connection.request(request)? {
        error @ Response::Error { .. } => Err(unexpected(error)),
        response => Ok(response),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nook_core::init::NookToml;
    use nook_core::paths::NookDir;
    use nook_core::project::{DisplayName, ProjectName, Registry};
    use nook_test_support::{TempHome, TestRepo};

    use super::{Work, change_projects, find_repositories};
    use crate::project_form::How;

    fn nook(home: &TempHome) -> NookDir {
        NookDir::new(home.nook_dir())
    }

    fn name(name: &str) -> ProjectName {
        name.parse().unwrap()
    }

    fn display(name: &str) -> DisplayName {
        name.parse().unwrap()
    }

    fn labels(done: &crate::project_form::Changed) -> Vec<&str> {
        done.projects
            .iter()
            .map(|(_, label)| label.as_str())
            .collect()
    }

    #[test]
    fn the_repositories_below_the_home_are_found_without_the_ones_that_are_in_the_list() {
        let home = TempHome::new();
        let shop = TestRepo::init(home.path().join("code/shop"));
        let blog = TestRepo::init(home.path().join("code/blog"));
        let nook = nook(&home);

        let found = find_repositories(&nook, Some(home.path()), None).unwrap();
        assert_eq!(found, [blog.path(), shop.path()]);

        change_projects(&nook, Work::Add(blog.path().to_path_buf())).unwrap();
        let found = find_repositories(&nook, Some(home.path()), None).unwrap();
        assert_eq!(found, [shop.path()], "a project in the list is not offered");
    }

    #[test]
    fn the_repository_to_offer_first_is_there_once_until_it_is_registered() {
        let home = TempHome::new();
        let blog = TestRepo::init(home.path().join("code/blog"));
        let shop = TestRepo::init(home.path().join("code/shop"));
        shop.write("README", "hi").commit("init");
        let worktree = home.path().join("code/topic");
        shop.git(&["worktree", "add", "-b", "topic", worktree.to_str().unwrap()]);
        let nook = nook(&home);
        let found = |first: &Path| {
            find_repositories(&nook, Some(home.path()), Some(first.to_owned())).unwrap()
        };

        assert_eq!(found(shop.path()), [shop.path(), blog.path()]);
        assert_eq!(found(&worktree), [worktree.as_path(), blog.path()]);

        change_projects(&nook, Work::Add(shop.path().to_path_buf())).unwrap();
        assert_eq!(found(shop.path()), [blog.path()]);
        assert_eq!(found(&worktree), [blog.path()]);
    }

    #[test]
    fn repositories_are_not_found_without_a_home_directory() {
        let home = TempHome::new();

        let found = find_repositories(&nook(&home), None, None);

        assert_eq!(found, Err("The home directory is not known.".to_owned()));
    }

    #[test]
    fn a_repository_that_is_added_is_in_the_list_with_a_nook_toml_and_added_twice_is_not_added_twice()
     {
        let home = TempHome::new();
        let shop = TestRepo::init(home.path().join("code/shop"));
        let nook = nook(&home);

        let done = change_projects(&nook, Work::Add(shop.path().to_path_buf())).unwrap();

        let added = done.added.as_ref().unwrap();
        assert_eq!(added.how, How::New);
        assert!(
            matches!(added.nook_toml, Ok(NookToml::Created(_))),
            "{added:?}"
        );
        assert!(shop.path().join("nook.toml").exists());
        assert_eq!(labels(&done), ["shop"]);
        assert_eq!(done.projects[0].0.name, added.project);

        let again = change_projects(&nook, Work::Add(shop.path().to_path_buf())).unwrap();
        assert_eq!(again.added.unwrap().how, How::Already);
        assert_eq!(again.projects.len(), 1);
    }

    #[test]
    fn something_that_is_not_a_repository_is_refused_and_the_list_stays() {
        let home = TempHome::new();
        let folder = home.path().join("code/notes");
        std::fs::create_dir_all(&folder).unwrap();

        let refused = change_projects(&nook(&home), Work::Add(folder)).unwrap_err();

        assert_ne!(refused, "");
        let registry = Registry::load(&nook(&home)).unwrap();
        assert_eq!(registry.projects().count(), 0);
    }

    #[test]
    fn a_rename_gives_the_list_that_the_registry_has_afterwards_with_the_labels_of_the_others() {
        let home = TempHome::new();
        let api = TestRepo::init(home.path().join("a/api"));
        let other = TestRepo::init(home.path().join("b/api"));
        let nook = nook(&home);
        let first = change_projects(&nook, Work::Add(api.path().to_path_buf())).unwrap();
        let second = change_projects(&nook, Work::Add(other.path().to_path_buf())).unwrap();
        assert_eq!(first.projects.len(), 1);
        assert_eq!(labels(&second).len(), 2);
        assert_ne!(
            labels(&second)[0],
            labels(&second)[1],
            "the labels tell them apart"
        );
        let project = second.projects[0].0.name.clone();

        let done = change_projects(&nook, Work::Rename(project, display("shop"))).unwrap();

        assert_eq!(labels(&done), ["shop", "api"]);
    }

    #[test]
    fn a_name_that_is_not_known_is_refused_when_renamed() {
        let home = TempHome::new();

        let refused = change_projects(&nook(&home), Work::Rename(name("ghost"), display("x")));

        assert!(refused.is_err());
    }

    #[test]
    fn a_project_is_not_removed_when_the_daemon_does_not_run() {
        let home = TempHome::new();
        let shop = TestRepo::init(home.path().join("code/shop"));
        let nook = nook(&home);
        let done = change_projects(&nook, Work::Add(shop.path().to_path_buf())).unwrap();
        let project = done.projects[0].0.name.clone();

        let refused = change_projects(&nook, Work::Remove(project)).unwrap_err();

        assert!(refused.contains("daemon"), "{refused}");
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 1);
    }
}
