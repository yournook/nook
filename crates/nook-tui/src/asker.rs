//! The thread that asks the daemon to do something, and reads what a dialog offers.
//!
//! Each request has a connection and a thread of its own, because stopping a task is
//! answered only once the task has ended.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use nook_client::unexpected;
use nook_core::Error;
use nook_core::config::{Kind, load_project};
use nook_core::init::{self, Draft, Initialized, Preset};
use nook_core::paths::NookDir;
use nook_core::project::{self, DisplayName, Project, ProjectName, Registration, Registry};
use nook_core::protocol::{Request, Response};
use nook_core::repositories;
use nook_core::task::TaskId;

use crate::Message;
use crate::agree::AboutSync;
use crate::daemon::connect;
use crate::form::Purpose;
use crate::project_form::{Added, Change, Changed, How};

/// What the UI wants, and what it does with the answer.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Ask {
    pub(crate) want: Want,
    pub(crate) then: Then,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Want {
    /// What the daemon answers to this.
    Daemon(Box<Request>),
    /// The names of the agents of a project.
    Agents(ProjectName),
    /// The Git repositories that can be added as projects, below `home`. The one in
    /// the folder `first` is the first of them.
    Repositories {
        home: Option<PathBuf>,
        first: Option<PathBuf>,
    },
    /// The projects, once this is done to them.
    Projects(Work),
    /// A page, opened in the browser.
    Open(String),
}

/// What an answer is for. `form` is the number of the dialog that asked, and `talk`
/// that of the conversation.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Then {
    /// The agents that the dialog offers.
    Agents { form: u64 },
    /// What the dialog would do once it is confirmed, or what is missing for it.
    Plan { form: u64 },
    /// The issues that the dialog lists.
    Issues { form: u64 },
    /// The repositories that the dialog lists.
    Repositories { form: u64 },
    /// What became of what the dialog had the daemon do for `purpose`.
    Done {
        form: u64,
        project: ProjectName,
        purpose: Purpose,
    },
    /// What became of the projects that the dialog changed.
    Project { form: u64, change: Change },
    /// Whether a conversation about `task` has begun.
    Started { project: ProjectName, task: TaskId },
    /// Whether the session of a conversation ends.
    Finished { talk: u64 },
    /// What the agent of a conversation has changed.
    Changes { talk: u64 },
    /// Something about the sync with the issues of GitHub.
    Sync(AboutSync),
    /// Nothing but what went wrong, which is said at the bottom.
    Tried,
}

impl Ask {
    /// Asks the daemon.
    pub(crate) fn daemon(request: Request, then: Then) -> Self {
        Self {
            want: Want::Daemon(Box::new(request)),
            then,
        }
    }
}

/// What is done to the projects. The daemon decides what can be removed, and
/// `nook-core` what a name and a repository are.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Work {
    /// Register the repository that has this folder.
    Add(PathBuf, File),
    /// Change the name that is shown for a project.
    Rename(ProjectName, DisplayName),
    /// Make nook forget a project, if the daemon allows it.
    Remove(ProjectName),
    /// Keep everything from starting in a project, for the reason that the user wrote.
    Stop(ProjectName, String),
    /// Start a stopped project again.
    Start(ProjectName),
}

/// What happens to the `nook.toml` of a repository that is added without one.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum File {
    /// It is shown to the user first, for these kinds of project or for those that Nook
    /// finds, and nothing is registered. A repository that needs none is registered.
    Show(Option<Vec<&'static Preset>>),
    /// This one is written.
    Write(Draft),
    LeaveOut,
}

/// A `nook.toml` that the user can have.
#[derive(Debug)]
pub(crate) struct Offer {
    /// The folder of the repository that is to be added.
    pub(crate) folder: PathBuf,
    /// Where the file will be.
    pub(crate) path: PathBuf,
    /// The kinds of project that it is for.
    pub(crate) presets: Vec<&'static Preset>,
    pub(crate) draft: Draft,
}

impl Work {
    /// The dialog that this belongs to.
    pub(crate) fn change(&self) -> Change {
        match self {
            Self::Add(..) => Change::Add,
            Self::Rename(project, _) => Change::Rename(project.clone()),
            Self::Remove(project) => Change::Remove(project.clone()),
            Self::Stop(project, _) => Change::Stop(project.clone()),
            Self::Start(project) => Change::Start(project.clone()),
        }
    }
}

/// What came of an [`Ask`].
#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) then: Then,
    /// What there is now, or why there is nothing.
    pub(crate) got: Result<Got, String>,
}

#[derive(Debug)]
pub(crate) enum Got {
    Response(Response),
    /// The first one is the default.
    Agents(Vec<String>),
    Repositories(Vec<PathBuf>),
    /// The projects as the registry has them afterwards.
    Projects(Changed),
    /// What the user decides before a repository is added.
    Offer(Offer),
    Nothing,
}

