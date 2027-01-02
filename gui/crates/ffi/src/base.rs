//! The base branch of a project: bringing it to what GitHub has, and what helps if that is refused.

use nook_app_model::Snapshot;
use nook_app_model::clean::one_line;
use nook_app_model::nook_protocol::base::{BaseRefusal, BaseStatus};
use nook_app_model::nook_protocol::open_terminal::TerminalOf;
use nook_app_model::nook_protocol::project::ProjectName;
use nook_words::say;

use crate::Problem;
use crate::computer::Computer;
use crate::shell::TerminalPlace;

/// The button that brings the base branch of a project to what GitHub has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BaseOffer {
    /// Such as `Update main`.
    pub name: String,
    pub does: String,
}

impl From<&BaseStatus> for BaseOffer {
    fn from(base: &BaseStatus) -> Self {
        let does = say!("Brings it here to what GitHub has");
        let behind = base.behind().map(|behind| one_line(&behind));
        Self {
            name: one_line(&base.update()),
            does: behind.unwrap_or_else(|| does.to_owned()),
        }
    }
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct BaseAnswer {
    pub says: String,
    /// The branch stays where it was.
    pub is_refused: bool,
    /// The terminal in which the person can do what it says.
    pub helps: Option<TerminalPlace>,
}

impl BaseAnswer {
    fn refused(refusal: &BaseRefusal, project: ProjectName, snapshot: &Snapshot) -> Self {
        let helps = TerminalOf::to_help_after(refusal, project);
        Self {
            says: one_line(&refusal.to_string()),
            is_refused: true,
            helps: helps.and_then(|of| TerminalPlace::offered(&of, snapshot)),
        }
    }
}

#[uniffi::export]
impl Computer {
    /// It fails if nobody knows what became of it. It blocks.
    pub fn update_base(&self, project: &str) -> Result<BaseAnswer, Problem> {
        let key = self.project(project)?;
        let answer = self.machine.update_base(&key).map_err(|failure| {
            let not = say!("The base branch was not updated.");
            Problem::new(format!("{not} {}", failure.says()))
        })?;
        Ok(match answer {
            Ok(updated) => BaseAnswer {
                says: one_line(&updated.to_string()) + ".",
                is_refused: false,
                helps: None,
            },
            Err(refusal) => BaseAnswer::refused(&refusal, key.project, &self.snapshot()),
        })
    }
}

#[cfg(test)]
mod tests {
    use nook_app_model::nook_protocol::base::WhyNotUpdated;
    use nook_app_model::{Link, MachineId, ProjectKey, ProjectView};

    use super::*;

    fn refused(why: WhyNotUpdated, knows_terminals: bool) -> Option<TerminalPlace> {
        let machine = MachineId::this_computer();
        let project: ProjectName = "app".parse().unwrap();
        let snapshot = Snapshot {
            name: String::new(),
            link: Link::Online,
            projects: vec![ProjectView {
                key: ProjectKey {
                    machine: machine.clone(),
                    project: project.clone(),
                },
                label: "app".to_owned(),
                group: None,
                live: None,
                knows_terminals,
                refused: None,
            }],
            machine,
            groups: Vec::new(),
            home: None,
            usage: None,
        };
        let branch = "main".to_owned();
        let answer = BaseAnswer::refused(&BaseRefusal { branch, why }, project, &snapshot);
        assert!(answer.is_refused);
        answer.helps
    }

    #[test]
    fn a_refusal_offers_a_terminal_only_if_it_helps_and_the_daemon_has_one() {
        let own = || WhyNotUpdated::OwnCommits { count: 2 };
        assert_eq!(refused(own(), false), None);
        let clone = TerminalPlace {
            project: "app".to_owned(),
            number: None,
        };
        assert_eq!(refused(own(), true), Some(clone));
        let detail = "no route".to_owned();
        assert_eq!(refused(WhyNotUpdated::NoAnswer { detail }, true), None);
    }
}
