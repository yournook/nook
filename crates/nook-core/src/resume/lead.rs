//! Whether the lead of a project can go on in its last conversation.

use std::collections::BTreeMap;

use super::look_for;
use crate::account::{Accounts, Obstacle, not_this};
use crate::config::Agent;
use crate::lead::decide::GoesOn;
use crate::lead::record::Talk;

/// Whether `agent` can go on in the conversation `talk` in a project with this `[env]`. This reads
/// the record that the agent keeps of it.
pub(crate) fn goes_on(
    talk: &Talk,
    agent: &Agent,
    accounts: &Accounts,
    env: &BTreeMap<String, String>,
) -> GoesOn {
    // Whatever becomes of its account and its record, no other kind of agent can read them.
    if let (Some(was), Some(is)) = (talk.kind, agent.kind)
        && was != is
    {
        let (was, is) = (was.title(), is.title());
        return GoesOn::Never(format!(
            "the last one was with {was}, and its agent {:?} is {is}",
            agent.name
        ));
    }
    let conversation = talk.conversation();
    // Before that of the record, because the record is in the home of the account.
    match accounts.check(conversation.as_ref(), env) {
        Ok(()) => {}
        Err(Obstacle::Now(why)) => return GoesOn::NotNow(why),
        Err(Obstacle::Lasting(why)) => return GoesOn::Never(why),
        // Nobody can tell whether the person ever removes it, and they want to talk now.
        Err(Obstacle::Overridden { variable, name, .. }) => {
            return GoesOn::Never(not_this(variable, &name));
        }
    }
    match look_for(conversation.as_ref(), agent, true) {
        Ok(Ok(())) => GoesOn::Yes,
        Ok(Err(error)) => GoesOn::NotNow(format!(
            "the record of its last conversation cannot be read: {error}"
        )),
        Err(why) => GoesOn::Never(why),
    }
}

#[cfg(test)]
mod tests;
