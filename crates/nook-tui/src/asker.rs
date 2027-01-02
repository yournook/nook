//! Each request has a connection and a thread of its own, because stopping a task is answered only
//! once the task has ended.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Instant;

use anyhow::anyhow;
use nook_client::{Connection, Refusal, unexpected};
use nook_protocol::init::{Draft, Preset};
use nook_protocol::project::DisplayName;
use nook_protocol::protocol::{GroupKey, GroupName, Request, Response, ToGroup};
use nook_protocol::task::TaskId;
use nook_words::{said_by_daemon, say};

use crate::Message;
use crate::agree::AboutSync;
use crate::daemon::{Access, Accesses};
use crate::form::Purpose;
use crate::lead_talk::AboutLead;
use crate::machine::{MachineGroup, MachineId, ProjectKey};
use crate::project_form::{Change, Changed};

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Ask {
    pub(crate) want: Want,
    pub(crate) then: Then,
}

/// It names the machine of what it is about, which can be another one than the shown one.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Want {
    Daemon(MachineId, Box<Request>),
    Agents(ProjectKey),
    /// The one in the folder `first` is the first of them.
    Repositories {
        machine: MachineId,
        first: Option<PathBuf>,
    },
    /// The projects, once this is done to them.
    Projects(Work),
    /// The browser is that of the machine that the UI is on.
    Open(String),
}

/// `form` is the number of the dialog that asked, and `talk` that of the conversation.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Then {
    Agents {
        form: u64,
    },
    Plan {
        form: u64,
    },
    Issues {
        form: u64,
    },
    Repositories {
        form: u64,
    },
    Done {
        form: u64,
        project: ProjectKey,
        purpose: Purpose,
    },
    Project {
        form: u64,
        change: Change,
    },
    Started {
        project: ProjectKey,
        task: TaskId,
    },
    Finished {
        talk: u64,
    },
    Changes {
        talk: u64,
    },
    Lead(AboutLead),
    Sync(AboutSync),
    /// That reasons were looked at, of which nothing is said.
    Looked,
    /// That a note is settled, or open again, which its line shows.
    Settled,
    /// Nothing but what went wrong, which is said at the bottom.
    Tried,
}

impl Ask {
    pub(crate) fn daemon(machine: MachineId, request: Request, then: Then) -> Self {
        Self {
            want: Want::Daemon(machine, Box::new(request)),
            then,
        }
    }
}

/// The daemon decides what can be removed, and what a name and a repository are.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Work {
    Add(MachineId, PathBuf, File),
    /// Both are changed in one step.
    Arrange(ProjectKey, Option<DisplayName>, Option<ToGroup>),
    RenameGroup(MachineGroup, GroupName),
    RemoveGroup(MachineGroup),
    Remove(ProjectKey),
    Stop(ProjectKey, String),
    Start(ProjectKey),
}

/// What happens to the `nook.toml` of a repository that is added without one.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum File {
    /// The user sees it first, for these kinds of project or for those that Nook finds, and nothing
    /// is registered. A repository that needs none is registered.
    Show(Option<Vec<&'static Preset>>),
    Write(Draft),
    LeaveOut,
}

#[derive(Debug)]
pub(crate) struct Offer {
    pub(crate) folder: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) presets: Vec<&'static Preset>,
    pub(crate) draft: Draft,
}

impl Work {
    pub(crate) fn change(&self) -> Change {
        match self {
            Self::Add(machine, ..) => Change::Add(*machine),
            Self::Arrange(project, ..) => Change::Rename(project.clone()),
            Self::RenameGroup(group, _) => Change::RenameGroup(group.clone()),
            Self::RemoveGroup(group) => Change::RemoveGroup(group.clone()),
            Self::Remove(project) => Change::Remove(project.clone()),
            Self::Stop(project, _) => Change::Stop(project.clone()),
            Self::Start(project) => Change::Start(project.clone()),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) then: Then,
    pub(crate) got: Result<Got, String>,
}

#[derive(Debug)]
pub(crate) enum Got {
    Response(Response),
    Agents(Vec<String>),
    Repositories(Vec<PathBuf>),
    Projects(Changed),
    Offer(Offer),
    /// Nothing was done, because the task ran again since the user looked at it. It is at the run
    /// `last`, and `says` tells the user.
    RanAgain {
        says: String,
        last: u32,
    },
    Nothing,
}

impl Got {
    /// Whether it only says that what was asked for is done.
    pub(crate) fn is_done(&self) -> bool {
        matches!(
            self,
            Self::Nothing | Self::Response(Response::RefreshRequested | Response::Accounts(_))
        )
    }

