//! Who is at the other end of a connection: a person, or an agent that runs.
//!
//! The system says which process has connected. It counts as the agent's if an agent of this daemon
//! started it, directly or through others, or if it is in the process group or the session of the
//! agent, because one whose parent has ended has another parent then.
//!
//! This is no boundary: a process that has left the group, the session, and its parents is taken
//! for that of a person. An agent of another daemon is none of this one, so an agent can use a
//! daemon that it started in a data directory of its own.

use std::collections::HashMap;

use tokio::net::UnixStream;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::service::protocol::{Allowed, Request};
use crate::system::supervisor::{self, Role, Supervisor};

/// `None` if the system does not say it.
#[derive(Debug, Clone, Copy)]
pub struct Peer(Option<i32>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Agent(Role),
    Elsewhere,
    /// The process has ended.
    Unknown,
}

impl Peer {
    pub(crate) fn of(stream: &UnixStream) -> Self {
        let credentials = stream.peer_cred().ok();
        // Linux gives 0 for a process that cannot be seen from here. No process has that ID,
        // so it counts as one that has ended.
        Self(credentials.and_then(|credentials| credentials.pid()))
    }

    #[cfg(test)]
    pub(crate) fn with_id(id: u32) -> Self {
        Self(i32::try_from(id).ok())
    }

    #[cfg(test)]
    pub(crate) fn own() -> Self {
        Self::with_id(std::process::id())
    }

    /// Returns whether a person asks. `to_know` is what they have to know before they say yes. What every agent may ask for is not looked at, and counts as
    /// asked by an agent.
    ///
    /// If the process has ended before it was looked for, it counts as the agent that may do the
    /// least of those that run. The program of a person waits for the answer, so this is hardly
    /// one.
    pub(crate) async fn ensure_may_ask(
        self,
        request: &Request,
        to_know: Vec<String>,
        supervisor: &Supervisor,
    ) -> Result<bool, Error> {
        let allowed = request.allowed();
        if allowed == Allowed::ToAgents {
            return Ok(false);
        }
        let agents = supervisor.agents();
        if agents.is_empty() {
            return Ok(true);
        }
        let look = move || {
            let parents = supervisor::parents()?;
            Ok(self.ensure_is_allowed((&allowed, &to_know), &agents, &parents, groups_of))
        };
        spawn_blocking(look)
            .await
            .expect("looking for processes does not panic")
            .map_err(|error: std::io::Error| {
                Error::failed("could not find out whether an agent asks for this", error)
            })?
    }

    /// For a request that every agent may make, but that does more if a person makes it. `false` if
    /// nobody knows.
    pub(crate) async fn is_person(self, supervisor: &Supervisor) -> bool {
        let asked = self.ensure_may_ask(&Request::RestartDaemon, Vec::new(), supervisor);
        asked.await.unwrap_or(false)
    }

    fn ensure_is_allowed(
        self,
        (allowed, to_know): (&Allowed, &[String]),
        agents: &[(i32, Role)],
        parents: &HashMap<i32, i32>,
        groups_of: impl Fn(i32) -> [Option<i32>; 2],
    ) -> Result<bool, Error> {
        let origin = origin(self.0, agents, parents, groups_of);
        let role = match origin {
            Origin::Elsewhere => return Ok(true),
            Origin::Agent(role) => role,
            Origin::Unknown => match agents.iter().map(|&(_, role)| role).min() {
                Some(role) => role,
                None => return Ok(true),
            },
        };
        let command = match (allowed, role) {
            (Allowed::ToAgents, _)
            | (Allowed::ToLeads | Allowed::WithYes(_), Role::Lead { asks: true })
            | (Allowed::ToLeads, Role::Lead { .. }) => return Ok(false),
            (Allowed::WithYes(command), Role::Lead { asks: false }) => Some(command),
            (Allowed::ToPeople, _) | (_, Role::Task) => None,
        };
        Err(Error::other(match (origin, command) {
            (Origin::Unknown, _) => "the program that asked for this has ended, so nook cannot tell \
                                     whether an agent started it, and refuses it while an agent runs"
                .to_owned(),
            (_, Some(command)) => {
                let to_know = if to_know.is_empty() {
                    String::new()
                } else {
                    format!("; tell them this before: {}", to_know.join("; "))
                };
                format!(
                    "a person has to do this, because nook does not know that this agent asks \
                     them first; they can run `{command}` in another terminal{to_know}"
                )
            }
            _ if *allowed == Allowed::ToPeople => "an agent cannot do this, a person has to; the \
                                                   terminals of nook are for people, so run your \
                                                   commands where you are"
                .to_owned(),
            (_, None) => "an agent cannot do this, a person has to; end your work, and nook runs the \
                          checks and pushes what passed"
                .to_owned(),
        }))
    }
}

fn groups_of(id: i32) -> [Option<i32>; 2] {
    let process = Some(nix::unistd::Pid::from_raw(id));
    [
        nix::unistd::getpgid(process).ok(),
        nix::unistd::getsid(process).ok(),
    ]
    .map(|group| group.map(nix::unistd::Pid::as_raw))
}

/// Each of `agents` leads a process group, and `parents` has the parent of every process that runs.
fn origin(
    peer: Option<i32>,
    agents: &[(i32, Role)],
    parents: &HashMap<i32, i32>,
    groups_of: impl Fn(i32) -> [Option<i32>; 2],
) -> Origin {
    let Some(mut id) = peer.filter(|id| parents.contains_key(id)) else {
        return Origin::Unknown;
    };
    // An ID that was used again while the processes were listed could make a circle.
    for _ in 0..parents.len() {
        let groups = groups_of(id);
        let ids = [Some(id)].into_iter().chain(groups).flatten();
        let roles = ids.filter_map(|id| Some(agents.iter().find(|agent| agent.0 == id)?.1));
        if let Some(role) = roles.min() {
            return Origin::Agent(role);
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
mod tests;
