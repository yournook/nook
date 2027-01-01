use nook_app_model::clean::{one_line, sentence};
use nook_app_model::dialog::created;
use nook_app_model::nook_protocol::pattern::PathPattern;
use nook_app_model::nook_protocol::queue::Priority;
use nook_app_model::nook_protocol::scheduler::{NewTask, Work};
use nook_app_model::nook_protocol::status::TaskReport;
use serde::{Deserialize, Serialize};

use crate::Problem;
use crate::computer::Computer;
use crate::kept::SentTask;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct IssueView {
    pub number: u64,
    pub title: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    Urgent,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TaskToStart {
    pub project: String,
    pub text: String,
    /// `None` for the first one of the project.
    pub agent: Option<String>,
    pub issue: Option<IssueView>,
    pub urgency: Urgency,
    /// Patterns of files, with spaces between them.
    pub scope: String,
}

impl TaskToStart {
    /// The person has written nothing yet.
    pub(crate) fn is_blank(&self) -> bool {
        let texts = [&self.text, &self.scope];
        self.issue.is_none() && texts.iter().all(|text| text.trim().is_empty())
    }

    /// The issue alone can say all that there is to do.
    fn prompt(&self) -> Option<String> {
        if !self.text.trim().is_empty() {
            return Some(self.text.clone());
        }
        let issue = self.issue.as_ref()?;
        Some(format!("Resolve issue #{}.", issue.number))
    }
}

#[derive(Debug, uniffi::Record)]
pub struct Started {
    pub project: String,
    pub number: u64,
    pub says: String,
    /// It was there already, so the person should see that it is the one that they mean.
    pub opens: bool,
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
    pub fn task_to_start(&self) -> Option<TaskToStart> {
        self.kept().new_task().cloned()
    }

    pub fn keep_task_to_start(&self, new: TaskToStart) {
        self.kept().set_new_task(new);
    }

    /// If the answer got lost the last time, it first looks whether the task is there. It blocks.
    pub fn start_task(&self, new: &TaskToStart) -> Result<Started, Problem> {
        let prompt = { new.prompt() }.ok_or_else(|| Problem::new("Say what the agent should do."));
        let prompt = prompt?;
        let _on_its_way = self.sending.begin(None)?;
        let project = self.project(&new.project)?;
        let scope = new.scope.split_whitespace().map(str::parse);
        let scope: Result<Vec<PathPattern>, _> = scope.collect();
        let scope = scope.map_err(|error| {
            let said = sentence(&one_line(&error.to_string()));
            Problem::new(format!("{said}. Change it under Files."))
        })?;

        let before = self.kept().sent_task().cloned();
        let before = before.filter(|it| it.project == new.project && it.prompt == prompt);
        let sent = match before {
            Some(sent) => {
                if let Some(task) = self.machine.made_since(&project, sent.last, &prompt)? {
                    return Ok(self.was_made(new, &task));
                }
                sent
            }
            None => SentTask {
                project: new.project.clone(),
                last: self.machine.last_task(&project)?,
                prompt: prompt.clone(),
            },
        };
        // Its text is recorded as it is now.
        let issue = new.issue.as_ref().map(|it| it.number);
        let issue = issue.map(|number| self.machine.issue(&project, number));
        let task = NewTask {
            agent: new.agent.clone(),
            issue: issue.transpose()?.map(|named| named.issue),
            scope,
            priority: match new.urgency {
                Urgency::Low => Priority::Low,
                Urgency::Normal => Priority::Normal,
                Urgency::Urgent => Priority::Urgent,
            },
            ..NewTask::new(project.project.clone(), Work::Prompt(prompt.clone()))
        };
        let last = sent.last;
        self.kept().sends_task(Some(sent));
        let failure = match self.machine.new_task(task) {
            Ok(task) => {
                self.kept().made_task(new);
                return Ok(Started {
                    project: new.project.clone(),
                    number: task.id.get(),
                    says: created(&task),
                    opens: false,
                });
            }
            Err(failure) => failure,
        };
        if failure.is_refusal() {
            self.kept().sends_task(None);
            return Err(failure.into());
        }
        match self.machine.made_since(&project, last, &prompt) {
            Ok(Some(task)) => Ok(self.was_made(new, &task)),
            _ => Err(Problem::new(format!(
                "{} Press Start again. If the task is there already, nook opens it.",
                ended(failure.says())
            ))),
        }
    }
}

impl Computer {
    fn was_made(&self, new: &TaskToStart, task: &TaskReport) -> Started {
        self.kept().made_task(new);
        Started {
            project: new.project.clone(),
            number: task.id.get(),
            says: format!("Task {} was made already.", task.id),
            opens: true,
        }
    }
}

fn ended(says: &str) -> String {
    if says.ends_with(['.', '!', '?']) {
        says.to_owned()
    } else {
        format!("{says}.")
    }
}
