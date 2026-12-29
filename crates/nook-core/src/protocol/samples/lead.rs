//! The examples of the messages for the lead of a project.

use crate::operation::{Message, Said};
use crate::protocol::samples::Samples;
use crate::protocol::{
    AddedTask, AskedTask, ClearedLead, Lead, LeadChange, LeadState, LeadStatus, LeadTask, Request,
    Response,
};
use crate::task::{TaskId, TaskState};
use crate::terminal::TerminalSize;

/// A change that was compared, and one that could not be.
fn changes() -> [LeadChange; 2] {
    let change = LeadChange {
        number: 1,
        paths: vec!["notes/".to_owned(), "src/main.rs".to_owned()],
        more_paths: 7,
        not_compared: None,
        files: "/n/leads/app/conversations/2/changes/1/files".into(),
        repositories: Vec::new(),
        problems: Vec::new(),
        more_problems: 0,
    };
    let unknown = LeadChange {
        number: 2,
        paths: Vec::new(),
        more_paths: 0,
        not_compared: Some("git/ was gone".to_owned()),
        files: "/n/leads/app/conversations/2/changes/2/files".into(),
        repositories: vec![".git.kept".to_owned()],
        problems: vec!["Nook could not look at all of this.".to_owned()],
        more_problems: 3,
    };
    [change, unknown]
}

fn asks_for_a_task(project: Option<&str>) -> Request {
    Request::AddLeadTask {
        secret: "5ec7e7".to_owned(),
        task: AskedTask {
            call: "toolu_01A".to_owned(),
            project_name: project.map(str::to_owned),
            title: "Retry failed uploads".to_owned(),
            prompt: "Try each upload\nthree times.".to_owned(),
        },
    }
}

fn added() -> AddedTask {
    AddedTask {
        task: LeadTask {
            id: TaskId::new(24).unwrap(),
            project: "app".parse().unwrap(),
            label: "App".to_owned(),
            title: "Retry failed uploads".to_owned(),
            state: TaskState::Queued,
        },
        reason: "waiting for one of 1 slots".to_owned(),
    }
}

pub(crate) fn all() -> Samples {
    let project = || "app".parse().unwrap();
    let [change, unknown] = changes();
    let lead = Lead {
        conversation: 2,
        agent: "claude".to_owned(),
        branch: "main".to_owned(),
        commit: Some("9fceb02d0ae598e95dc970b74767f19372d61af8".to_owned()),
        is_running: true,
        still_runs: None,
        said: vec!["The program of the lead exited with code 1.".to_owned()],
        can_make_tasks: true,
        changes: vec![change, unknown],
        tasks: vec![added().task],
    };
    let cleared = ClearedLead {
        conversation: 2,
        said: lead.said.clone(),
        changes: lead.changes.clone(),
        tasks: lead.tasks.clone(),
    };
    let status = |state, lead, error: Option<&str>| LeadStatus {
        project: project(),
        label: "App".to_owned(),
        state,
        lead,
        cleared: vec![1],
        error: error.map(str::to_owned),
    };
    let left = Lead {
        is_running: false,
        still_runs: Some("its process group 4711 may still run".to_owned()),
        ..lead.clone()
    };
    let leads = vec![
        status(Some(LeadState::Waiting), Some(left), None),
        status(Some(LeadState::Working), Some(lead.clone()), None),
        status(Some(LeadState::Asking), Some(lead.clone()), None),
        status(Some(LeadState::Answered), Some(lead.clone()), None),
        status(Some(LeadState::Waiting), None, None),
        status(None, None, Some("could not read /n/leads/app/lead.json")),
    ];
    Samples {
        requests: vec![
            Request::ListLeads,
            Request::ClearLead { project: project() },
            Request::ReadLeadLog {
                project: project(),
                conversation: None,
            },
            Request::ReadLeadLog {
                project: project(),
                conversation: Some(1),
            },
            Request::StartLead { project: project() },
            Request::ShowLead { project: project() },
            Request::ListLeadTasks {
                project: project(),
                conversation: 2,
            },
            Request::AttachLead {
                project: project(),
                size: TerminalSize::DEFAULT,
            },
            Request::HearAgent {
                secret: "5ec7e7".to_owned(),
                message: Message {
                    session: Some("caca5620".to_owned()),
                    transcript: Some("/u/caca5620.jsonl".into()),
                    said: Said::Prompted,
                },
            },
            Request::HearAgent {
                secret: "5ec7e7".to_owned(),
                message: Message {
                    session: Some("caca5620".to_owned()),
                    transcript: None,
                    said: Said::Notifies { needs_answer: true },
                },
            },
            asks_for_a_task(None),
            asks_for_a_task(Some("app")),
        ],
        responses: vec![
            Response::Lead(lead),
            Response::Leads { leads },
            Response::LeadCleared(cleared),
            Response::LeadTaskAdded(added()),
            Response::LeadTasks {
                tasks: vec![added().task],
            },
            Response::PromptAnswered {
                text: "You are the lead of the project \"app\".".to_owned(),
            },
        ],
        ..Samples::default()
    }
}
