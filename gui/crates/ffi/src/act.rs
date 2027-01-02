//! The buttons of a task, what is asked before, and what is done then.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nook_app_model::action::{Do, Step};
use nook_app_model::dialog::{Choice, Given, Picked, Question};
use nook_app_model::notes::Notes;
use nook_app_model::review::{Lead, Review};
use nook_words::say;

use crate::Problem;
use crate::board::count;
use crate::kept::About;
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
    HoldMerge,
    LetNookMerge,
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
    pub button: String,
    pub is_harsh: bool,
    /// The task closes then, or the next one opens.
    pub ends_turn: bool,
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
    /// What to know about the text that is there already.
    pub remark: Option<String>,
    pub is_needed: bool,
    pub is_one_line: bool,
}

#[derive(Debug, uniffi::Record)]
pub struct ChoiceView {
    pub label: String,
    pub options: Vec<String>,
    pub chosen: u32,
    /// Every option is shown. Otherwise it is only the chosen one, with a button `Change`.
    pub is_open: bool,
}

/// What was asked about a task, until it is answered. A later question is another one.
#[derive(uniffi::Object)]
pub struct Asked {
    screen: Arc<TaskScreen>,
    question: Question,
    /// What was in the field at first.
    begins: String,
    run: u32,
    /// Those that the reason of a rejection began with.
    notes: Notes,
    /// One for each choice of the question.
    picked: Mutex<Vec<Picked>>,
}

#[uniffi::export]
impl TaskScreen {
    /// What to ask before the action is done. It blocks.
    pub fn ask(self: Arc<Self>, action: Action) -> Result<Arc<Asked>, Problem> {
        // What is asked is about the task as it is now.
        self.read();
        let reading = || Problem::new(say!("The task is still being read. Try again in a moment."));
        let (task, details) = self.known().ok_or_else(reading)?;
        if let Some(why) = Do::from(action).why_not(&task) {
            return Err(Problem::new(why));
        }
        let review = Review::of(&task, &details);
        let left = self.computer.kept().seen.left(&self.key, &review);
        let machine = &self.computer.machine;
        let question = machine.question(&self.key, &task, &details, left, action.into())?;
        Ok(Arc::new(Asked::new(self, question, details.runs)))
    }
}

#[uniffi::export]
impl Asked {
    /// With what the person wrote before, if it was not sent.
    pub fn view(&self) -> QuestionView {
        let mut view = view(&self.question);
        if let Some(field) = &mut view.field {
            field.text = self.text();
            let kept = self.screen.computer.kept();
            let is_old = kept.is_of_earlier_run(&self.about(), self.run);
            field.remark = is_old.then(|| say!("Written about an earlier run.").to_owned());
        }
        view
    }

    /// What is in the field now. A sheet that is made anew begins with it.
    pub fn text(&self) -> String {
        let kept = self.screen.computer.kept();
        kept.text(&self.about(), &self.begins, &self.notes)
    }

    /// As the person has left them.
    pub fn choices(&self) -> Vec<ChoiceView> {
        let picked = self.picked();
        let all = self.question.choices.iter().zip(picked.iter());
        let views = all.map(|(choice, picked)| ChoiceView {
            label: choice.label.clone(),
            options: choice.options.clone(),
            chosen: count(picked.chosen),
            is_open: picked.is_open,
        });
        views.collect()
    }

    /// The person wants to see the other options.
    pub fn change(&self, choice: u32) {
        self.set(choice, Choice::change);
    }

    pub fn pick(&self, choice: u32, option: u32) {
        self.set(choice, |choice, _| choice.pick(option as usize));
    }

    /// What the person has written so far. It is there again after the question was closed.
    pub fn keep(&self, text: &str) {
        let mut kept = self.screen.computer.kept();
        let notes = self.notes.clone();
        kept.set_text(self.about(), Some(self.run), &self.begins, notes, text);
    }

    /// Does it, with what the person wrote and chose. Returns what to say. It blocks.
    pub fn answer(&self, text: &str) -> Result<String, Problem> {
        let (computer, task) = (&self.screen.computer, &self.screen.key);
        let _on_its_way = computer.sending.begin(Some(task))?;
        let given = Given {
            text: text.trim_end().to_owned(),
            chosen: self.picked().iter().map(|picked| picked.chosen).collect(),
        };
        // What was kept can still be without the notes that were written since.
        self.keep(text);
        let said = computer.machine.perform(task, &self.question, &given)?;
        let mut kept = computer.kept();
        kept.sent_text(&self.about(), text);
        if self.question.by == Do::Reject {
            kept.sent(task, self.run, &self.notes);
        }
        Ok(said)
    }
}

impl Asked {
    pub(crate) fn new(screen: Arc<TaskScreen>, question: Question, run: u32) -> Self {
        let notes = if question.by == Do::Reject {
            screen.notes(run)
        } else {
            Notes::default()
        };
        let begins = match &question.field {
            // What the person writes is no part of the last note.
            Some(_) if !notes.is_empty() => notes.reason() + "\n\n",
            Some(field) => field.text.clone(),
            None => String::new(),
        };
        let picked = question.choices.iter().map(Choice::begin).collect();
        Self {
            screen,
            question,
            begins,
            run,
            notes,
            picked: Mutex::new(picked),
        }
    }

    fn picked(&self) -> MutexGuard<'_, Vec<Picked>> {
        self.picked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, at: u32, change: impl FnOnce(&Choice, Picked) -> Picked) {
        let mut all = self.picked();
        let picked = all.get_mut(at as usize);
        if let Some((choice, picked)) = self.question.choices.get(at as usize).zip(picked) {
            *picked = change(choice, *picked);
        }
    }

    fn about(&self) -> About {
        About::Action {
            task: self.screen.key.clone(),
            by: format!("{:?}", self.question.by),
        }
    }
}

fn view(question: &Question) -> QuestionView {
    let facts = question.facts.iter().map(|fact| FactView {
        name: fact.name.clone(),
        value: fact.value.clone(),
    });
    QuestionView {
        title: question.title.clone(),
        facts: facts.collect(),
        says: question.says.clone(),
        warns: question.warns.clone(),
        field: question.field.as_ref().map(|field| FieldView {
            label: field.label.clone(),
            text: field.text.clone(),
            remark: None,
            is_needed: field.is_needed,
            is_one_line: field.is_one_line,
        }),
        button: question.button.clone(),
        is_harsh: question.is_harsh(),
        ends_turn: question.by.ends_turn(),
    }
}
