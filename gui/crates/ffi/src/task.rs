use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nook_app_model::TaskKey;
use nook_app_model::action::{Do, Step, possible};
use nook_app_model::details::{self, Item, Look, Section};
use nook_app_model::dialog::Question;
use nook_app_model::nook_protocol::commits::TaskCommit;
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::notes::Notes;
use nook_app_model::review::{Evidence, Lead, Review, has_news};
use nook_app_model::status::Status;

use crate::Problem;
use crate::act::{Action, StepView};
use crate::board::{CardView, Tone, count};
use crate::computer::Computer;
use crate::rights::allows;
use crate::shown::{self, Shown, Side};

/// Everything that a screen shows of one task, and what was done on it.
#[derive(uniffi::Object)]
pub struct TaskScreen {
    pub(crate) computer: Arc<Computer>,
    pub(crate) key: TaskKey,
    state: Mutex<State>,
}

#[derive(Default)]
pub(crate) struct State {
    read: Option<Read>,
    problem: Option<String>,
    /// The reason that is open.
    current: Option<usize>,
    pub(crate) question: Option<Question>,
}

struct Read {
    /// As it was right before the details were read.
    before: Task,
    details: TaskDetails,
    commits: Vec<TaskCommit>,
}

#[derive(Debug, uniffi::Record)]
pub struct TaskView {
    pub card: CardView,
    /// Such as `1 of 6` among those that wait, if this one does.
    pub place: Option<String>,
    pub next_waiting: Option<TaskPlace>,
    pub status: StatusView,
    /// Something has happened since this was read.
    pub is_old: bool,
    /// Why the details could not be read.
    pub problem: Option<String>,
    /// Before that, only the card, the status, and some steps are known.
    pub is_read: bool,
    pub reasons: Vec<ReasonView>,
    pub current: Option<u32>,
    pub seen: u32,
    /// The one after the open reason that was not seen.
    pub next: Option<u32>,
    /// The ones that go on first.
    pub steps: Vec<StepView>,
    pub then: Option<ThenView>,
    /// What this device may not do, if something that helps is left out because of it.
    pub may_not: Option<String>,
    /// What was asked beyond the title, which is above it.
    pub asked_more: Option<String>,
    /// What was asked is first.
    pub sections: Vec<SectionView>,
    pub notes: Vec<NoteView>,
    pub can_note: bool,
    /// On GitHub.
    pub page: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TaskPlace {
    pub project: String,
    pub number: u64,
}

#[derive(Debug, uniffi::Record)]
pub struct StatusView {
    pub symbol: String,
    pub turns: bool,
    pub tone: Tone,
    pub name: String,
    pub more: String,
    pub next: String,
}

/// Above the buttons.
#[derive(Debug, uniffi::Record)]
pub struct ThenView {
    pub text: String,
    /// Not everything was looked at yet.
    pub is_early: bool,
}

#[derive(Debug, uniffi::Record)]
pub struct ReasonView {
    pub title: String,
    pub about: Option<String>,
    pub about_is_path: bool,
    pub says: Option<String>,
    pub is_seen: bool,
    /// Something failed, so it is red.
    pub is_bad: bool,
    /// The names of what shows it. The first one is the best.
    pub evidence: Vec<String>,
}

#[derive(Debug, uniffi::Record)]
pub struct SectionView {
    pub title: String,
    pub sub: Option<String>,
    pub items: Vec<ItemView>,
    /// It is behind a button.
    pub is_seldom: bool,
}

#[derive(Debug, uniffi::Record)]
pub struct ItemView {
    pub symbol: Option<String>,
    pub turns: bool,
    pub tone: Tone,
    pub name: String,
    pub more: Option<String>,
    pub right: Option<String>,
    pub file: Option<FileCounts>,
    pub look: LookView,
}

#[derive(Debug, uniffi::Record)]
pub struct FileCounts {
    pub is_new: bool,
    /// `None` for a binary file.
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub notes: u32,
}

/// For [`TaskScreen::look`].
#[derive(Debug, Clone, uniffi::Enum)]
pub enum LookView {
    Text { text: String },
    Log { step: String, grows: bool },
    File { path: String },
    Changes,
    Commit { hash: String },
    History,
}

#[derive(Debug, uniffi::Record)]
pub struct NoteView {
    pub path: String,
    pub side: Side,
    pub line: u32,
    pub text: String,
}

#[uniffi::export]
impl TaskScreen {
    /// `None` if the task is not known there (anymore).
    pub fn view(&self) -> Option<TaskView> {
        let snapshot = self.computer.snapshot();
        let project = snapshot.project(&self.key.project)?;
        let task = snapshot.task(&self.key)?;
        let waiting = snapshot.waiting();
        let at = waiting.iter().position(|it| *it == self.key);
        let others = waiting.iter().cycle().skip(at.map_or(0, |at| at + 1));
        let next = others.take(waiting.len()).find(|it| **it != self.key);

        let state = self.state();
        let read = state.read.as_ref();
        let review = read.map(|read| Review::of(task, &read.details));
        let notes = read.map(|read| self.notes(read.details.runs));
        let notes = notes.unwrap_or_default();
        let left = { review.as_ref() }.map_or(0, |review| {
            self.computer.kept().seen.left(&self.key, review)
        });
        let both = read.map(|read| &read.details).zip(review.as_ref());
        let status = self.computer.now(|now| Status::of(task, both, left, now));
        let sections = read.map_or_else(Vec::new, |read| {
            details::sections(task, &read.details, &read.commits)
        });
        let card = self.computer.card(project, task, false);
        let asked = sections.first().and_then(|section| section.items.first());
        let asked_more = asked.and_then(|item| match &item.look {
            details::Look::Text(text) => details::beyond_title(text, &card.title),
            _ => None,
        });
        let asked_more = asked_more.map(str::to_owned);
        let rejects = task.allows(nook_app_model::nook_protocol::cause::ActionKind::Reject);
        let mut view = TaskView {
            card,
            place: at.map(|at| format!("{} of {}", at + 1, waiting.len())),
            next_waiting: next.map(|key| TaskPlace {
                project: key.project.to_string(),
                number: key.task.get(),
            }),
            status: StatusView {
                symbol: status.mark.symbol().to_owned(),
                turns: status.mark == nook_app_model::card::Mark::Turns,
                tone: status.tone.into(),
                name: status.name,
                more: status.more,
                next: status.next,
            },
            is_old: read.is_some_and(|read| has_news(&read.before, task)),
            problem: state.problem.clone(),
            is_read: read.is_some(),
            reasons: Vec::new(),
            current: None,
            seen: 0,
            next: None,
            steps: Vec::new(),
            then: None,
            may_not: None,
            asked_more,
            sections: { sections.into_iter() }
                .map(|section| section_view(section, &notes))
                .collect(),
            can_note: rejects && allows(self.computer.may(), &self.key, Do::Reject),
            notes: note_views(&notes),
            page: review.as_ref().and_then(|review| review.page.clone()),
        };
        if let Some(review) = &review {
            self.take_review(&mut view, review, state.current, &notes);
        } else {
            self.take_steps(&mut view, &possible(task), None);
        }
        Some(view)
    }

