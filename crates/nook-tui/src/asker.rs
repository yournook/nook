//! The thread that asks the daemon to do something, and reads what a dialog offers.
//!
//! Each request has a connection and a thread of its own, because stopping a task is
//! answered only once the task has ended.

use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use anyhow::bail;
use nook_client::{Attempt, attempt, unexpected};
use nook_core::config::load_project;
use nook_core::issue::OpenIssues;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::Plan;
use nook_core::task::TaskId;

use crate::Message;
use crate::form::Purpose;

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
    /// Ask the daemon for the open issues of the repository of `project`.
    Issues { form: u64, project: ProjectName },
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
    /// Count the files that the agent of an open conversation has changed.
    Count { talk: u64, request: Request },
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
    Issues {
        form: u64,
        /// The issues, or what is missing.
        issues: Result<OpenIssues, String>,
    },
    Opened {
        /// What went wrong.
        result: Result<(), String>,
    },
    Started {
        project: ProjectName,
        task: TaskId,
        result: Result<(), String>,
    },
    Finished {
        talk: u64,
        result: Result<(), String>,
    },
    Counted {
        talk: u64,
        /// `None` if they could not be counted.
        files: Option<u64>,
    },
}

/// Does what `asks` asks for until the UI is gone.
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
                    result: send(&nook, &request)
                        .map(Box::new)
                        .map_err(|error| format!("{error:#}")),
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
                    plan: send(&nook, &Request::PlanPullRequest { project, task })
                        .and_then(|response| match response {
                            Response::PullRequestPlan(plan) => Ok(plan),
                            other => Err(unexpected(other)),
                        })
                        .map_err(|error| format!("{error:#}")),
                },
                Ask::Issues { form, project } => Answer::Issues {
                    form,
                    issues: send(&nook, &Request::ListIssues { project })
                        .and_then(|response| match response {
                            Response::OpenIssues(issues) => Ok(issues),
                            other => Err(unexpected(other)),
                        })
                        .map_err(|error| format!("{error:#}")),
                },
                Ask::Open { url } => Answer::Opened { result: open(&url) },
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
                Ask::Count { talk, request } => Answer::Counted {
                    talk,
                    files: match send(&nook, &request) {
                        Ok(Response::ChangesCounted { files }) => Some(files),
                        _ => None,
                    },
                },
            };
            // The UI may be gone.
            let _ = updates.send(Message::Answer(answer));
        });
    }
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
        Attempt::OtherVersion { .. } => bail!("the daemon runs another version of nook"),
    };
    match connection.request(request)? {
        error @ Response::Error { .. } => Err(unexpected(error)),
        response => Ok(response),
    }
}
