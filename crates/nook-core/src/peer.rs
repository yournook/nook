//! Who is at the other end of a connection: a person, or an agent that runs.
//!
//! A person decides about tasks, and not the agent whose work it is. The system says which
//! process has connected. If an agent of this daemon started it, directly or through others,
//! the daemon refuses every request that is not [for agents](Request::is_for_agents).
//!
//! A process also counts as the agent's if it is in the process group or the session of the
//! agent, because one whose parent has ended has another parent then.
//!
//! This is no boundary: a process that has left the group, the session, and its parents is
//! taken for that of a person. An agent of another daemon is none of this one, so an agent
//! can use a daemon that it started in a data directory of its own.

use std::collections::HashMap;

use tokio::net::UnixStream;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::protocol::Request;
use crate::supervisor::{self, Supervisor};

/// The process at the other end of a connection, or `None` if the system does not say it.
#[derive(Debug, Clone, Copy)]
pub struct Peer(Option<i32>);

/// Where a process comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Agent,
    Elsewhere,
    /// The process has ended.
    Unknown,
}

impl Peer {
    pub(crate) fn of(stream: &UnixStream) -> Self {
        let credentials = stream.peer_cred().ok();
        // Linux gives 0 for a process that cannot be seen from here.
        let id = credentials.and_then(|credentials| credentials.pid());
        Self(id.filter(|&id| id > 0))
    }

    /// This process.
    #[cfg(test)]
    pub(crate) fn own() -> Self {
        Self(i32::try_from(std::process::id()).ok())
    }

    /// Fails if `request` is not for an agent, and one that `supervisor` runs has sent it.
    ///
    /// If the process has ended before it was looked for, the request is refused while any
    /// agent runs. The program of a person waits for the answer, so this is hardly one.
    pub(crate) async fn ensure_may_ask(
        self,
        request: &Request,
        supervisor: &Supervisor,
    ) -> Result<(), Error> {
        if request.is_for_agents() {
            return Ok(());
        }
        let agents = supervisor.agents();
        if agents.is_empty() {
            return Ok(());
        }
        let find = move || {
            let parents = supervisor::parents()?;
            Ok(origin(self.0, &agents, &parents, groups_of))
        };
        let origin = spawn_blocking(find)
            .await
            .expect("looking for processes does not panic")
            .map_err(|error: std::io::Error| {
                Error::failed("could not find out whether an agent asks for this", error)
            })?;
        match origin {
            Origin::Elsewhere => Ok(()),
            Origin::Agent => Err(Error::other(
                "an agent cannot do this, a person has to; end your work, and Nook runs the \
                 checks and pushes what passed",
            )),
            Origin::Unknown => Err(Error::other(
                "the program that asked for this has ended, so Nook cannot tell whether an \
                 agent started it, and refuses it while an agent runs",
            )),
        }
    }
}

/// The process group and the session of the process `id`, as far as it still runs.
fn groups_of(id: i32) -> [Option<i32>; 2] {
    let process = Some(nix::unistd::Pid::from_raw(id));
    [
        nix::unistd::getpgid(process).ok(),
        nix::unistd::getsid(process).ok(),
    ]
    .map(|group| group.map(nix::unistd::Pid::as_raw))
}

/// Where the process `peer` comes from. `agents` are the processes that Nook started as
/// agents, each of which leads a process group, and `parents` has the parent of every
/// process that runs.
fn origin(
    peer: Option<i32>,
    agents: &[i32],
    parents: &HashMap<i32, i32>,
    groups_of: impl Fn(i32) -> [Option<i32>; 2],
) -> Origin {
    let Some(mut id) = peer.filter(|id| parents.contains_key(id)) else {
        return Origin::Unknown;
    };
    // An ID that was used again while the processes were listed could make a circle.
    for _ in 0..parents.len() {
        let is_agent = |id: &i32| agents.contains(id);
        if is_agent(&id) || groups_of(id).iter().flatten().any(is_agent) {
            return Origin::Agent;
        }
        // Linux can hide the processes of other users, such as the first one. An agent runs
        // as the user of the daemon.
        match parents.get(&id) {
            Some(&parent) => id = parent,
            None => break,
        }
    }
    Origin::Elsewhere
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Origin, origin};

    /// The agent is process 10. Everything else leads a group and a session of its own,
    /// except 30, whose parent has ended and which is in the group of the agent, and 31,
    /// which is in its session.
    fn origin_of(peer: Option<i32>) -> Origin {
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
        origin(peer, &[10], &parents, |id| match id {
            30 => [Some(10), Some(5)],
            31 => [Some(31), Some(10)],
            id => [Some(id), Some(id)],
        })
    }

    #[test]
    fn what_an_agent_started_is_told_from_everything_else() {
        for id in [10, 11, 12, 30, 31, 32] {
            assert_eq!(origin_of(Some(id)), Origin::Agent, "{id}");
        }
        // 5 is the daemon, which started the agent.
        for id in [1, 5, 20, 21, 40, 50] {
            assert_eq!(origin_of(Some(id)), Origin::Elsewhere, "{id}");
        }
    }

    #[test]
    fn a_process_that_has_ended_or_was_never_known_comes_from_nowhere() {
        assert_eq!(origin_of(Some(99)), Origin::Unknown);
        assert_eq!(origin_of(None), Origin::Unknown);
    }
}
