//! The thread that asks the daemon to do something, and for what a dialog offers.
//!
//! Each request has a connection and a thread of its own, because stopping a task is
//! answered only once the task has ended.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Instant;

use anyhow::{Context, anyhow};
use nook_client::{Connection, unexpected};
use nook_core::init::{Draft, Preset};
use nook_core::project::{DisplayName, ProjectName};
use nook_core::protocol::{GroupId, GroupKey, GroupName, LeadKey, Request, Response, ToGroup};
use nook_core::task::TaskId;

use crate::Message;
use crate::agree::AboutSync;
use crate::behind::AboutBehind;
use crate::daemon::Access;
use crate::form::Purpose;
use crate::kept::{READ_LIMIT, Screened};
use crate::lead_talk::AboutLead;
use crate::may_form::MayChange;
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
    /// What was on the screen in the conversation with this number.
    LeadLog(LeadKey, u32),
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
    /// The tasks behind another one, or what became of them.
    Behind(AboutBehind),
    /// What became of the projects that the dialog changed.
    Project { form: u64, change: Change },
    /// What the lead may do, for the dialog of its project or group.
    LeadMay { form: u64 },
    /// Whether a conversation about `task` has begun.
    Started { project: ProjectName, task: TaskId },
    /// Whether the session of a conversation ends.
    Finished { talk: u64 },
    /// What the agent of a conversation has changed.
    Changes { talk: u64 },
    /// Something about the lead of a project or a group.
    Lead(AboutLead),
    /// The conversations that are over, for the list of the closed tasks with this number, or what
    /// was said in one, for the window with this number.
    Kept { number: u64 },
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
    /// Say what a lead may do without being asked, and then do the rest that was asked for with it.
    LetLead {
        lead: LeadKey,
        may: MayChange,
        then: Option<Box<Work>>,
    },
    /// Remove a group, and none of its projects.
    RemoveGroup(GroupId),
    /// Make nook forget a project, if the daemon allows it.
    Remove(ProjectName),
    /// Keep everything from starting in a project, for the reason that the user wrote.
    Stop(ProjectName, String),
    /// Start a stopped project again.
    Start(ProjectName),
    /// Let Nook retry the tasks of a project by itself again.
    AllowRetries(ProjectName),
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
            Self::LetLead { lead, .. } => match lead {
                LeadKey::Project(project) => Change::Rename(project.clone()),
                LeadKey::Group(group) => Change::RenameGroup(group.clone()),
            },
            Self::RemoveGroup(group) => Change::RemoveGroup(group.clone()),
            Self::Remove(project) => Change::Remove(project.clone()),
            Self::Stop(project, _) => Change::Stop(project.clone()),
            Self::Start(project) => Change::Start(project.clone()),
            Self::AllowRetries(project) => Change::AllowRetries(project.clone()),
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
    /// What the program of a lead has printed.
    Recorded(Vec<u8>),
    /// The text of that, or why Nook cannot make it from what the daemon has.
    LeadLog(Result<Screened, &'static str>),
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
            Self::LeadLog(lead, number) => {
                let log = read_log(access, lead, number).map_err(said)?;
                return Ok(Got::Recorded(log));
            }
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
            // That can take a while, and the daemon has nothing to do with it.
            let got = match got {
                Ok(Got::Recorded(log)) => Ok(Got::LeadLog(Screened::read(&log, READ_LIMIT))),
                got => got,
            };
            // The UI may be gone.
            let _ = updates.send(Message::Answer(Answer { then, got }));
        });
    }
}

/// Everything that the program of `lead` printed in the conversation with this `number`.
fn read_log(access: &Access, lead: LeadKey, number: u32) -> anyhow::Result<Vec<u8>> {
    let mut daemon = access.connect()?;
    let mut log = Vec::new();
    let mut reader = daemon.read_lead_log(lead, Some(number))?;
    { reader.read_to_end(&mut log) }.context("could not read all of it from the daemon")?;
    Ok(log)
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
    let Work::LetLead { lead, may, then } = work else {
        return do_work(&mut daemon, work);
    };
    // It is first, because asking for it again changes nothing if the rest is refused.
    let request = Request::LetLead {
        lead,
        issues: may.issues,
        small_things: may.small_things,
    };
    let now = match send(&mut daemon, &request)? {
        Response::LeadMay(now) => now,
        other => return Err(unexpected(other)),
    };
    let rest = match then {
        Some(work) => do_work(&mut daemon, *work),
        None => read_projects(&mut daemon, Changed::default()),
    };
    match rest.context("What the lead may do is saved. After that")? {
        Got::Projects(changed) => Ok(Got::Projects(Changed {
            lead_may: Some(now),
            ..changed
        })),
        other => Err(anyhow!(other.unexpected())),
    }
}

fn do_work(daemon: &mut Connection, work: Work) -> anyhow::Result<Got> {
    let request = match work {
        Work::LetLead { .. } => return Err(anyhow!("this is not asked for after something else")),
        Work::Add(dir, file) => {
            let nook_toml = match file {
                File::Show(presets) => {
                    if let Some(offer) = offer(daemon, &dir, presets.as_deref())? {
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
        Work::AllowRetries(project) => Request::AllowRetries { project },
    };
    let mut changed = Changed::default();
    match (&request, send(daemon, &request)?) {
        (Request::AddProject { .. }, Response::ProjectAdded(added)) => changed.added = Some(added),
        (Request::ArrangeProject { name, group, .. }, Response::ProjectArranged(arranged)) => {
            changed.is_renamed = name.is_some();
            changed.is_regrouped = group.is_some();
            changed.removed_group = arranged.removed_group;
        }
        (Request::RemoveProject { .. }, Response::ProjectRemoved { removed_group }) => {
            changed.removed_group = removed_group;
        }
        (Request::RenameGroup { .. }, Response::GroupChanged(_)) => changed.is_renamed = true,
        (Request::RemoveGroup { .. }, Response::GroupChanged(_))
        | (Request::StopProject { .. }, Response::ProjectStop { stop: Some(_) })
        | (Request::StartProject { .. }, Response::ProjectStop { stop: None })
        | (Request::AllowRetries { .. }, Response::RetryStop { stop: None }) => {}
        (_, other) => return Err(unexpected(other)),
    }
    read_projects(daemon, changed)
}

/// `changed` with the projects as they are now.
fn read_projects(daemon: &mut Connection, mut changed: Changed) -> anyhow::Result<Got> {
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
mod tests;
