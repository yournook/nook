use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nook_app_model::TaskKey;
use nook_app_model::action::{Step, possible};
use nook_app_model::details::{self, Item, Look, Section};
use nook_app_model::nook_protocol::commits::TaskCommit;
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::Task;
use nook_app_model::notes::{self, LineNote, LinePlace};
use nook_app_model::review::{self, Evidence, Lead, Reading, Review, Thing};
use nook_app_model::status::Status;
use nook_words::say;

use crate::Problem;
use crate::act::{Action, StepView};
use crate::board::{CardView, Tone, count};
use crate::computer::Computer;
use crate::kept::About;
use crate::shown::{self, LogReader, Shown, Side};

/// Everything that a screen shows of one task, and what was done on it.
#[derive(uniffi::Object)]
pub struct TaskScreen {
    pub(crate) computer: Arc<Computer>,
    pub(crate) key: TaskKey,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    read: Option<Read>,
    problem: Option<String>,
    /// The thing to look at that is open.
    current: Option<usize>,
}

struct Read {
    reading: Reading,
    commits: Vec<TaskCommit>,
}

/// What the numbers of lines are about, for [`TaskScreen::write_note`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Attempt {
    pub run: u32,
    pub commit: Option<String>,
}

impl From<review::Attempt> for Attempt {
    fn from(attempt: review::Attempt) -> Self {
        let review::Attempt { run, commit } = attempt;
        Self { run, commit }
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something else"
)]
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
    /// Another one each time that the details are read, and the evidence belongs to it. Before the
    /// first one, only the card, the status, and some steps are known.
    pub edition: Option<u64>,
    pub attempt: Option<Attempt>,
    /// The computer has not answered yet to what was sent about this task.
    pub is_sending: bool,
    pub things: Vec<ThingView>,
    pub current: Option<u32>,
    pub seen: u32,
    /// The one after the open thing that was not seen.
    pub next: Option<u32>,
    /// The ones that go on first.
    pub steps: Vec<StepView>,
    pub then: Option<ThenView>,
    /// What was asked beyond the title, which is above it.
    pub asked_more: Option<String>,
    /// What was asked is first.
    pub sections: Vec<SectionView>,
    pub notes: Vec<NoteView>,
    pub can_note: bool,
    /// The conversation opens at once. Otherwise it has to be started first.
    pub has_open_talk: bool,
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

/// Something to look at, with every reason that is about it.
#[derive(Debug, uniffi::Record)]
pub struct ThingView {
    /// The reasons in one line.
    pub title: String,
    /// At least one.
    pub whys: Vec<WhyView>,
    pub about: Option<String>,
    /// The changes of a file show it, and they have its path above them.
    pub is_file: bool,
    pub is_seen: bool,
    /// Something failed, so it is red.
    pub is_bad: bool,
    /// The names of what shows it. The first one is the best.
    pub evidence: Vec<String>,
}

#[derive(Debug, uniffi::Record)]
pub struct WhyView {
    pub title: String,
    pub says: Option<String>,
    /// Only if the reasons are about more than one.
    pub line: Option<u32>,
    /// The place of what shows it among the evidence of the thing.
    pub evidence: u32,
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
    /// It is a note of the person on a line.
    pub note: Option<SettledView>,
    pub look: LookView,
}

/// For [`TaskScreen::settle_note`].
#[derive(Debug, uniffi::Record)]
pub struct SettledView {
    pub number: u64,
    pub is_settled: bool,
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
    /// For [`TaskScreen::settle_note`].
    pub number: u64,
    /// The changes of now do not have its line.
    pub is_gone: bool,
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
        let reading = read.map(|read| &read.reading);
        let review = reading.map(|reading| reading.review(task));
        let left = { review.as_ref() }.map_or(0, |review| review.left(task));
        let both = reading.map(Reading::details).zip(review.as_ref());
        let status = self.computer.now(|now| Status::of(task, both, left, now));
        let sections = read.map_or_else(Vec::new, |read| {
            details::sections(task, read.reading.details(), &read.commits)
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
            place: at.map(|at| say!("{seen} of {count}", seen = at + 1, count = waiting.len())),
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
            is_old: reading.is_some_and(|reading| reading.is_old(task)),
            problem: state.problem.clone(),
            edition: reading.map(Reading::edition),
            attempt: reading.map(|reading| reading.attempt().into()),
            is_sending: self.computer.sending.has(Some(&self.key)),
            things: Vec::new(),
            current: None,
            seen: 0,
            next: None,
            steps: Vec::new(),
            then: None,
            asked_more,
            sections: { sections.into_iter() }
                .map(|section| section_view(section, task))
                .collect(),
            can_note: rejects,
            has_open_talk: task.has_open_talk(),
            notes: task.open_notes().into_iter().map(note_view).collect(),
            page: review.as_ref().and_then(|review| review.page.clone()),
        };
        if let Some(review) = &review {
            self.take_review(&mut view, task, review, state.current);
        } else {
            view.steps = step_views(&possible(task), None);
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
            let is_old = |read: &Read| read.reading.is_old(task);
            if state.problem.is_none() && !state.read.as_ref().is_none_or(is_old) {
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
            Ok((details, commits))
        });
        let mut state = self.state();
        match read {
            Ok((details, commits)) => {
                let before = state.read.as_ref().map(|read| &read.reading);
                let reading = Reading::after(before, task.clone(), details);
                state.current = reading.open_thing(before, state.current, task);
                state.read = Some(Read { reading, commits });
                state.problem = None;
            }
            Err(failure) => state.problem = Some(failure.says().to_owned()),
        }
        true
    }

