use nook_app_model::clean::{one_line, sentence};
use nook_app_model::dialog::created;
use nook_app_model::nook_protocol::pattern::PathPattern;
use nook_app_model::nook_protocol::queue::Priority;
use nook_app_model::nook_protocol::scheduler::{NewTask, Work};

use crate::Problem;
use crate::computer::Computer;
use crate::kept::About;

#[derive(Debug, uniffi::Record)]
pub struct IssueView {
    pub number: u64,
    pub title: String,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum Urgency {
    Low,
    Normal,
    Urgent,
}

#[derive(Debug, uniffi::Record)]
pub struct TaskToStart {
    pub project: String,
    pub text: String,
    /// `None` for the first one of the project.
    pub agent: Option<String>,
    pub issue: Option<u64>,
    pub urgency: Urgency,
    /// Patterns of files, with spaces between them.
    pub scope: String,
}

#[derive(Debug, uniffi::Record)]
pub struct Started {
    pub project: String,
    pub number: u64,
    pub says: String,
}

#[uniffi::export]
impl Computer {
    /// The first one is the default. It blocks.
    pub fn agents(&self, project: &str) -> Result<Vec<String>, Problem> {
        Ok(self.machine.agents(&self.project(project)?)?)
    }

    /// The open ones on GitHub, the newest first. It blocks.
    pub fn issues(&self, project: &str) -> Result<Vec<IssueView>, Problem> {
        let open = self.machine.issues(&self.project(project)?)?;
        let issues = open.issues.into_iter().map(|open| IssueView {
            number: open.issue.number,
            title: one_line(&open.issue.title),
        });
        Ok(issues.collect())
    }

    /// What was written for a new task and not sent.
    pub fn new_task_text(&self) -> String {
        self.kept().text(&About::NewTask, "")
    }

    pub fn keep_new_task_text(&self, text: &str) {
        self.kept().set_text(About::NewTask, "", text);
    }

    /// It blocks.
    pub fn start_task(&self, new: TaskToStart) -> Result<Started, Problem> {
        if new.text.trim().is_empty() {
            return Err(Problem::new("Say what the agent should do."));
        }
        let _on_its_way = self.sending.begin(None)?;
        let project = self.project(&new.project)?;
        let scope = new.scope.split_whitespace().map(str::parse);
        let scope: Result<Vec<PathPattern>, _> = scope.collect();
        let scope = scope.map_err(|error| {
            let said = sentence(&one_line(&error.to_string()));
            Problem::new(format!("{said}. Change it under Files."))
        })?;
        // Its text is recorded as it is now.
        let issue = new.issue.map(|number| self.machine.issue(&project, number));
        let task = NewTask {
            agent: new.agent,
            issue: issue.transpose()?.map(|named| named.issue),
            scope,
            priority: match new.urgency {
                Urgency::Low => Priority::Low,
                Urgency::Normal => Priority::Normal,
                Urgency::Urgent => Priority::Urgent,
            },
            ..NewTask::new(project.project, Work::Prompt(new.text.clone()))
        };
        let task = self.machine.new_task(task)?;
        let mut kept = self.kept();
        // The person can have written the next one meanwhile.
        if kept.text(&About::NewTask, "") == new.text {
            kept.set_text(About::NewTask, "", "");
        }
        Ok(Started {
            project: new.project,
            number: task.id.get(),
            says: created(&task),
        })
    }
}
