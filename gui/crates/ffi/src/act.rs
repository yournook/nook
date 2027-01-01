//! The buttons of a task, what is asked before, and what is done then.

use nook_app_model::action::{Do, Step};
use nook_app_model::dialog::{Given, Question};
use nook_app_model::notes::Notes;
use nook_app_model::review::Lead;

use crate::Problem;
use crate::board::count;
use crate::task::TaskScreen;

macro_rules! actions {
    ($($name:ident),+ $(,)?) => {
        /// What a button does.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
        pub enum Action { $($name),+ }

        impl From<Do> for Action {
            fn from(by: Do) -> Self {
                match by { $(Do::$name => Self::$name),+ }
            }
        }

        impl From<Action> for Do {
            fn from(action: Action) -> Self {
                match action { $(Action::$name => Self::$name),+ }
            }
        }
    };
}

actions!(
    Talk,
    Approve,
    Reject,
    Stop,
    Change,
    Fix,
    Resume,
    Retry,
    EditPrompt,
    DeclineResume,
    Update,
    Recheck,
    OpenPullRequest,
    Merge,
    ClosePullRequest,
    Clean,
    Drop,
);

#[derive(Debug, uniffi::Record)]
pub struct StepView {
    /// `None` for what a person does elsewhere. It is only a sentence then.
    pub action: Option<Action>,
    pub name: String,
    pub does: String,
    pub goes_on: bool,
    pub weight: Weight,
    pub is_harsh: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Weight {
    /// At most one button stands out.
    StandsOut,
    Normal,
    /// Done less often, so it can be behind another button.
    Small,
}

impl StepView {
    pub(crate) fn of(step: &Step, lead: Option<&Lead<'_>>) -> Self {
        let rejects = matches!(lead, Some(Lead::Reject { .. })) && step.by == Some(Do::Reject);
        let is_first = matches!(lead, Some(Lead::Do(first)) if first.by == step.by);
        Self {
            action: step.by.map(Action::from),
            name: match lead {
                Some(lead) if rejects => lead.name(),
                _ => step.name.clone(),
            },
            does: step.does.clone(),
            goes_on: step.goes_on,
            weight: if rejects || is_first {
                Weight::StandsOut
            } else if step.is_small {
                Weight::Small
            } else {
                Weight::Normal
            },
            is_harsh: step.by.is_some_and(Do::is_harsh),
        }
    }
}

#[derive(Debug, uniffi::Record)]
pub struct QuestionView {
    pub title: String,
    pub facts: Vec<FactView>,
    pub says: Vec<String>,
    /// What the person should not overlook.
    pub warns: Vec<String>,
    pub field: Option<FieldView>,
    pub choices: Vec<ChoiceView>,
    pub button: String,
    pub is_harsh: bool,
}

#[derive(Debug, uniffi::Record)]
pub struct FactView {
    pub name: String,
    pub value: String,
}

#[derive(Debug, uniffi::Record)]
pub struct FieldView {
    pub label: String,
    pub text: String,
    pub is_needed: bool,
    pub is_one_line: bool,
}

#[derive(Debug, uniffi::Record)]
pub struct ChoiceView {
    pub label: String,
    pub options: Vec<String>,
    pub chosen: u32,
}

#[uniffi::export]
impl TaskScreen {
    /// What to ask before the action is done. It blocks.
    pub fn ask(&self, action: Action) -> Result<QuestionView, Problem> {
        let reading = || Problem::new("The task is still being read. Try again in a moment.");
        let (task, details) = self.known().ok_or_else(reading)?;
        let review = self.review().ok_or_else(reading)?;
        let left = self.computer.kept().seen.left(&self.key, &review);
        let machine = &self.computer.machine;
        let mut question = machine.question(&self.key, &task, &details, left, action.into())?;
        if action == Action::Reject
            && let Some(field) = &mut question.field
        {
            field.text = self.notes(details.runs).reason();
            if !field.text.is_empty() {
                // What the person writes is no part of the last note.
                field.text += "\n\n";
            }
        }
        let view = view(&question);
        self.state().question = Some(question);
        Ok(view)
    }

    /// Does what was asked last, with what the person wrote and chose. Returns what to say. It
    /// blocks.
    pub fn answer(&self, text: &str, chosen: &[u32]) -> Result<String, Problem> {
        let question = self.state().question.clone();
        let question = question.ok_or_else(|| Problem::new("Nothing was asked."))?;
        let given = Given {
            text: text.trim_end().to_owned(),
            chosen: chosen.iter().map(|&at| at as usize).collect(),
        };
        let run = self.known().map(|(_, details)| details.runs);
        let said = self
            .computer
            .machine
            .perform(&self.key, &question, &given)?;
        self.state().question = None;
        if let (Do::Reject, Some(run)) = (question.by, run) {
            // They were in the reason. To keep them longer does no harm.
            let _ = (self.computer.kept()).set_notes(&self.key, run, Notes::default());
        }
        Ok(said)
    }
}

fn view(question: &Question) -> QuestionView {
    let facts = question.facts.iter().map(|fact| FactView {
        name: fact.name.clone(),
        value: fact.value.clone(),
    });
    let choices = question.choices.iter().map(|choice| ChoiceView {
        label: choice.label.clone(),
        options: choice.options.clone(),
        chosen: count(choice.chosen),
    });
    QuestionView {
        title: question.title.clone(),
        facts: facts.collect(),
        says: question.says.clone(),
        warns: question.warns.clone(),
        field: question.field.as_ref().map(|field| FieldView {
            label: field.label.clone(),
            text: field.text.clone(),
            is_needed: field.is_needed,
            is_one_line: field.is_one_line,
        }),
        choices: choices.collect(),
        button: question.button.clone(),
        is_harsh: question.by.is_harsh(),
    }
}