    pub(crate) fn unexpected(self) -> String {
        match self {
            Self::Response(response) => said(unexpected(response)),
            Self::RanAgain { says, .. } => says,
            other => format!("nook got another answer than it asked for: {other:?}"),
        }
    }
}

impl Want {
    fn get(self, accesses: &Accesses) -> Result<Got, String> {
        let (machine, request) = match self {
            Self::Daemon(machine, request) => (machine, *request),
            Self::Agents(ProjectKey { machine, name }) => {
                (machine, Request::ListAgents { project: name })
            }
            Self::Repositories { machine, first } => (machine, Request::FindRepositories { first }),
            Self::Projects(work) => {
                let access = &accesses[&work.change().machine()];
                let _waiting = access.waits.begin(Instant::now());
                return change_projects(access, work).map_err(said);
            }
            Self::Open(url) => return open(&url).map(|()| Got::Nothing),
        };
        let access = &accesses[&machine];
        let _waiting = access.waits.begin(Instant::now());
        let response = { access.connect() }.and_then(|mut daemon| send(&mut daemon, &request));
        match response {
            Ok(Response::Agents { agents }) => Ok(Got::Agents(agents)),
            Ok(Response::Repositories { folders }) => Ok(Got::Repositories(folders)),
            Ok(other) => Ok(Got::Response(other)),
            Err(error) => match Refusal::ran_again(&error) {
                Some(last) => Ok(Got::RanAgain {
                    says: said(error),
                    last,
                }),
                None => Err(said(error)),
            },
        }
    }
}

pub(crate) fn serve(accesses: &Accesses, asks: &Receiver<Ask>, updates: &Sender<Message>) {
    for Ask { want, then } in asks {
        let (accesses, updates) = (accesses.clone(), updates.clone());
        thread::spawn(move || {
            let got = want.get(&accesses);
            // The UI may be gone.
            let _ = updates.send(Message::Answer(Answer { then, got }));
        });
    }
}

#[expect(clippy::needless_pass_by_value, reason = "it is used with map_err")]
fn said(error: anyhow::Error) -> String {
    said_by_daemon(&format!("{error:#}")).into_owned()
}

/// Reads the projects again, because a label changes when another project with the same name comes
/// or goes. If the user has to see a `nook.toml` first, it is the answer and nothing is done.
fn change_projects(access: &Access, work: Work) -> anyhow::Result<Got> {
    let mut daemon = access.connect()?;
    let request = match work {
        Work::Add(_, dir, file) => {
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
            project: project.name,
            name,
            group,
        },
        Work::RenameGroup(group, name) => Request::RenameGroup {
            group: GroupKey::Id(group.id),
            name,
        },
        Work::RemoveGroup(group) => Request::RemoveGroup {
            group: GroupKey::Id(group.id),
        },
        Work::Remove(project) => Request::RemoveProject {
            project: project.name,
        },
        Work::Stop(project, reason) => Request::StopProject {
            project: project.name,
            reason: Some(reason),
            now: false,
        },
        Work::Start(project) => Request::StartProject {
            project: project.name,
        },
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
        let why = said(error);
        anyhow!(say!(
            "It is done, but the list of projects could not be read: {why}",
            why
        ))
    })?;
    let projects = list.projects.into_iter();
    changed.projects = projects.map(|it| (it.project, it.label)).collect();
    changed.groups = list.groups;
    Ok(Got::Projects(changed))
}

/// `None` if the repository needs none. Without `chosen`, it is for the kinds of project that Nook
/// finds.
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

fn open(url: &str) -> Result<(), String> {
    // The address can come from the daemon, which may be on another machine. For another
    // kind of address, the program would open a file or start another program.
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(say!("This is not the address of a page: {url}", url));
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
        _ => Err(say!("No browser could be opened. The page is {url}", url)),
    }
}

fn send(daemon: &mut Connection, request: &Request) -> anyhow::Result<Response> {
    match daemon.request(request)? {
        error @ Response::Error { .. } => Err(unexpected(error)),
        response => Ok(response),
    }
}

#[cfg(test)]
mod tests;
