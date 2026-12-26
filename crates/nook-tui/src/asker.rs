//! The thread that asks the daemon to do something, and for what a dialog offers.
//!
//! Each request has a connection and a thread of its own, because stopping a task is
//! answered only once the task has ended.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Instant;

use anyhow::anyhow;
use nook_client::{Connection, unexpected};
use nook_core::init::{Draft, Preset};
use nook_core::project::{DisplayName, ProjectName};
use nook_core::protocol::{GroupId, GroupKey, GroupName, Request, Response, ToGroup};
use nook_core::task::TaskId;

use crate::Message;
use crate::agree::AboutSync;
use crate::behind::AboutBehind;
use crate::daemon::Access;
use crate::form::Purpose;
use crate::project_form::{Change, Changed};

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
    /// The Git repositories that can be added as projects. The one in the folder `first`
    /// is the first of them.
    Repositories { first: Option<PathBuf> },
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
    /// What the worktrees of the project take on the disk.
    Disk { form: u64 },
    /// What the worktree of a task takes on the disk now, for its open details.
    DiskOf { project: ProjectName, task: TaskId },
    /// What became of what the dialog had the daemon do for `purpose`.
    Done {
        form: u64,
        project: ProjectName,
        purpose: Purpose,
    },
    /// The tasks behind another one, or what became of them.
    Behind(AboutBehind),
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

/// What is done to the projects. The daemon decides what can be removed, and what a name and
/// a repository are.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Work {
    /// Register the repository that has this folder.
    Add(PathBuf, File),
    /// Change the name that is shown for a project, the group that it is in, or both in one
    /// step.
    Arrange(ProjectName, Option<DisplayName>, Option<ToGroup>),
    RenameGroup(GroupId, GroupName),
    /// Remove a group, and none of its projects.
    RemoveGroup(GroupId),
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
            Self::Arrange(project, ..) => Change::Rename(project.clone()),
            Self::RenameGroup(group, _) => Change::RenameGroup(group.clone()),
            Self::RemoveGroup(group) => Change::RemoveGroup(group.clone()),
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
    /// Whether it only says that what was asked for is done. What the daemon says next shows
    /// what became of it.
    pub(crate) fn is_done(&self) -> bool {
        matches!(
            self,
            Self::Nothing | Self::Response(Response::RefreshRequested | Response::Accounts(_))
        )
    }

    /// Why this is not what was asked for.
    pub(crate) fn unexpected(self) -> String {
        match self {
            Self::Response(response) => unexpected(response).to_string(),
            other => format!("Nook got another answer than it asked for: {other:?}"),
        }
    }
}

impl Want {
    fn get(self, access: &Access) -> Result<Got, String> {
        let request = match self {
            Self::Daemon(request) => *request,
            Self::Agents(project) => Request::ListAgents { project },
            Self::Repositories { first } => Request::FindRepositories { first },
            Self::Projects(work) => return change_projects(access, work).map_err(said),
            Self::Open(url) => return open(&url).map(|()| Got::Nothing),
        };
        let response = { access.connect() }.and_then(|mut daemon| send(&mut daemon, &request));
        Ok(match response.map_err(said)? {
            Response::Agents { agents } => Got::Agents(agents),
            Response::Repositories { folders } => Got::Repositories(folders),
            other => Got::Response(other),
        })
    }
}

/// Does what `asks` asks for until the UI is gone.
pub(crate) fn serve(access: &Access, asks: &Receiver<Ask>, updates: &Sender<Message>) {
    for Ask { want, then } in asks {
        let (access, updates) = (access.clone(), updates.clone());
        thread::spawn(move || {
            // A page is not the business of the daemon.
            let asks_the_daemon = !matches!(want, Want::Open(_));
            let waiting = asks_the_daemon.then(|| access.waits.begin(Instant::now()));
            let got = want.get(&access);
            drop(waiting);
            // The UI may be gone.
            let _ = updates.send(Message::Answer(Answer { then, got }));
        });
    }
}

/// Why something failed, with what caused it.
#[expect(clippy::needless_pass_by_value, reason = "it is used with map_err")]
fn said(error: anyhow::Error) -> String {
    format!("{error:#}")
}