    /// Reads the details if something has happened since they were read. Returns whether it did.
    /// It blocks.
    pub fn read(&self) -> bool {
        let snapshot = self.computer.snapshot();
        let Some(task) = snapshot.task(&self.key) else {
            return false;
        };
        {
            let state = self.state();
            let has_news = |read: &Read| has_news(&read.before, task);
            if state.problem.is_none() && !state.read.as_ref().is_none_or(has_news) {
                return false;
            }
        }
        let machine = &self.computer.machine;
        let read = machine.details(&self.key).and_then(|details| {
            // Without a commit, there is no list of them.
            let commits = match &details.commit {
                Some(_) => machine.commits(&self.key)?,
                None => Vec::new(),
            };
            Ok(Read {
                before: task.clone(),
                details,
                commits,
            })
        });
        let mut state = self.state();
        match read {
            Ok(read) => {
                let of = |read: &Read| (read.details.runs, read.details.commit.clone());
                let is_same = state.read.as_ref().is_some_and(|it| of(it) == of(&read));
                let reasons = Review::of(task, &read.details).reasons.len();
                let current = state.current.filter(|&at| is_same && at < reasons);
                state.current = current.or((reasons > 0).then_some(0));
                state.read = Some(read);
                state.problem = None;
            }
            Err(failure) => state.problem = Some(failure.says().to_owned()),
        }
        true
    }

