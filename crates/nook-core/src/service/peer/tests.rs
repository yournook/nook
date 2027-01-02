use std::collections::HashMap;

use tokio::net::UnixStream;

use super::{Peer, groups_of};
use crate::service::protocol::Allowed;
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

/// docs/security-model.md#an-answer-in-a-conversation
#[test]
fn no_agent_speaks_for_a_person_in_a_conversation() {
    let does_not_ask = (60, Role::Lead { asks: false });
    for lead in [LEAD, does_not_ask] {
        for id in [10, 12, 30, 31, 60, 61, 62] {
            let error = ask(
                Some(id),
                &Allowed::ToPersons { instead: "wait" },
                &[TASK, lead],
            )
            .unwrap_err();
            assert!(error.starts_with("only a person can do this"), "{error}");
            assert!(error.ends_with("; wait"), "{error}");
        }
        for peer in [Some(99), None] {
            for agents in [&[lead][..], &[TASK, lead]] {
                let error = ask(peer, &Allowed::ToPersons { instead: "wait" }, agents).unwrap_err();
                assert!(error.contains("has ended"), "{peer:?}: {error}");
            }
        }
    }
    assert_eq!(
        ask(
            Some(20),
            &Allowed::ToPersons { instead: "wait" },
            &[TASK, LEAD]
        ),
        Ok(true)
    );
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