    /// Opens another thing to look at, or closes the open one.
    pub fn open(&self, at: Option<u32>) {
        self.state().current = at.map(|at| at as usize);
    }

    /// What shows the thing in the `edition`. It fails if the task goes on meanwhile, because the
    /// answer can be from after that. It blocks.
    pub fn evidence(&self, edition: u64, thing: u32, at: u32) -> Result<Shown, Problem> {
        let gone = || Problem::new(say!("The task has gone on since. It is read again."));
        let review = self.review_of(edition).ok_or_else(gone)?;
        let shown = self.evidence_of(&review, thing, at)?;
        self.review_of(edition).map(|_| shown).ok_or_else(gone)
    }

    /// As soon as the evidence of the thing in the `edition` is on the screen. Every device then
    /// shows it as seen. It blocks. If it cannot be sent, the person looks once more.
    pub fn saw(&self, edition: u64, thing: u32) {
        let Some(review) = self.review_of(edition) else {
            return;
        };
        let Some(thing) = review.things.get(thing as usize) else {
            return;
        };
        let snapshot = self.computer.snapshot();
        let task = snapshot.task(&self.key);
        if task.is_some_and(|task| !thing.was_seen(task)) {
            let _ = self.computer.machine.see(&self.key, review.run, thing);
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

    /// For a log that is still written.
    pub fn follow(&self, step: &str) -> Arc<LogReader> {
        let computer = Arc::clone(&self.computer);
        Arc::new(LogReader::new(computer, self.key.clone(), step))
    }

    /// Whether the step still writes its log.
    pub fn grows(&self, step: &str) -> bool {
        let state = self.state();
        let Some(read) = &state.read else {
            return false;
        };
        let mut logs = read.reading.details().logs.iter();
        logs.any(|log| log.step == step && !log.ended)
    }

    /// Replaces the note on a line of that attempt. An empty text removes it. It blocks.
    pub fn write_note(
        &self,
        attempt: &Attempt,
        path: &str,
        side: Side,
        line: u32,
        text: &str,
    ) -> Result<(), Problem> {
        if self.attempt().as_ref() != Some(attempt) {
            return Err(Problem::new(say!(
                "The task has gone on since, so this line can be another one now. Copy your note, \
                 and open the file again."
            )));
        }
        let place = LinePlace {
            path: path.to_owned(),
            line,
            side: side.into(),
        };
        let machine = &self.computer.machine;
        machine.note_line(&self.key, attempt.run, place, text)?;
        let about = self.about_note(attempt.run, path, side, line);
        self.computer.kept().sent_text(&about, text);
        Ok(())
    }

    /// The note with the number is done, so it does not go along with a rejection, or it is open
    /// again. It blocks.
    pub fn settle_note(&self, number: u64, settled: bool) -> Result<(), Problem> {
        let machine = &self.computer.machine;
        machine.settle_note(&self.key, number, settled)?;
        Ok(())
    }

    /// What to write on: the note that is there as `before`, or what was written since and not
    /// kept as a note.
    pub fn note_text(&self, run: u32, path: &str, side: Side, line: u32, before: &str) -> String {
        let about = self.about_note(run, path, side, line);
        let kept = self.computer.kept();
        kept.text(&about, before)
    }

    pub fn keep_note_text(
        &self,
        run: u32,
        path: &str,
        side: Side,
        line: u32,
        before: &str,
        text: &str,
    ) {
        let about = self.about_note(run, path, side, line);
        let mut kept = self.computer.kept();
        kept.set_text(about, None, before, text);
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

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The task as it is now, and its details, if they were read since something happened to it.
    pub(crate) fn known(&self) -> Option<(Task, TaskDetails)> {
        let snapshot = self.computer.snapshot();
        let task = snapshot.task(&self.key)?.clone();
        let state = self.state();
        let reading = &state.read.as_ref()?.reading;
        (!reading.is_old(&task)).then(|| (task, reading.details().clone()))
    }

    /// `None` if the task has gone on since the `edition` was read.
    fn review_of(&self, edition: u64) -> Option<Review> {
        let snapshot = self.computer.snapshot();
        let task = snapshot.task(&self.key)?;
        let state = self.state();
        let reading = &state.read.as_ref()?.reading;
        { reading.still_is(edition, task) }.then(|| reading.review(task))
    }

    fn evidence_of(&self, review: &Review, thing: u32, at: u32) -> Result<Shown, Problem> {
        let thing = review.things.get(thing as usize);
        let evidence = thing.and_then(|thing| thing.evidence.get(at as usize));
        let evidence = evidence.ok_or_else(|| Problem::new(say!("This is not there anymore.")))?;
        let machine = &self.computer.machine;
        Ok(match evidence {
            Evidence::File { path, line } => shown::changes(&machine.file(&self.key, path)?, *line),
            Evidence::Files { paths } => shown::changes(&machine.files(&self.key, paths)?, None),
            Evidence::Changes => shown::changes(&machine.diff(&self.key)?, None),
            Evidence::Log { step, .. } => shown::log(machine, &self.key, step)?,
            Evidence::Text { text, .. } => Shown::Text { text: text.clone() },
            Evidence::Page { url } => Shown::Page { url: url.clone() },
        })
    }

    fn attempt(&self) -> Option<Attempt> {
        let state = self.state();
        Some(state.read.as_ref()?.reading.attempt().into())
    }

    fn about_note(&self, run: u32, path: &str, side: Side, line: u32) -> About {
        About::Note {
            task: self.key.clone(),
            run,
            path: path.to_owned(),
            side: side.into(),
            line,
        }
    }

    fn thing_view(&self, task: &Task, thing: &Thing) -> ThingView {
        let has_lines = thing.has_lines();
        let whys = thing.whys.iter().map(|why| WhyView {
            title: why.title.clone(),
            says: self.computer.now(|now| why.says_now(task, now)),
            line: why.line.filter(|_| has_lines),
            evidence: count(why.evidence),
        });
        ThingView {
            title: thing.title(),
            whys: whys.collect(),
            about: thing.about.clone(),
            is_file: thing.is_file(),
            is_seen: thing.was_seen(task),
            is_bad: matches!(thing.evidence.first(), Some(Evidence::Log { .. })),
            evidence: thing.evidence.iter().map(Evidence::title).collect(),
        }
    }

    fn take_review(
        &self,
        view: &mut TaskView,
        task: &Task,
        review: &Review,
        current: Option<usize>,
    ) {
        let left = review.left(task);
        let next = review.next_unseen(current, task);
        let lead = review.lead(current, task);
        view.things = { review.things.iter() }
            .map(|thing| self.thing_view(task, thing))
            .collect();
        view.current = current.filter(|&at| at < view.things.len()).map(count);
        view.seen = count(view.things.len() - left);
        view.next = next.map(count);
        view.steps = step_views(&review.steps, lead.as_ref());
        if !view.things.is_empty() {
            view.then = then(&view.steps, left);
        }
    }
}

fn step_views(steps: &[Step], lead: Option<&Lead<'_>>) -> Vec<StepView> {
    steps.iter().map(|step| StepView::of(step, lead)).collect()
}

/// What comes of the first button that takes the task on.
fn then(steps: &[StepView], left: usize) -> Option<ThenView> {
    let first = steps.iter().find(|step| step.goes_on)?;
    if left > 0 && first.action == Some(Action::Approve) {
        return Some(ThenView {
            text: say!("{left} not looked at yet", left),
            is_early: true,
        });
    }
    Some(ThenView {
        text: first.does.clone(),
        is_early: false,
    })
}

fn section_view(section: Section, task: &Task) -> SectionView {
    SectionView {
        title: section.title,
        sub: section.sub,
        items: { section.items.into_iter() }
            .map(|item| item_view(item, task))
            .collect(),
        is_seldom: section.is_seldom,
    }
}

fn item_view(item: Item, task: &Task) -> ItemView {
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
            notes: count(notes::count_in(task, path)),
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
        note: item.note.map(|note| SettledView {
            number: note.number,
            is_settled: note.is_settled,
        }),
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

fn note_view(note: &LineNote) -> NoteView {
    NoteView {
        number: note.number,
        is_gone: note.is_gone,
        path: note.place.path.clone(),
        side: note.place.side.into(),
        line: note.place.line,
        text: note.text.clone(),
    }
}

#[cfg(test)]
mod tests {
    use nook_app_link::{ComputerRecord, PrivateKey};
    use nook_app_model::action::{Do, that_help};
    use nook_protocol::cause::{Action as Helps, ActionKind, NeedsYou};
    use nook_protocol::protocol::Response;
    use nook_protocol::protocol::samples::status::all;
    use nook_protocol::task::samples::task;
    use nook_protocol::task::{TaskState, Tried};

    use super::*;
    use crate::act::Asked;
    use crate::computer::Listener;
    use crate::kept::tests::key;

    struct Nobody;

    impl Listener for Nobody {
        fn changed(&self) {}
        fn record_changed(&self, _: String, _: String) {}
    }

    /// Of a computer that has no address, so nothing is ever sent.
    fn screen(dir: &std::path::Path) -> TaskScreen {
        let device = PrivateKey::generate().unwrap();
        let record = ComputerRecord {
            key: PrivateKey::generate().unwrap().public(),
            name: "Studio".to_owned(),
            hosts: Vec::new(),
            port: 1,
        };
        let record = serde_json::to_string(&record).unwrap();
        let dir = dir.to_str().unwrap();
        let computer = Computer::open(device.as_bytes(), &record, dir, Arc::new(Nobody));
        TaskScreen::new(computer.unwrap(), key(1))
    }

    fn details() -> TaskDetails {
        let mut samples = all().responses.into_iter();
        let details = samples.find_map(|response| match response {
            Response::TaskDetails(details) => Some(*details),
            _ => None,
        });
        details.unwrap()
    }

    /// As if the details had been read.
    fn read(screen: &TaskScreen, details: TaskDetails) -> Attempt {
        let mut state = screen.state();
        let before = state.read.as_ref().map(|read| &read.reading);
        let task = task(TaskState::NeedsReview);
        let reading = Reading::after(before, task, details);
        let attempt = reading.attempt().into();
        state.read = Some(Read {
            reading,
            commits: Vec::new(),
        });
        attempt
    }

    #[test]
    fn the_open_task_says_that_a_fix_did_not_help() {
        let dir = tempfile::tempdir().unwrap();
        let mut stopped = task(TaskState::Failed);
        stopped.reason = "the agent changed nothing".to_owned();
        stopped.tried = Some(Tried::NothingChanged);
        let mut details = details();
        details.task.state = TaskState::Failed;
        details.task.needs_you = Some(Box::new(NeedsYou {
            causes: stopped.causes(),
            actions: Vec::new(),
        }));
        let review = Review::of(&stopped, &details);
        let view = screen(dir.path()).thing_view(&stopped, &review.things[0]);
        let says = view.whys[0].says.clone().unwrap();
        assert!(says.starts_with("The agent changed nothing, "), "{says}");
        assert!(says.ends_with(" ago"), "{says}");
    }

    #[test]
    fn a_note_on_lines_that_were_read_before_the_task_went_on_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let screen = screen(dir.path());
        // Without a connection, only what is not refused here fails later.
        let is_refused = |attempt: &Attempt| {
            let written = screen.write_note(attempt, "src/login.ts", Side::New, 12, "Five");
            written.unwrap_err().to_string().contains("gone on since")
        };
        let first = read(&screen, details());
        assert!(!is_refused(&first));

        // With another commit in the same run, the line can be another one.
        let mut later = details();
        later.commit = Some("another".to_owned());
        let second = read(&screen, later.clone());
        assert!(is_refused(&first));
        assert!(!is_refused(&second));

        later.runs += 1;
        let third = read(&screen, later);
        assert!(is_refused(&second));
        assert!(!is_refused(&third));
    }

    #[test]
    fn a_question_says_that_its_text_was_written_about_an_earlier_run() {
        let dir = tempfile::tempdir().unwrap();
        let screen = Arc::new(screen(dir.path()));
        let task = task(TaskState::NeedsReview);
        let ask = |run: u32| {
            let machine = &screen.computer.machine;
            let question = machine.question(&screen.key, &task, &details(), 0, Do::Reject);
            Asked::new(Arc::clone(&screen), question.unwrap(), run)
        };
        let field = |run: u32| ask(run).view().field.unwrap();
        assert_eq!((field(1).text.as_str(), field(1).remark), ("", None));
        ask(1).keep("Line 12");
        assert_eq!(field(1).remark, None);

        let old = field(2);
        assert_eq!(old.text, "Line 12");
        assert_eq!(old.remark.unwrap(), "Written about an earlier run.");
    }

    #[test]
    fn a_task_that_waits_for_an_answer_has_a_button_for_it() {
        let mut task = task(TaskState::Running);
        task.interactive = true;
        let needs_you = NeedsYou {
            causes: Vec::new(),
            actions: vec![Helps {
                kind: ActionKind::Attach,
                command: None,
                does: "shows the agent, so that you can answer it".to_owned(),
                goes_on: true,
            }],
        };
        let steps = that_help(&task, &needs_you, 0);
        let views = step_views(&steps, None);
        assert!(views[0].goes_on && views[0].action == Some(Action::Talk));
        assert_eq!(then(&views, 0).unwrap().text, views[0].does);
    }
}