impl Got {
    /// Why this is not what was asked for.
    pub(crate) fn unexpected(self) -> String {
        match self {
            Self::Response(response) => unexpected(response).to_string(),
            other => format!("Nook got another answer than it asked for: {other:?}"),
        }
    }
}

impl Want {
    fn get(self, nook: &NookDir) -> Result<Got, String> {
        match self {
            Self::Daemon(request) => send(nook, &request).map(Got::Response).map_err(said),
            Self::Agents(project) => {
                let (_, loaded) = load_project(nook, &project).map_err(said)?;
                let agents = loaded.config.agents.into_iter();
                Ok(Got::Agents(agents.map(|agent| agent.name).collect()))
            }
            Self::Repositories { home, first } => {
                find_repositories(nook, home.as_deref(), first).map(Got::Repositories)
            }
            Self::Projects(work) => {
                if let Work::Add(folder, File::Show(presets)) = &work
                    && let Some(offer) = offer(nook, folder, presets.as_deref())?
                {
                    return Ok(Got::Offer(offer));
                }
                change_projects(nook, work).map(Got::Projects)
            }
            Self::Open(url) => open(&url).map(|()| Got::Nothing),
        }
    }
}

/// Does what `asks` asks for until the UI is gone.
pub(crate) fn serve(nook: &NookDir, asks: &Receiver<Ask>, updates: &Sender<Message>) {
    for Ask { want, then } in asks {
        let (nook, updates) = (nook.clone(), updates.clone());
        thread::spawn(move || {
            let got = want.get(&nook);
            // The UI may be gone.
            let _ = updates.send(Message::Answer(Answer { then, got }));
        });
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
        && let Err(Error::ProjectNotRegistered { repository }) = registry.resolve(&first)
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
        Work::Add(folder, file) => Some(add(nook, &folder, file)?),
        Work::Rename(project, name) => {
            project::rename(nook, &project, name).map_err(said)?;
            None
        }
        Work::Remove(project) => {
            match send(nook, &Request::RemoveProject { project }).map_err(said)? {
                Response::ProjectRemoved => {}
                other => return Err(unexpected(other).to_string()),
            }
            None
        }
        Work::Stop(project, reason) => {
            let request = Request::StopProject {
                project,
                reason: Some(reason),
                now: false,
            };
            match send(nook, &request).map_err(said)? {
                Response::ProjectStop { stop: Some(_) } => None,
                other => return Err(unexpected(other).to_string()),
            }
        }
        Work::Start(project) => {
            match send(nook, &Request::StartProject { project }).map_err(said)? {
                Response::ProjectStop { stop: None } => None,
                other => return Err(unexpected(other).to_string()),
            }
        }
    };
    let projects = listed(nook).map_err(|error| {
        format!("It is done, but the list of projects could not be read: {error}")
    })?;
    Ok(Changed { projects, added })
}