    /// Opens another reason, or closes the open one.
    pub fn open_reason(&self, at: Option<u32>) {
        self.state().current = at.map(|at| at as usize);
    }

    /// What shows the reason. It blocks.
    pub fn evidence(&self, reason: u32, at: u32) -> Result<Shown, Problem> {
        let gone = || Problem::new("This is not there anymore.");
        let review = self.review().ok_or_else(gone)?;
        let reason = review.reasons.get(reason as usize).ok_or_else(gone)?;
        let machine = &self.computer.machine;
        match reason.evidence.get(at as usize).ok_or_else(gone)? {
            Evidence::File { path, line } => {
                Ok(shown::changes(&machine.file(&self.key, path)?, *line))
            }
            Evidence::Changes => Ok(shown::changes(&machine.diff(&self.key)?, None)),
            Evidence::Log { step, .. } => shown::log(machine, &self.key, step),
            Evidence::Text { text, .. } => Ok(Shown::Text { text: text.clone() }),
            Evidence::Page { url } => Ok(Shown::Page { url: url.clone() }),
        }
    }

    /// As soon as the evidence of the reason is on the screen.
    pub fn saw(&self, reason: u32) {
        let Some(review) = self.review() else { return };
        let Some(reason) = review.reasons.get(reason as usize) else {
            return;
        };
        let mut kept = self.computer.kept();
        if kept.seen.note(&self.key, &review, reason) {
            kept.write_seen();
        }
    }

    /// What an item of a section shows. It blocks.
    pub fn look(&self, look: LookView) -> Result<Shown, Problem> {
        let (machine, key) = (&self.computer.machine, &self.key);
        Ok(match look {
            LookView::Text { text } => Shown::Text { text },
            LookView::Log { step, .. } => shown::log(machine, key, &step)?,
            LookView::File { path } => shown::changes(&machine.file(key, &path)?, None),
            LookView::Changes => shown::changes(&machine.diff(key)?, None),
            LookView::Commit { hash } => shown::changes(&machine.commit(key, &hash)?, None),
            LookView::History => {
                let history = machine.history(key)?;
                let text = (self.computer).now(|now| details::history(key.task, &history, now));
                Shown::Text { text }
            }
        })
    }

