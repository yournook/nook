//! What is recorded about a task that a lead made, or with which it did something by itself.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::key::LeadKey;
use crate::cause::{Place, SmallStep};
use crate::task::TaskId;
use crate::text::one_line;

/// The data of [`Event::LeadActed`](crate::event::Event::LeadActed). A lead took a small step for a
/// stopped task without being asked, or looked at it and left it to the person.
///
/// A step is recorded together with the run that it starts, right before the change of the state. The
/// event store refuses it if the task has another event than those that the lead has seen, or if leads
/// have acted on the task often enough.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadActed {
    /// What it did. `None` if it left the task to the person.
    pub step: Option<SmallStep>,
    /// Which lead, and in which call. The same call never acts twice.
    pub by: ByLead,
    /// Why, or what it found out for the person. An agent wrote it.
    pub reason: String,
    /// Why the task needed a person then, each cause as Nook described it.
    pub causes: Vec<String>,
    /// The last event of the task when the lead looked at it.
    pub seen: u64,
}

impl LeadActed {
    /// Where a person sees what the lead found out.
    pub(crate) fn place(&self) -> Place {
        Place::FromLead {
            label: self.by.label.clone(),
            text: self.reason.clone(),
        }
    }

    /// The line that says in the conversation what it did with the task `id`. `of` is empty, or names
    /// the project, such as ` of api`.
    pub(crate) fn line(&self, id: TaskId, of: &str) -> String {
        let reason = one_line(&self.reason);
        match self.step {
            Some(SmallStep::Retry) => format!("↻ task {id}{of} retried: {reason}"),
            Some(SmallStep::Fix) => format!("↻ task {id}{of} sent back to the agent: {reason}"),
            Some(SmallStep::Update) => format!("↻ task {id}{of} updated: {reason}"),
            None => format!("left task {id}{of} to you: {reason}"),
        }
    }
}

/// The lead that made a task, in [`TaskCreated`](crate::event::TaskCreated). It is written together
/// with the task, so a call that comes again finds the task that it has already made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByLead {
    /// Whose lead it is. In JSON, this is the field `project` or the field `group`.
    #[serde(flatten)]
    pub lead: LeadKey,
    /// What people called that project or group then.
    pub label: String,
    /// The number of the conversation in which it was made.
    pub conversation: u32,
    /// The ID of the call with which the agent asked for it.
    pub call: String,
    /// Whether no person has asked for the task or chosen it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_itself: bool,
    /// Why it made the task without being asked, in its own words. A task from an older Nook has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// For a call that makes several tasks: the reason of each, by the number of its issue. It is not
    /// recorded, because [`Self::of_issue`] gives each task its own.
    #[serde(skip)]
    pub reasons: BTreeMap<u64, String>,
}

impl ByLead {
    /// What is recorded with the task of the `issue`, among those that this call makes.
    #[must_use]
    pub(crate) fn of_issue(&self, issue: Option<u64>) -> Self {
        let own = issue.and_then(|issue| self.reasons.get(&issue).cloned());
        Self {
            reason: own.or_else(|| self.reason.clone()),
            reasons: BTreeMap::new(),
            ..self.clone()
        }
    }

    /// Who made the task, for a person.
    #[must_use]
    pub fn describe(&self) -> String {
        let by_itself = if self.by_itself { " by itself" } else { "" };
        format!(
            "from the lead of {}{by_itself}, conversation {}",
            self.label, self.conversation
        )
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{ByLead, LeadActed, LeadKey, SmallStep};
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_by_lead() -> ByLead {
        ByLead {
            lead: LeadKey::Project("app-k3x9".parse().unwrap()),
            label: "app".to_owned(),
            conversation: 2,
            call: "toolu_01A".to_owned(),
            by_itself: false,
            reason: None,
            reasons: std::collections::BTreeMap::new(),
        }
    }

    /// What a lead did that has seen the event `seen`, or that it left the task to the person.
    pub(crate) fn sample_acted(step: Option<SmallStep>, seen: u64) -> LeadActed {
        LeadActed {
            step,
            by: sample_by_lead(),
            reason: "the lint gate failed".to_owned(),
            causes: vec!["a gate failed: exit code 1".to_owned()],
            seen,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        let steps = [
            Some(SmallStep::Retry),
            Some(SmallStep::Fix),
            Some(SmallStep::Update),
            None,
        ];
        let acted = steps.map(|step| Event::LeadActed(Box::new(sample_acted(step, 40))));
        (41..)
            .zip(acted)
            .map(|(seq, it)| sample_recorded(seq, it))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::samples::sample_by_lead;
    use super::{ByLead, LeadKey};

    /// What is on the disk already stays readable.
    #[test]
    fn a_task_says_whether_the_lead_of_a_project_or_of_a_group_made_it() {
        let of_group = ByLead {
            lead: LeadKey::Group("group-k3x9".parse().unwrap()),
            label: "shop".to_owned(),
            ..sample_by_lead()
        };
        let written = [
            (sample_by_lead(), "project", "app-k3x9", "app"),
            (of_group, "group", "group-k3x9", "shop"),
        ];
        for (by_lead, kind, name, label) in written {
            let json =
                json!({ kind: name, "label": label, "conversation": 2, "call": "toolu_01A" });
            assert_eq!(serde_json::to_value(&by_lead).unwrap(), json);
            let read: ByLead = serde_json::from_value(json).unwrap();
            assert_eq!(read, by_lead);
            let says = format!("from the lead of {label}, conversation 2");
            assert_eq!(by_lead.describe(), says);

            let all = ByLead {
                by_itself: true,
                reasons: [(7, "it is small".to_owned())].into(),
                ..by_lead
            };
            for other in [None, Some(8)] {
                assert_eq!(all.of_issue(other).reason, None);
            }
            let alone = all.of_issue(Some(7));
            let written = serde_json::to_value(&alone).unwrap();
            assert_eq!(written["by_itself"], json!(true));
            assert_eq!(written["reason"], json!("it is small"));
            let read: ByLead = serde_json::from_value(written).unwrap();
            assert_eq!(read, alone);
            let says = format!("from the lead of {label} by itself, conversation 2");
            assert_eq!(alone.describe(), says);
        }
    }
}
