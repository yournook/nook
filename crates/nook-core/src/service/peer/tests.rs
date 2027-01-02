use std::collections::HashMap;

use nook_protocol::open_terminal::TerminalOf;
use nook_protocol::project::ProjectName;
use nook_protocol::task::TaskId;
use nook_protocol::terminal::TerminalSize;
use tokio::net::UnixStream;

use super::{Peer, groups_of};
use crate::service::protocol::{Allowed, Request};
use crate::system::supervisor::Role;

const TASK: (i32, Role) = (10, Role::Task);
const LEAD: (i32, Role) = (60, Role::Lead { asks: true });

/// Returns whether a person asks. Everything but `agents` leads a group and a session of its own, except 30, whose parent has
/// ended and which is in the group of the agent of the task, and 31, which is in its session.
fn ask(peer: Option<i32>, allowed: &Allowed, agents: &[(i32, Role)]) -> Result<bool, String> {
    let parents = HashMap::from([
        (1, 0),
        (5, 1),
        (10, 5),
        (11, 10),
        (12, 11),
        // The lead, a `nook run` of it, and a process of that.
        (60, 5),
        (61, 60),
        (62, 61),
        (20, 1),
        (21, 20),
        (30, 1),
        (31, 1),
        (32, 31),
        // The parent is hidden.
        (40, 39),
        // A circle.
        (50, 51),
        (51, 50),
    ]);
    let groups_of = |id| match id {
        30 => [Some(10), Some(5)],
        31 => [Some(31), Some(10)],
        id => [Some(id), Some(id)],
    };
    let asked = Peer(peer).ensure_is_allowed((allowed, &[]), agents, &parents, groups_of);
    asked.map_err(|error| error.to_string())
}

#[test]
fn what_an_agent_started_is_refused_and_everything_else_is_not() {
    for id in [10, 11, 12, 30, 31, 32] {
        let error = ask(Some(id), &Allowed::ToLeads, &[TASK, LEAD]).unwrap_err();
        let refused = "an agent cannot do this, a person has to";
        assert!(error.starts_with(refused), "{id}: {error}");
    }
    // 5 is the daemon, which started the agent.
    for id in [1, 5, 20, 21, 40, 50] {
        assert_eq!(ask(Some(id), &Allowed::ToLeads, &[TASK]), Ok(true), "{id}");
    }
}

/// docs/security-model.md#the-lead-of-a-project-or-a-group
#[test]
fn a_lead_may_do_what_a_person_may_and_decides_only_if_its_program_asks() {
    let decides = Allowed::WithYes("nook task merge 7 --pr 9".to_owned());
    let does_not_ask = (60, Role::Lead { asks: false });
    for id in [60, 61, 62] {
        for lead in [LEAD, does_not_ask] {
            assert_eq!(ask(Some(id), &Allowed::ToLeads, &[TASK, lead]), Ok(false));
        }
        assert_eq!(ask(Some(id), &decides, &[TASK, LEAD]), Ok(false));
        let refused = ask(Some(id), &decides, &[TASK, does_not_ask]).unwrap_err();
        assert!(
            refused.contains("they can run `nook task merge 7 --pr 9` in"),
            "{refused}"
        );
    }
    for id in [10, 11, 12] {
        let refused = ask(Some(id), &decides, &[TASK, LEAD]).unwrap_err();
        assert!(refused.starts_with("an agent cannot do this"), "{refused}");
    }
    assert_eq!(ask(Some(20), &decides, &[TASK, does_not_ask]), Ok(true));
}

#[test]
fn a_process_that_has_ended_or_was_never_known_is_refused() {
    for peer in [Some(99), Some(0), None] {
        let error = ask(peer, &Allowed::ToLeads, &[LEAD, TASK]).unwrap_err();
        let ended = "the program that asked for this has ended";
        assert!(error.starts_with(ended), "{peer:?}: {error}");
        assert_eq!(ask(peer, &Allowed::ToLeads, &[LEAD]), Ok(false), "{peer:?}");
        let decides = Allowed::WithYes("nook task merge 7 --pr 9".to_owned());
        assert_eq!(ask(peer, &decides, &[LEAD]), Ok(false), "{peer:?}");
        let does_not_ask = (60, Role::Lead { asks: false });
        let error = ask(peer, &decides, &[LEAD, does_not_ask]).unwrap_err();
        assert!(error.starts_with(ended), "{peer:?}: {error}");
    }
}

#[tokio::test]
async fn the_peer_is_the_process_at_the_other_end() {
    let (stream, _other_end) = UnixStream::pair().unwrap();
    let own = i32::try_from(std::process::id()).unwrap();
    assert_eq!(Peer::of(&stream).0, Some(own));
}

#[test]
fn a_process_has_its_group_and_its_session_until_it_ends() {
    let own = i32::try_from(std::process::id()).unwrap();
    let group = nix::unistd::getpgrp().as_raw();
    let session = nix::unistd::getsid(None).unwrap().as_raw();
    assert_eq!(groups_of(own), [Some(group), Some(session)]);
    // No system gives such a high ID.
    assert_eq!(groups_of(i32::MAX), [None, None]);
}

/// docs/security-model.md#the-terminal-of-a-person
#[test]
fn no_agent_gets_to_a_terminal_of_a_person_and_no_yes_changes_that() {
    let project = ProjectName::try_from("shop".to_owned()).unwrap();
    let size = TerminalSize::DEFAULT;
    for task in [None, TaskId::new(7)] {
        let of = TerminalOf {
            project: project.clone(),
            task,
        };
        let requests = [
            Request::OpenTerminal {
                of: of.clone(),
                device: None,
            },
            Request::AttachTerminal {
                of: of.clone(),
                size,
            },
            Request::CloseTerminal { of },
            Request::CloseTerminalsOfDevices {
                only: Some("a phone".to_owned()),
            },
        ];
        for allowed in requests.map(|request| request.allowed()) {
            let does_not_ask = (60, Role::Lead { asks: false });
            for lead in [LEAD, does_not_ask] {
                // The agent of a task, a lead, and what they started.
                for id in [10, 11, 12, 30, 31, 32, 60, 61, 62] {
                    let error = ask(Some(id), &allowed, &[TASK, lead]).unwrap_err();
                    assert!(error.contains("a person has to"), "{id}: {error}");
                }
                for peer in [Some(99), Some(0), None] {
                    let error = ask(peer, &allowed, &[lead]).unwrap_err();
                    assert!(error.contains("has ended"), "{peer:?}: {error}");
                }
                assert_eq!(ask(Some(20), &allowed, &[TASK, lead]), Ok(true));
            }
        }
    }
}