/// The `nook.toml` for the repository in `folder`, or `None` if it needs none. It is for
/// `chosen`, or else for the kinds of project that Nook finds.
fn offer(
    nook: &NookDir,
    folder: &Path,
    chosen: Option<&[&'static Preset]>,
) -> Result<Option<Offer>, String> {
    let Some(proposal) = init::propose(nook, folder).map_err(said)? else {
        return match chosen {
            // The user was asked, and has not agreed to anything yet.
            Some(_) => Err("a nook.toml is not needed anymore; add the project again".to_owned()),
            None => Ok(None),
        };
    };
    let presets = chosen.unwrap_or(&proposal.found);
    Ok(Some(Offer {
        folder: folder.to_owned(),
        path: proposal.path(),
        presets: presets.to_owned(),
        draft: proposal.draft(presets, Kind::of_template()),
    }))
}

/// Registers the repository in `folder`.
fn add(nook: &NookDir, folder: &Path, file: File) -> Result<Added, String> {
    let draft = match file {
        File::Write(draft) => Some(draft),
        File::Show(_) | File::LeaveOut => None,
    };
    let Initialized {
        registration,
        nook_toml,
        kind_hints,
    } = init::init(nook, folder, None, |_| Ok(draft)).map_err(said)?;
    let (project, how) = match registration {
        Registration::Added(project) => (project, How::New),
        Registration::Restored(project) => (project, How::Again),
        Registration::AlreadyRegistered(project) => (project, How::Already),
    };
    Ok(Added {
        project: project.name,
        how,
        nook_toml: nook_toml.map_err(said),
        kind_hints,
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

fn send(nook: &NookDir, request: &Request) -> anyhow::Result<Response> {
    match connect(nook)?.request(request)? {
        error @ Response::Error { .. } => Err(unexpected(error)),
        response => Ok(response),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nook_core::init::{NookToml, Preset};
    use nook_core::paths::NookDir;
    use nook_core::project::{DisplayName, ProjectName, Registry};
    use nook_test_support::{TempHome, TestRepo};

    use super::{File, Got, Offer, Want, Work, change_projects, find_repositories};
    use crate::project_form::How;

    fn adding(folder: &Path) -> Work {
        Work::Add(folder.to_owned(), File::LeaveOut)
    }

    /// What the user gets to see before the repository in `folder` is added.
    fn show(nook: &NookDir, folder: &Path, presets: Option<Vec<&'static Preset>>) -> Got {
        let work = Work::Add(folder.to_owned(), File::Show(presets));
        Want::Projects(work).get(nook).unwrap()
    }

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

        change_projects(&nook, adding(blog.path())).unwrap();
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

        change_projects(&nook, adding(shop.path())).unwrap();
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
    fn the_file_is_shown_for_the_kinds_that_are_wanted_and_nothing_is_registered() {
        let home = TempHome::new();
        let shop = TestRepo::init(home.path().join("code/shop"));
        shop.write("go.mod", "module shop\n");
        let nook = nook(&home);
        let offer = |presets| match show(&nook, shop.path(), presets) {
            Got::Offer(offer) => offer,
            other => panic!("{other:?}"),
        };
        let names = |offer: &Offer| -> Vec<_> { offer.presets.iter().map(|it| it.name).collect() };

        let found = offer(None);
        let chosen = offer(Some(vec![Preset::named("rust").unwrap()]));

        assert_eq!(names(&found), ["go"]);
        assert!(found.draft.text.contains("go test"), "{found:?}");
        assert!(found.path.ends_with("code/shop/nook.toml"), "{found:?}");
        assert_eq!(names(&chosen), ["rust"]);
        assert!(chosen.draft.text.contains("cargo test"), "{chosen:?}");
        assert!(!shop.path().join("nook.toml").exists());
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 0);
    }

    #[test]
    fn a_repository_that_has_a_nook_toml_is_registered_without_a_question() {
        let home = TempHome::new();
        let shop = TestRepo::init(home.path().join("code/shop"));
        shop.write("nook.toml", "");
        let nook = nook(&home);

        // The file came after the user was asked about one, so nothing was agreed to.
        let work = Work::Add(shop.path().to_owned(), File::Show(Some(Vec::new())));
        let refused = Want::Projects(work).get(&nook).unwrap_err();
        assert!(refused.contains("not needed anymore"), "{refused}");
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 0);

        let Got::Projects(done) = show(&nook, shop.path(), None) else {
            panic!("the repository was not registered");
        };
        assert!(matches!(
            done.added.unwrap().nook_toml,
            Ok(NookToml::Kept(_))
        ));
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 1);
    }

    #[test]
    fn a_repository_that_is_added_has_the_file_that_was_shown_and_added_twice_is_not_added_twice() {
        let home = TempHome::new();
        let shop = TestRepo::init(home.path().join("code/shop"));
        let nook = nook(&home);
        let Got::Offer(offer) = show(&nook, shop.path(), None) else {
            panic!("no file was shown");
        };
        let text = offer.draft.text.clone();

        let write = Work::Add(offer.folder, File::Write(offer.draft));
        let done = change_projects(&nook, write).unwrap();

        let added = done.added.as_ref().unwrap();
        assert_eq!(added.how, How::New);
        assert!(
            matches!(added.nook_toml, Ok(NookToml::Created(_))),
            "{added:?}"
        );
        let written = std::fs::read_to_string(shop.path().join("nook.toml")).unwrap();
        assert_eq!(written, text);
        assert_eq!(labels(&done), ["shop"]);
        assert_eq!(done.projects[0].0.name, added.project);

        let again = change_projects(&nook, adding(shop.path())).unwrap();
        assert_eq!(again.added.unwrap().how, How::Already);
        assert_eq!(again.projects.len(), 1);
    }

    #[test]
    fn something_that_is_not_a_repository_is_refused_and_the_list_stays() {
        let home = TempHome::new();
        let folder = home.path().join("code/notes");
        std::fs::create_dir_all(&folder).unwrap();

        let refused = change_projects(&nook(&home), adding(&folder)).unwrap_err();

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
        let first = change_projects(&nook, adding(api.path())).unwrap();
        let second = change_projects(&nook, adding(other.path())).unwrap();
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
        let done = change_projects(&nook, adding(shop.path())).unwrap();
        let project = done.projects[0].0.name.clone();

        let refused = change_projects(&nook, Work::Remove(project)).unwrap_err();

        assert!(refused.contains("daemon"), "{refused}");
        assert_eq!(Registry::load(&nook).unwrap().projects().count(), 1);
    }
}