/// Does `work`, and reads the projects again, because a label changes when another
/// project with the same name comes or goes. If the user has to see a `nook.toml` first, it
/// is the answer and nothing is done.
fn change_projects(access: &Access, work: Work) -> anyhow::Result<Got> {
    let mut daemon = access.connect()?;
    let request = match work {
        Work::Add(dir, file) => {
            let nook_toml = match file {
                File::Show(presets) => {
                    if let Some(offer) = offer(&mut daemon, &dir, presets.as_deref())? {
                        return Ok(Got::Offer(offer));
                    }
                    None
                }
                File::Write(draft) => Some(draft),
                File::LeaveOut => None,
            };
            Request::AddProject { dir, nook_toml }
        }
        Work::Arrange(project, name, group) => Request::ArrangeProject {
            project,
            name,
            group,
        },
        Work::RenameGroup(group, name) => Request::RenameGroup {
            group: GroupKey::Id(group),
            name,
        },
        Work::RemoveGroup(group) => Request::RemoveGroup {
            group: GroupKey::Id(group),
        },
        Work::Remove(project) => Request::RemoveProject { project },
        Work::Stop(project, reason) => Request::StopProject {
            project,
            reason: Some(reason),
            now: false,
        },
        Work::Start(project) => Request::StartProject { project },
    };
    let mut changed = Changed::default();
    match (&request, send(&mut daemon, &request)?) {
        (Request::AddProject { .. }, Response::ProjectAdded(added)) => changed.added = Some(added),
        (Request::ArrangeProject { name, group, .. }, Response::ProjectArranged(arranged)) => {
            changed.is_renamed = name.is_some();
            changed.is_regrouped = group.is_some();
            changed.removed_group = arranged.removed_group;
        }
        (Request::RemoveProject { .. }, Response::ProjectRemoved { removed_group }) => {
            changed.removed_group = removed_group;
        }
        (Request::RenameGroup { .. } | Request::RemoveGroup { .. }, Response::GroupChanged(_))
        | (Request::StopProject { .. }, Response::ProjectStop { stop: Some(_) })
        | (Request::StartProject { .. }, Response::ProjectStop { stop: None }) => {}
        (_, other) => return Err(unexpected(other)),
    }
    let list = daemon.projects(None).map_err(|error| {
        anyhow!("It is done, but the list of projects could not be read: {error:#}")
    })?;
    let projects = list.projects.into_iter();
    changed.projects = projects.map(|it| (it.project, it.label)).collect();
    changed.groups = list.groups;
    Ok(Got::Projects(changed))
}

