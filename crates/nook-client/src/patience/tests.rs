use std::fs::File;
use std::io::Write as _;
use std::os::fd::OwnedFd;

use nook_core::account::AccountName;
use nook_core::config::Kind;
use nook_core::protocol::{
    AskedIssues, AskedPlan, AskedStep, AskedStepKind, AskedStopped, AskedSuggestion, AskedTask,
    LeadKey,
};
use nook_core::task::TaskId;
use nook_core::terminal::TerminalSize;

use super::*;

fn pair() -> (BufReader<UnixStream>, UnixStream) {
    let (client, daemon) = UnixStream::pair().unwrap();
    (BufReader::new(client), daemon)
}

#[test]
fn what_waits_for_a_task_has_no_limit_and_a_push_has_a_longer_one_than_a_look() {
    let project = || "app".parse().unwrap();
    let limit = |request| Patience::for_answer(&request).0;
    let stop = |now| Request::StopProject {
        project: project(),
        reason: None,
        now,
    };
    let stop_task = Request::StopTask {
        project: project(),
        task: TaskId::new(1).unwrap(),
    };
    assert_eq!(limit(stop_task), None);
    let clean = Request::CleanTask {
        project: project(),
        task: TaskId::new(1).unwrap(),
    };
    assert_eq!(limit(clean), None);
    assert_eq!(limit(stop(true)), None);
    assert_eq!(limit(stop(false)), Some(LONG));
    assert_eq!(limit(Request::Ping), Some(SHORT));
}

#[test]
fn a_sign_in_has_no_limit_and_a_sign_out_a_longer_one_than_a_choice() {
    let limit = |request| Patience::for_answer(&request).0;
    let kind = "claude-code".parse::<Kind>().unwrap();
    let name: AccountName = "work".parse().unwrap();
    let add = Request::AddAccount {
        kind,
        name: name.clone(),
        size: TerminalSize::DEFAULT,
    };
    let remove = Request::RemoveAccount {
        account: kind.into(),
        without_sign_out: false,
    };
    let rename = Request::RenameAccount {
        account: kind.into(),
        name,
    };
    assert_eq!(limit(add), None);
    assert_eq!(limit(remove), Some(LONG));
    for quick in [
        rename,
        Request::UseAccount(kind.into()),
        Request::ListAccounts,
    ] {
        assert_eq!(limit(quick), Some(SHORT));
    }
}

#[test]
fn a_talk_with_a_lead_has_no_limit_and_its_start_a_long_one() {
    let lead = || LeadKey::Project("app".parse().unwrap());
    let limit = |request| Patience::for_answer(&request).0;
    let attach = Request::AttachLead {
        lead: lead(),
        size: TerminalSize::DEFAULT,
    };
    assert_eq!(limit(attach), None);
    let add = Request::AddLeadTask {
        secret: "5ec7e7".to_owned(),
        task: AskedTask {
            call: "1".to_owned(),
            project_name: None,
            title: "Fix it".to_owned(),
            prompt: "Fix it.".to_owned(),
        },
    };
    let draft = Request::DraftLeadPlan {
        secret: "5ec7e7".to_owned(),
        plan: AskedPlan {
            call: "1".to_owned(),
            project_name: None,
            toml: String::new(),
        },
    };
    let read = Request::ReadLeadIssues {
        secret: "5ec7e7".to_owned(),
        issues: AskedIssues {
            project_name: None,
            after: None,
        },
    };
    let suggest = Request::SuggestLeadTasks {
        secret: "5ec7e7".to_owned(),
        list: AskedSuggestion {
            call: "1".to_owned(),
            project_name: None,
            tasks: Vec::new(),
            left_out: Vec::new(),
        },
    };
    let stopped = Request::ReadStoppedTasks {
        secret: "5ec7e7".to_owned(),
        stopped: AskedStopped {
            project_name: None,
            task: None,
        },
    };
    let step = Request::TakeSmallStep {
        secret: "5ec7e7".to_owned(),
        step: AskedStep {
            call: "1".to_owned(),
            project_name: None,
            task: TaskId::new(1).unwrap(),
            step: AskedStepKind::Leave,
            reason: "Why".to_owned(),
            text: None,
        },
    };
    for request in [
        add,
        draft,
        read,
        suggest,
        stopped,
        step,
        Request::ShowLeadSuggestions { lead: lead() },
        Request::ShowLeadPlan {
            lead: lead(),
            conversation: None,
            number: None,
        },
        Request::AddLeadPlan {
            lead: lead(),
            conversation: 1,
            number: 1,
            read: Vec::new(),
            only_check: false,
        },
        Request::TurnDownLeadPlan {
            lead: lead(),
            conversation: 1,
            number: 1,
        },
        Request::StartLead { lead: lead() },
        Request::ShowLead { lead: lead() },
        Request::ClearLead { lead: lead() },
        Request::ListLeads,
        Request::ListLeadTasks {
            lead: lead(),
            conversation: 1,
        },
    ] {
        assert_eq!(limit(request), Some(LONG));
    }
}

#[test]
fn a_daemon_that_says_nothing_is_late() {
    let (mut client, _daemon) = pair();
    let brief = Patience(Some(Duration::from_millis(1)));

    let answer = brief.exchange(&mut client, &Request::Ping, || true);

    let error = answer.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert_eq!(error.to_string(), "nothing came for too long");
}

#[test]
fn a_connection_that_fails_is_not_waited_for() {
    // Every read of something that can only be written to fails.
    let file = File::options().write(true).open("/dev/null").unwrap();
    let mut broken = BufReader::new(UnixStream::from(OwnedFd::from(file)));
    let brief = Patience(Some(Duration::from_millis(1)));

    let error = brief.receive(&mut broken, || true).unwrap_err();

    assert_ne!(error.kind(), io::ErrorKind::TimedOut, "{error}");
}

#[test]
fn an_answer_that_nobody_wants_anymore_is_not_waited_for() {
    let (mut client, _daemon) = pair();

    let error = Patience(None).receive(&mut client, || false).unwrap_err();

    assert_eq!(error.to_string(), "the answer is not wanted anymore");
}

#[test]
fn an_answer_that_comes_in_parts_is_put_together_and_each_part_gives_new_time() {
    let (mut client, mut daemon) = pair();
    let answer = b"{\"type\":\"pong\"}\n";
    // The last part has the end of the line.
    let mut parts = answer.chunks(4);
    // Each look finds a new part, and all of them together take longer than this.
    let patience = Patience(Some(LOOK * 2));

    let answer = patience.receive(&mut client, || {
        if let Some(part) = parts.next() {
            daemon.write_all(part).unwrap();
        }
        true
    });

    assert_eq!(answer.unwrap(), Response::Pong);
}

#[test]
fn an_answer_is_read_also_if_the_daemon_has_closed_after_it() {
    let (mut client, mut daemon) = pair();
    daemon.write_all(b"{\"type\":\"pong\"}\n").unwrap();
    drop(daemon);

    let answer = Patience(None).receive(&mut client, || true);

    assert_eq!(answer.unwrap(), Response::Pong);
}
