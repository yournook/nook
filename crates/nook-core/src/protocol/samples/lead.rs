//! The examples of the messages for the lead of a project and that of a group.

use std::time::{Duration, UNIX_EPOCH};

use crate::operation::{Message, Said};
use crate::project::lead_may::{FromIssues, LeadMay};
use crate::protocol::samples::Samples;
use crate::protocol::samples::issue::sample_issue;
use crate::protocol::{
    AddedTask, AskedIssues, AskedPlan, AskedStep, AskedStepKind, AskedStopped, AskedSuggestion,
    AskedTask, ClearedLead, Lead, LeadChange, LeadCopy, LeadDid, LeadEnd, LeadKey, LeadPlan,
    LeadState, LeadStatus, LeadTask, LeftIssue, PlanState, Request, Response, SuggestedTask,
};
use crate::queue::Priority;
use crate::reach::Reached;
use crate::task::{TaskId, TaskState};
use crate::terminal::TerminalSize;

/// A change that was compared, and one that could not be.
fn changes() -> [LeadChange; 2] {
    let change = LeadChange {
        number: 1,
        label: Some("App".to_owned()),
        paths: vec!["notes/".to_owned(), "src/main.rs".to_owned()],
        more_paths: 7,
        not_compared: None,
        files: "/n/leads/projects/app/conversations/2/changes/1/files".into(),
        repositories: Vec::new(),
        problems: Vec::new(),
        more_problems: 0,
    };
    let unknown = LeadChange {
        number: 2,
        label: None,
        paths: Vec::new(),
        more_paths: 0,
        not_compared: Some("git/ was gone".to_owned()),
        files: "/n/leads/projects/app/conversations/2/changes/2/files".into(),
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

const PLAN: &str = "[[task]]\nname = \"table\"\ntitle = \"Add a table\"\nprompt = \"Add it.\"\n";

fn drafts_a_plan(project: Option<&str>) -> Request {
    Request::DraftLeadPlan {
        secret: "5ec7e7".to_owned(),
        plan: AskedPlan {
            call: "toolu_01B".to_owned(),
            project_name: project.map(str::to_owned),
            toml: PLAN.to_owned(),
        },
    }
}

fn reads_issues(project: Option<&str>, after: Option<u64>) -> Request {
    Request::ReadLeadIssues {
        secret: "5ec7e7".to_owned(),
        issues: AskedIssues {
            project_name: project.map(str::to_owned),
            after,
        },
    }
}

fn suggests_tasks(project: Option<&str>) -> Request {
    let task = |issue, after, after_tasks, priority| SuggestedTask {
        issue,
        title: "Retry failed uploads".to_owned(),
        prompt: "Try each upload three times.".to_owned(),
        goal: "No upload is lost.".to_owned(),
        done_when: "A test shows it.".to_owned(),
        reason: "Nothing blocks it.".to_owned(),
        after,
        after_tasks,
        priority,
    };
    let on = TaskId::new(24).unwrap();
    Request::SuggestLeadTasks {
        secret: "5ec7e7".to_owned(),
        list: AskedSuggestion {
            call: "toolu_01C".to_owned(),
            project_name: project.map(str::to_owned),
            tasks: vec![
                task(52, Vec::new(), Vec::new(), Priority::Normal),
                task(54, vec![52], vec![on], Priority::Urgent),
            ],
            left_out: [(53, false), (55, true)]
                .map(|(issue, no_room)| LeftIssue {
                    issue,
                    reason: "it does not say when it is done".to_owned(),
                    no_room,
                })
                .to_vec(),
        },
    }
}

fn reads_stopped(project: Option<&str>, task: Option<u64>) -> Request {
    Request::ReadStoppedTasks {
        secret: "5ec7e7".to_owned(),
        stopped: AskedStopped {
            project_name: project.map(str::to_owned),
            task: task.map(|id| TaskId::new(id).unwrap()),
        },
    }
}

/// Each step, and a task that is left to the person.
fn takes_steps() -> impl Iterator<Item = Request> {
    let steps = [
        (AskedStepKind::Retry, None),
        (AskedStepKind::Fix, Some("The line is too long.")),
        (AskedStepKind::Update, None),
        (AskedStepKind::Leave, None),
    ];
    steps
        .into_iter()
        .map(|(step, text)| Request::TakeSmallStep {
            secret: "5ec7e7".to_owned(),
            step: AskedStep {
                call: "toolu_01D".to_owned(),
                project_name: text.map(|_| "app".to_owned()),
                task: TaskId::new(18).unwrap(),
                step,
                reason: "the lint gate failed".to_owned(),
                text: text.map(str::to_owned),
            },
        })
}

/// A plan in each state.
fn plans() -> impl Iterator<Item = Response> {
    let tasks = [24, 25].map(|id| TaskId::new(id).unwrap()).to_vec();
    let states = [
        PlanState::Open,
        PlanState::TurnedDown,
        PlanState::Replaced { by: 3 },
        PlanState::Added { tasks },
    ];
    states.into_iter().map(|state| {
        Response::LeadPlan(LeadPlan {
            conversation: 2,
            number: 1,
            project: "app".parse().unwrap(),
            label: "App".to_owned(),
            toml: PLAN.to_owned(),
            state,
            command: "nook lead plan 1 --conversation 2".to_owned(),
            limits: vec!["Add a table: its agent reads only its own project".to_owned()],
        })
    })
}

/// What a lead may do without being asked, with both parts on and off.
fn may() -> [Response; 2] {
    let all = LeadMay {
        issues: FromIssues::Add,
        small_things: true,
    };
    [all, LeadMay::default()].map(Response::LeadMay)
}

fn reads(name: &str, label: &str) -> Reached {
    Reached {
        name: name.parse().unwrap(),
        label: label.to_owned(),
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

fn did(is_new: bool) -> LeadDid {
    LeadDid {
        at: UNIX_EPOCH + Duration::from_secs(1_700_000_060),
        text: "left out #53: it does not say when it is done".to_owned(),
        is_new,
    }
}

fn project() -> LeadKey {
    LeadKey::Project("app".parse().unwrap())
}

fn group() -> LeadKey {
    LeadKey::Group("shop-1".parse().unwrap())
}

/// A copy that can be read, and one that cannot.
fn copies() -> [LeadCopy; 2] {
    let copy = LeadCopy {
        project: "app".parse().unwrap(),
        label: "App".to_owned(),
        branch: "main".to_owned(),
        commit: Some("9fceb02d0ae598e95dc970b74767f19372d61af8".to_owned()),
        why: None,
    };
    let missing = LeadCopy {
        project: "api".parse().unwrap(),
        label: "api".to_owned(),
        branch: String::new(),
        commit: None,
        why: Some("The lead cannot read it now: /c/api is gone.".to_owned()),
    };
    [copy, missing]
}

const SUGGESTS: LeadMay = LeadMay {
    issues: FromIssues::Suggest,
    small_things: false,
};

pub(crate) fn all() -> Samples {
    let [change, unknown] = changes();
    let [copy, missing] = copies();
    let lead = Lead {
        conversation: 2,
        agent: "claude".to_owned(),
        copies: vec![copy.clone()],
        is_running: true,
        still_runs: None,
        said: vec!["The program of the lead exited with code 1.".to_owned()],
        plans: vec!["The lead has drafted plan 1.".to_owned()],
        can_make_tasks: true,
        changes: vec![change, unknown],
        tasks: vec![added().task],
        may: SUGGESTS,
        did: [false, true].map(did).to_vec(),
    };
    let cleared = ClearedLead {
        conversation: 2,
        said: lead.said.clone(),
        changes: lead.changes.clone(),
        tasks: lead.tasks.clone(),
        did: vec![did(true)],
    };
    let status = |state, lead, error: Option<&str>| LeadStatus {
        of: project(),
        label: "App".to_owned(),
        reads: vec![reads("app", "App")],
        state,
        lead,
        plans: Vec::new(),
        cleared: vec![1],
        ends: vec![LeadEnd {
            conversation: 1,
            ended_at: UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        }],
        error: error.map(str::to_owned),
    };
    let left = Lead {
        is_running: false,
        still_runs: Some("its process group 4711 may still run".to_owned()),
        ..lead.clone()
    };
    let of_group = Lead {
        copies: vec![copy, missing],
        ..lead.clone()
    };
    let of_group = LeadStatus {
        of: group(),
        label: "Shop".to_owned(),
        reads: vec![reads("app", "App"), reads("api", "api")],
        ..status(Some(LeadState::Working), Some(of_group), None)
    };
    let leads = vec![
        status(Some(LeadState::Waiting), Some(left), None),
        status(Some(LeadState::Working), Some(lead.clone()), None),
        status(Some(LeadState::Asking), Some(lead.clone()), None),
        status(Some(LeadState::Answered), Some(lead.clone()), None),
        LeadStatus {
            plans: lead.plans.clone(),
            ..status(Some(LeadState::Waiting), None, None)
        },
        status(
            None,
            None,
            Some("could not read /n/leads/projects/app/lead.json"),
        ),
        of_group,
    ];
    let mut responses = vec![
        Response::Lead(lead),
        Response::Leads { leads },
        Response::LeadCleared(cleared),
        Response::LeadTaskAdded(added()),
        Response::LeadTasks {
            tasks: vec![added().task],
            unread: vec!["api: could not open the database".to_owned()],
        },
        Response::PromptAnswered {
            text: "You are the lead of the project \"app\".".to_owned(),
        },
        Response::LeadAnswered {
            text: "The list is kept.".to_owned(),
        },
    ];
    responses.extend(may().into_iter().chain(plans()));
    responses.extend(crate::lead::event::samples::all());
    Samples {
        requests: requests(),
        responses,
        ..Samples::default()
    }
}

fn requests() -> Vec<Request> {
    let mut requests = vec![
        Request::ListLeads,
        Request::HearAgent {
            secret: "5ec7e7".to_owned(),
            message: Message {
                session: Some("caca5620".to_owned()),
                transcript: Some("/u/caca5620.jsonl".into()),
                text: Some("1 3".to_owned()),
                said: Said::Prompted,
            },
        },
        Request::HearAgent {
            secret: "5ec7e7".to_owned(),
            message: Message {
                session: Some("caca5620".to_owned()),
                transcript: None,
                text: None,
                said: Said::Notifies { needs_answer: true },
            },
        },
        asks_for_a_task(None),
        asks_for_a_task(Some("app")),
        drafts_a_plan(None),
        drafts_a_plan(Some("app")),
        reads_issues(None, None),
        reads_issues(Some("app"), Some(52)),
        suggests_tasks(None),
        suggests_tasks(Some("app")),
        reads_stopped(None, None),
        reads_stopped(Some("app"), Some(18)),
    ];
    requests.extend(takes_steps());
    for lead in [project(), group()] {
        requests.extend([
            Request::ClearLead { lead: lead.clone() },
            Request::ReadLeadLog {
                lead: lead.clone(),
                conversation: None,
            },
            Request::ReadLeadLog {
                lead: lead.clone(),
                conversation: Some(1),
            },
            Request::StartLead { lead: lead.clone() },
            Request::ShowLead { lead: lead.clone() },
            Request::ListLeadTasks {
                lead: lead.clone(),
                conversation: 2,
            },
            Request::ShowLeadSuggestions { lead: lead.clone() },
            Request::ShowLeadPlan {
                lead: lead.clone(),
                conversation: None,
                number: None,
            },
            Request::ShowLeadPlan {
                lead: lead.clone(),
                conversation: Some(2),
                number: Some(1),
            },
            Request::LetLead {
                lead: lead.clone(),
                issues: None,
                small_things: None,
            },
            Request::LetLead {
                lead: lead.clone(),
                issues: Some(FromIssues::Suggest),
                small_things: Some(true),
            },
            Request::AddLeadPlan {
                lead: lead.clone(),
                conversation: 2,
                number: 1,
                read: vec![sample_issue()],
                only_check: true,
            },
            Request::TurnDownLeadPlan {
                lead: lead.clone(),
                conversation: 2,
                number: 1,
            },
            Request::AttachLead {
                lead,
                size: TerminalSize::DEFAULT,
            },
        ]);
    }
    requests
}