/// The `nook.toml` for the repository in `folder`, or `None` if it needs none. It is for
/// `chosen`, or else for the kinds of project that Nook finds.
fn offer(
    daemon: &mut Connection,
    folder: &Path,
    chosen: Option<&[&'static Preset]>,
) -> anyhow::Result<Option<Offer>> {
    let names = |presets: &[&Preset]| presets.iter().map(|it| it.name.to_owned()).collect();
    let request = Request::ProposeProject {
        dir: folder.to_owned(),
        presets: chosen.map(names),
    };
    let file = match send(daemon, &request)? {
        Response::ProjectProposed { file } => file,
        other => return Err(unexpected(other)),
    };
    let offer = file.map(|file| {
        let presets = file.presets.iter().map(|name| Preset::named(name));
        Ok(Offer {
            folder: folder.to_owned(),
            path: file.path,
            presets: presets.collect::<Result<_, _>>()?,
            draft: file.draft,
        })
    });
    offer.transpose()
}

/// Opens `url` with the program that this machine has for it.
fn open(url: &str) -> Result<(), String> {
    // The address can come from the daemon, which may be on another machine. For another
    // kind of address, the program would open a file or start another program.
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(format!("This is not the address of a page: {url}"));
    }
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

/// The answer to `request`, if that is not an error.
fn send(daemon: &mut Connection, request: &Request) -> anyhow::Result<Response> {
    match daemon.request(request)? {
        error @ Response::Error { .. } => Err(unexpected(error)),
        response => Ok(response),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::{Duration, Instant};

    use nook_core::init::{Draft, NookToml, Preset};
    use nook_core::paths::NookDir;
    use nook_core::protocol::{
        AddedProject, ArrangedProject, ChangedGroup, ErrorCode, HowAdded, ListedProject, Place,
        ProjectGroup, ProjectList, ProposedFile, Request, Response, ToGroup,
    };
    use nook_core::stop::{Stop, StoppedBy};
    use nook_test_support::TempHome;

    use super::{Ask, File, Got, Then, Want, Work, open, serve};
    use crate::Message;
    use crate::daemon::Access;
    use crate::fixtures::{FakeDaemon, name, now, project};

    fn draft() -> Draft {
        Draft {
            text: "# A file\n".to_owned(),
            has_gate: false,
            copied: Vec::new(),
        }
    }

    /// The group that the project `shop` is in.
    fn all() -> ProjectGroup {
        ProjectGroup {
            id: "group-1".parse().unwrap(),
            name: "All".parse().unwrap(),
            projects: vec![name("shop")],
        }
    }

    /// What a daemon says that has the project `shop` and does everything that it is asked.
    fn agree(request: &Request) -> Response {
        let listed = || ListedProject {
            project: project("shop"),
            label: "Shop".to_owned(),
        };
        match request {
            Request::ListAgents { .. } => Response::Agents {
                agents: vec!["claude".to_owned()],
            },
            Request::FindRepositories { first } => Response::Repositories {
                folders: first.iter().cloned().collect(),
            },
            Request::ProposeProject { presets, .. } => Response::ProjectProposed {
                file: Some(ProposedFile {
                    path: "/code/shop/nook.toml".into(),
                    presets: presets.clone().unwrap_or(vec!["go".to_owned()]),
                    draft: draft(),
                }),
            },
            Request::AddProject { .. } => Response::ProjectAdded(AddedProject {
                project: name("shop"),
                how: HowAdded::New,
                nook_toml: Ok(NookToml::NotNeeded),
                kind_hints: Vec::new(),
            }),
            Request::ArrangeProject { .. } => Response::ProjectArranged(ArrangedProject {
                listed: listed(),
                group: None,
                removed_group: Some("Old".parse().unwrap()),
            }),
            Request::RenameGroup { .. } | Request::RemoveGroup { .. } => {
                Response::GroupChanged(ChangedGroup {
                    group: all(),
                    old_name: None,
                    removed_groups: Vec::new(),
                })
            }
            Request::RemoveProject { .. } => Response::ProjectRemoved {
                removed_group: Some("Old".parse().unwrap()),
            },
            Request::StopProject { reason, .. } => Response::ProjectStop {
                stop: Some(Stop {
                    by: StoppedBy::User,
                    reason: reason.clone(),
                    at: now(),
                }),
            },
            Request::StartProject { .. } => Response::ProjectStop { stop: None },
            Request::ListProjects { dir: None } => Response::Projects(ProjectList {
                projects: vec![listed()],
                groups: vec![all()],
                place: Place::Elsewhere,
                home: None,
            }),
            other => panic!("{other:?} is not for the asker"),
        }
    }

    /// What comes of `want` with a daemon that says what `answer` gives, and what it was
    /// asked.
    fn get(
        want: Want,
        answer: impl Fn(&Request) -> Response + Send + 'static,
    ) -> (Result<Got, String>, Vec<Request>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let requests = Arc::clone(&asked);
        let daemon = FakeDaemon::start(move |request| {
            let response = answer(&request);
            requests.lock().unwrap().push(request);
            Some(response)
        });
        let got = want.get(&daemon.access);
        let asked = asked.lock().unwrap().clone();
        (got, asked)
    }

    fn adding(file: File) -> Want {
        Want::Projects(Work::Add("/code/shop".into(), file))
    }

    #[test]
    fn a_request_counts_as_waiting_until_its_answer_is_there() {
        let (came, comes) = mpsc::channel();
        let (go, goes) = mpsc::channel::<()>();
        let daemon = FakeDaemon::start(move |_| {
            came.send(()).unwrap();
            goes.recv().unwrap();
            Some(Response::Pong)
        });
        let access = daemon.access.clone();
        let waits = access.waits.clone();
        let (ask, asks) = mpsc::channel();
        let (sender, told) = mpsc::channel();
        thread::spawn(move || serve(&access, &asks, &sender));
        ask.send(Ask::daemon(Request::Ping, Then::Tried)).unwrap();
        comes.recv().unwrap();
        let later = || Instant::now() + Duration::from_secs(60);
        assert!(waits.notable(later()).is_some());

        go.send(()).unwrap();
        assert!(matches!(told.recv().unwrap(), Message::Answer(_)));
        assert!(waits.notable(later()).is_none());
    }

    #[test]
    fn what_a_dialog_offers_comes_from_the_daemon() {
        let (agents, _) = get(Want::Agents(name("shop")), agree);
        assert!(matches!(agents, Ok(Got::Agents(agents)) if agents == ["claude"]));

        let first = Some("/code/blog".into());
        let (found, _) = get(Want::Repositories { first }, agree);
        let Ok(Got::Repositories(found)) = found else {
            panic!("{found:?}");
        };
        assert_eq!(found, [std::path::Path::new("/code/blog")]);
    }

    #[test]
    fn the_list_is_read_again_after_each_change() {
        let shop = || name("shop");
        for work in [
            Work::Add("/code/shop".into(), File::LeaveOut),
            Work::Add("/code/shop".into(), File::Write(draft())),
            Work::Arrange(shop(), Some("Shop".parse().unwrap()), None),
            Work::Arrange(shop(), None, Some(ToGroup::None)),
            Work::RenameGroup(all().id, "All".parse().unwrap()),
            Work::RemoveGroup(all().id),
            Work::Remove(shop()),
            Work::Stop(shop(), "why".to_owned()),
            Work::Start(shop()),
        ] {
            let adds = matches!(work, Work::Add(..));
            let renames = matches!(work, Work::Arrange(_, Some(_), _));
            let regroups = matches!(work, Work::Arrange(_, _, Some(_)));
            let leaves = renames || regroups || matches!(work, Work::Remove(_));
            let writes = matches!(work, Work::Add(_, File::Write(_)));
            let (got, asked) = get(Want::Projects(work.clone()), agree);
            let Ok(Got::Projects(changed)) = got else {
                panic!("{work:?}: {got:?}");
            };
            assert_eq!(changed.projects, [(project("shop"), "Shop".to_owned())]);
            assert_eq!(changed.groups, [all()]);
            assert_eq!(changed.added.is_some(), adds, "{work:?}");
            let what = (changed.is_renamed, changed.is_regrouped);
            assert_eq!(what, (renames, regroups), "{work:?}");
            assert_eq!(changed.removed_group.is_some(), leaves, "{work:?}");
            assert_eq!(asked.len(), 2, "{asked:?}");
            if let Request::AddProject { nook_toml, .. } = &asked[0] {
                assert_eq!(nook_toml.is_some(), writes, "{work:?}");
            }

            // A daemon that says anything else has not done it.
            let (got, _) = get(Want::Projects(work.clone()), |_| Response::Pong);
            assert!(got.is_err(), "{work:?}");
        }
        // The answer to a start is not that to a stop.
        let work = Work::Stop(shop(), "why".to_owned());
        let (got, _) = get(Want::Projects(work), |_| Response::ProjectStop {
            stop: None,
        });
        assert!(got.is_err());
    }

    #[test]
    fn a_file_is_shown_before_the_project_is_added() {
        let rust = vec![Preset::named("rust").unwrap()];
        for (presets, expected) in [(None, "go"), (Some(rust), "rust")] {
            let (got, asked) = get(adding(File::Show(presets)), agree);
            let Ok(Got::Offer(offer)) = got else {
                panic!("{got:?}");
            };
            let names: Vec<_> = offer.presets.iter().map(|it| it.name).collect();
            assert_eq!(names, [expected]);
            assert_eq!(asked.len(), 1, "nothing is added: {asked:?}");
        }

        // A repository that needs no file is added at once.
        let (got, _) = get(adding(File::Show(None)), |request| match request {
            Request::ProposeProject { .. } => Response::ProjectProposed { file: None },
            request => agree(request),
        });
        assert!(matches!(got, Ok(Got::Projects(it)) if it.added.is_some()));
    }

    #[test]
    fn what_goes_wrong_is_said() {
        let refuse = |_: &Request| Response::error(ErrorCode::RequestFailed, "it is busy");
        for want in [
            Want::Agents(name("shop")),
            adding(File::Show(None)),
            Want::Projects(Work::Remove(name("shop"))),
        ] {
            let (got, _) = get(want.clone(), refuse);
            assert_eq!(got.unwrap_err(), "it is busy");

            let home = TempHome::new();
            let access = Access::new(NookDir::new(home.nook_dir()));
            let error = want.get(&access).unwrap_err();
            assert_eq!(error, "the daemon does not run");
        }
        let (got, _) = get(adding(File::LeaveOut), |request| match request {
            Request::ListProjects { .. } => Response::error(ErrorCode::RequestFailed, "no list"),
            request => agree(request),
        });
        let error = got.unwrap_err();
        assert!(error.starts_with("It is done, but"), "{error}");
        assert!(error.ends_with("no list"), "{error}");
    }

    /// Each further handshake could stop a daemon that somebody has started since.
    #[test]
    fn nothing_that_the_user_asks_for_connects_to_a_daemon_of_another_version_again() {
        let daemon = FakeDaemon::of_another_version();
        let shop = || name("shop");
        for want in [
            Want::Repositories { first: None },
            Want::Agents(shop()),
            adding(File::Show(None)),
            adding(File::LeaveOut),
            Want::Projects(Work::RemoveGroup(all().id)),
            Want::Projects(Work::Remove(shop())),
            Want::Daemon(Box::new(Request::ListProjects { dir: None })),
        ] {
            let error = want.clone().get(&daemon.access.clone()).unwrap_err();
            let said = "nook was updated and the daemon runs another version; leave and open \
                        nook again";
            assert_eq!(error, said, "{want:?}");
            assert_eq!(daemon.connections(), 1, "{want:?}");
        }
    }

    #[test]
    fn only_the_address_of_a_page_is_opened() {
        for url in ["/etc/passwd", "file:///etc/passwd", "-a", "ssh://host", ""] {
            let error = open(url).unwrap_err();
            assert_eq!(error, format!("This is not the address of a page: {url}"));
        }
    }
}