    /// Replaces the note on a line. An empty text removes it.
    pub fn write_note(&self, path: &str, side: Side, line: u32, text: &str) -> Result<(), Problem> {
        let run = (self.state().read.as_ref()).map(|read| read.details.runs);
        let run = run.ok_or_else(|| Problem::new("The task is still being read."))?;
        let mut kept = self.computer.kept();
        let mut notes = kept.notes(&self.key, run);
        notes.write(path, (side.into(), line), text);
        let kept = kept.set_notes(&self.key, run, notes);
        kept.map_err(|error| Problem::new(format!("The note could not be kept: {error}.")))
    }
}

impl TaskScreen {
    pub(crate) fn new(computer: Arc<Computer>, key: TaskKey) -> Self {
        Self {
            computer,
            key,
            state: Mutex::default(),
        }
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The task as it is now, and its details as they were read.
    pub(crate) fn known(&self) -> Option<(Task, TaskDetails)> {
        let snapshot = self.computer.snapshot();
        let task = snapshot.task(&self.key)?.clone();
        let state = self.state();
        Some((task, state.read.as_ref()?.details.clone()))
    }

    pub(crate) fn review(&self) -> Option<Review> {
        let (task, details) = self.known()?;
        Some(Review::of(&task, &details))
    }

    pub(crate) fn notes(&self, run: u32) -> Notes {
        self.computer.kept().notes(&self.key, run)
    }

    fn take_review(
        &self,
        view: &mut TaskView,
        review: &Review,
        current: Option<usize>,
        notes: &Notes,
    ) {
        let kept = self.computer.kept();
        let is_seen = |reason: &_| kept.seen.has(&self.key, review, reason);
        let left = kept.seen.left(&self.key, review);
        let next = review.next_unseen(current, is_seen);
        let lead = review.lead(current, notes, is_seen);
        view.reasons = { review.reasons.iter() }
            .map(|reason| ReasonView {
                title: reason.title.clone(),
                about: reason.about.clone(),
                about_is_path: matches!(reason.evidence.first(), Some(Evidence::File { .. })),
                says: reason.says.clone(),
                is_seen: is_seen(reason),
                is_bad: matches!(reason.evidence.first(), Some(Evidence::Log { .. })),
                evidence: reason.evidence.iter().map(Evidence::title).collect(),
            })
            .collect();
        view.current = current.filter(|&at| at < view.reasons.len()).map(count);
        view.seen = count(view.reasons.len() - left);
        view.next = next.map(count);
        drop(kept);
        self.take_steps(view, &review.steps, lead.as_ref());
        let first = view.steps.first().filter(|_| !view.reasons.is_empty());
        let is_early = left > 0 && first.is_some_and(|it| it.action == Some(Action::Approve));
        let text = if is_early {
            Some(format!("{left} not looked at yet"))
        } else {
            first.map(|step| step.does.clone())
        };
        view.then = text.map(|text| ThenView { text, is_early });
    }

    /// Without what the computer would refuse.
    fn take_steps(&self, view: &mut TaskView, steps: &[Step], lead: Option<&Lead<'_>>) {
        let rights = self.computer.may();
        let may = |by: Option<Do>| by.is_none_or(|by| allows(rights, &self.key, by));
        // The conversation is in the apps of the computer.
        let here = steps.iter().filter(|step| step.by != Some(Do::Talk));
        let (may_do, may_not): (Vec<&Step>, Vec<&Step>) = here.partition(|step| may(step.by));
        view.steps = { may_do.into_iter() }
            .map(|step| StepView::of(step, lead))
            .collect();
        view.may_not = may_not.iter().any(|step| step.goes_on).then(|| {
            let name = rights.name();
            format!("The rights of this device are `{name}`. You can change them on the computer.")
        });
    }
}

fn section_view(section: Section, notes: &Notes) -> SectionView {
    SectionView {
        title: section.title,
        sub: section.sub,
        items: { section.items.into_iter() }
            .map(|item| item_view(item, notes))
            .collect(),
        is_seldom: section.is_seldom,
    }
}

fn item_view(item: Item, notes: &Notes) -> ItemView {
    let file = match &item.look {
        Look::File {
            path,
            is_new,
            added,
            removed,
        } => Some(FileCounts {
            is_new: *is_new,
            added: *added,
            removed: *removed,
            notes: count(notes.count_in(path)),
        }),
        _ => None,
    };
    let mark = item.mark.map(|(mark, _)| mark);
    ItemView {
        symbol: mark.map(|mark| mark.symbol().to_owned()),
        turns: mark == Some(nook_app_model::card::Mark::Turns),
        tone: item.mark.map_or(Tone::Quiet, |(_, tone)| tone.into()),
        name: item.name,
        more: item.more,
        right: item.right,
        file,
        look: match item.look {
            Look::Text(text) => LookView::Text { text },
            Look::Log { step, grows } => LookView::Log { step, grows },
            Look::File { path, .. } => LookView::File { path },
            Look::Changes => LookView::Changes,
            Look::Commit { hash } => LookView::Commit { hash },
            Look::History => LookView::History,
        },
    }
}

fn note_views(notes: &Notes) -> Vec<NoteView> {
    let views = notes.iter().map(|note| NoteView {
        path: note.path.clone(),
        side: note.side.into(),
        line: note.line,
        text: note.text.clone(),
    });
    views.collect()
}
