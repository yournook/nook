//! The examples of the messages for the lead of a project.

use crate::operation::{Message, Said};
use crate::protocol::samples::Samples;
use crate::protocol::{ClearedLead, Lead, LeadChange, LeadState, LeadStatus, Request, Response};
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
        changes: vec![change, unknown],
    };
    let cleared = ClearedLead {
        conversation: 2,
        said: lead.said.clone(),
        changes: lead.changes.clone(),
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
        ],
        responses: vec![
            Response::Lead(lead),
            Response::Leads { leads },
            Response::LeadCleared(cleared),
            Response::PromptAnswered {
                text: "You are the lead of the project \"app\".".to_owned(),
            },
        ],
        ..Samples::default()
    }
}
