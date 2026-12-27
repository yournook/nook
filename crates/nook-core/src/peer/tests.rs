use std::collections::HashMap;

use tokio::net::UnixStream;

use super::{Peer, groups_of};

/// Whether the process `peer` may ask for what is for a person, or why not. The agent is
/// process 10. Everything else leads a group and a session of its own, except 30, whose
/// parent has ended and which is in the group of the agent, and 31, which is in its
/// session.
fn ask(peer: Option<i32>) -> Result<(), String> {
    let parents = HashMap::from([
        (1, 0),
        (5, 1),
        (10, 5),
        (11, 10),
        (12, 11),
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
    let asked = Peer(peer).ensure_is_no_agent(&[10], &parents, groups_of);
    asked.map_err(|error| error.to_string())
}

#[test]
fn what_an_agent_started_is_refused_and_everything_else_is_not() {
    for id in [10, 11, 12, 30, 31, 32] {
        let error = ask(Some(id)).unwrap_err();
        let refused = "an agent cannot do this, a person has to";
        assert!(error.starts_with(refused), "{id}: {error}");
    }
    // 5 is the daemon, which started the agent.
    for id in [1, 5, 20, 21, 40, 50] {
        assert_eq!(ask(Some(id)), Ok(()), "{id}");
    }
}

#[test]
fn a_process_that_has_ended_or_was_never_known_is_refused() {
    for peer in [Some(99), Some(0), None] {
        let error = ask(peer).unwrap_err();
        let ended = "the program that asked for this has ended";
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
