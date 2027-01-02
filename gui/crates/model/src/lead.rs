//! What a conversation with the lead of a project or a group says besides the lead itself.

use nook_protocol::lead::LeadOf;
use nook_protocol::project::ProjectName;
use nook_words::{list, say};

use crate::clean::one_line;
use crate::snapshot::Snapshot;

impl Snapshot {
    /// As the person calls the project or the group of the lead. `None` if it is gone.
    #[must_use]
    pub fn name_of_lead(&self, of: &LeadOf) -> Option<String> {
        let name = match of {
            LeadOf::Project(name) => self.project(name)?.label.clone(),
            LeadOf::Group(id) => {
                let group = self.groups.iter().find(|group| group.id == *id)?;
                group.name.to_string()
            }
        };
        Some(one_line(&name))
    }

    /// Why the conversation with the lead is over although nobody ended it, if that is so. The
    /// `name` is the last one that the project or the group had.
    #[must_use]
    pub fn lead_is_gone(&self, of: &LeadOf, name: &str) -> Option<String> {
        // Without the daemon, nobody knows.
        if !self.link.is_online() || self.name_of_lead(of).is_some() {
            return None;
        }
        Some(match of {
            LeadOf::Project(_) => say!(
                "The project {name} is no longer in nook. The conversation with its lead has ended \
                 with it.",
                name
            ),
            LeadOf::Group(_) => say!(
                "The group {name} was removed, or its last project left it. The conversation with \
                 its lead has ended with it.",
                name
            ),
        })
    }

    /// Names the projects that the lead `started_with`, if they are no longer those of its group.
    #[must_use]
    pub fn lead_is_behind(&self, of: &LeadOf, started_with: &[ProjectName]) -> Option<String> {
        let LeadOf::Group(id) = of else {
            return None;
        };
        let group = self.groups.iter().find(|group| group.id == *id)?;
        if group.projects == started_with {
            return None;
        }
        let names = started_with.iter().map(|name| {
            let label = self.project(name).map(|project| project.label.as_str());
            one_line(label.unwrap_or(name.as_str()))
        });
        Some(say!(
            "The lead was started with {projects}. The group has changed since, and that counts \
             from the next start of the lead.",
            projects = list(names)
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests;
