//! A conversation in the terminal of an agent.

use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, PoisonError};

use nook_app_model::card::{Card, Mark};
use nook_app_model::nook_protocol::terminal::TerminalSize;
use nook_app_model::notes::Notes;
use nook_app_model::talk::{self, Phase, Talk, Texts, Typed, Whom};
use nook_app_model::terminal::keys::Modifiers;
use nook_app_model::terminal::{self, Colors, Rgb, Viewed};
use nook_words::say;

use crate::Problem;
use crate::act::QuestionView;
use crate::board::{Place, Tone};
use crate::computer::Computer;
use crate::kept::About;

/// Called from a thread of its own, and never more often than a person can see.
#[uniffi::export(with_foreign)]
pub trait TalkListener: Send + Sync {
    fn changed(&self);
}

/// As long as this lives, the device takes part in the conversation.
#[derive(uniffi::Object)]
pub struct TalkScreen {
    computer: Arc<Computer>,
    whom: Whom,
    pub(crate) talk: Talk,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something else"
)]
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct TalkView {
    pub title: String,
    /// Such as `Task 4 · 5 min`.
    pub about: Option<String>,
    /// Where it stands. It is empty for a lead and a terminal that one can type in.
    pub state: String,
    pub symbol: String,
    pub turns: bool,
    pub tone: Tone,
    /// What to know besides: why it did not work, what the lead does not know yet, or that an agent
    /// works where the terminal is.
    pub notice: Option<String>,
    /// What is typed goes to the agent.
    pub can_type: bool,
    pub has_ended: bool,
    pub is_lead: bool,
    /// The shell of the person, and no agent.
    pub is_terminal: bool,
    /// Whether the person says that it is decided, if it is about a task and goes on.
    pub is_decided: Option<bool>,
    pub can_clear: bool,
    pub can_start_again: bool,
    pub unsure: Option<UnsureView>,
}

/// What was typed and may not have arrived.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct UnsureView {
    pub says: String,
    /// To put back in the field, if any of it came from there.
    pub text: Option<String>,
}

/// On the row above the field.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TalkKey {
    Escape,
    Enter,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    Character { text: String },
}

/// Each as in `0xRRGGBB`.
#[derive(Debug, uniffi::Record)]
pub struct TalkColors {
    pub ground: u32,
    pub body: u32,
    pub dim: u32,
    pub red: u32,
    pub green: u32,
    pub yellow: u32,
    pub blue: u32,
    pub mauve: u32,
    pub cyan: u32,
}

#[derive(Debug, uniffi::Record)]
pub struct PictureView {
    /// The first row that can be scrolled to. They keep their numbers while more is printed.
    pub start: u64,
    /// After the last one.
    pub end: u64,
    /// The first one that was asked for, and is there.
    pub first: u64,
    /// How wide the agent draws, which is not always what this screen has room for.
    pub columns: u16,
    /// Of the rows that were asked for, those that look different from the last picture.
    pub news: Vec<TerminalRow>,
    pub cursor: Option<CursorView>,
    /// The finger turns the wheel for the program, instead of scrolling back.
    pub takes_wheel: bool,
}

/// What one view has of a terminal. Another view begins with nothing, also if it is about the same
/// conversation.
#[derive(Default, uniffi::Object)]
pub struct DrawnRows(Mutex<Viewed>);

#[uniffi::export]
impl DrawnRows {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }
}

#[derive(Debug, uniffi::Record)]
pub struct TerminalRow {
    pub number: u64,
    pub runs: Vec<TerminalRun>,
}

/// Characters beside each other that look the same.
#[derive(Debug, uniffi::Record)]
pub struct TerminalRun {
    pub column: u16,
    pub columns: u16,
    pub text: String,
    pub ink: u32,
    pub under: Option<u32>,
    pub is_bold: bool,
    /// Paler than its ink.
    pub is_dim: bool,
    pub is_underlined: bool,
}

#[derive(Debug, uniffi::Record)]
pub struct CursorView {
    pub at: SpotView,
    pub columns: u16,
}

/// Between two cells of the terminal.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct SpotView {
    pub row: u64,
    pub column: u16,
}

#[derive(Debug, uniffi::Record)]
pub struct StretchView {
    pub from: SpotView,
    pub to: SpotView,
}

#[uniffi::export]
impl Computer {
    /// With the agent of a task that has an open conversation.
    pub fn talk(
        self: Arc<Self>,
        project: &str,
        number: u64,
        listener: Arc<dyn TalkListener>,
    ) -> Result<Arc<TalkScreen>, Problem> {
        let whom = Whom::Task(self.key(project, number)?);
        Ok(TalkScreen::new(self, whom, listener))
    }

    /// The terminal of the person in the worktree of a task, or in the clone without a `number`. It
    /// is opened if it is not open.
    pub fn terminal(
        self: Arc<Self>,
        project: &str,
        number: Option<u64>,
        listener: Arc<dyn TalkListener>,
    ) -> Result<Arc<TalkScreen>, Problem> {
        let key = match number {
            Some(number) => self.key(project, number)?.terminal(),
            None => self.project(project)?.terminal(),
        };
        Ok(TalkScreen::new(self, Whom::Terminal(key), listener))
    }

    /// With the lead of a project or a group, which is started if it does not run.
    pub fn talk_with_lead(
        self: Arc<Self>,
        place: Place,
        listener: Arc<dyn TalkListener>,
    ) -> Result<Arc<TalkScreen>, Problem> {
        let gone = || Problem::new(say!("This is not there anymore."));
        let whom = Whom::Lead(self.lead_of(place).ok_or_else(gone)?);
        Ok(TalkScreen::new(self, whom, listener))
    }
}

#[uniffi::export]
impl TalkScreen {
    /// `None` if the task is not there anymore.
    pub fn view(&self) -> Option<TalkView> {
        let stand = self.talk.stand();
        let has_ended = stand.phase == Phase::Ended;
        let mut view = TalkView {
            title: String::new(),
            about: None,
            state: stand.says.unwrap_or_default().to_owned(),
            symbol: String::new(),
            turns: false,
            tone: Tone::Quiet,
            notice: stand.why.clone().or_else(|| stand.note.clone()),
            can_type: stand.can_type,
            has_ended,
            is_lead: matches!(self.whom, Whom::Lead(_)),
            is_terminal: matches!(self.whom, Whom::Terminal(_)),
            is_decided: None,
            can_clear: stand.can_clear,
            can_start_again: stand.can_start_again,
            unsure: unsure(&stand.unsure),
        };
        let key = match &self.whom {
            Whom::Lead(_) => {
                view.title = say!("Lead of {name}", name = stand.name);
                return Some(view);
            }
            Whom::Terminal(key) => {
                view.title = key.of.title(&stand.name);
                return Some(view);
            }
            Whom::Task(key) => key,
        };
        let snapshot = self.computer.snapshot();
        let task = snapshot.task(key)?;
        let card = self.computer.now(|now| Card::of(task, now));
        view.title = card.title;
        view.about = Some(format!(
            "{} · {}",
            say!("Task {id}", id = key.task),
            card.age
        ));
        let is_decided = self.computer.decided().has(key, task);
        view.is_decided = (stand.phase == Phase::Open).then_some(is_decided);
        if stand.is_told_by(task) {
            let status = (self.computer)
                .now(|now| talk::status(task, stand.phase, is_decided, String::new(), now));
            view.state = status.name;
            status.mark.symbol().clone_into(&mut view.symbol);
            view.turns = status.mark == Mark::Turns;
            view.tone = status.tone.into();
        }
        Some(view)
    }

    /// How many cells there is room for. The agent hears of it once it stays the same for a moment.
    pub fn set_room(&self, rows: u16, columns: u16) {
        let size = NonZeroU16::new(rows).zip(NonZeroU16::new(columns));
        if let Some((rows, cols)) = size {
            self.talk.set_room(TerminalSize { rows, cols });
        }
    }

    /// `count` rows from the row `from` on, or the last ones. `None` if the last picture stays for
    /// now.
    pub fn picture(
        &self,
        drawn: &DrawnRows,
        from: Option<u64>,
        count: u32,
        colors: &TalkColors,
    ) -> Option<PictureView> {
        let from = from.map(|from| usize::try_from(from).unwrap_or(usize::MAX));
        let mut drawn = drawn.0.lock().unwrap_or_else(PoisonError::into_inner);
        let colors = colors.into();
        let picture = self
            .talk
            .picture(&mut drawn, from, count as usize, &colors)?;
        let news = picture.news.into_iter().map(|(number, row)| TerminalRow {
            number: number as u64,
            runs: row.into_iter().map(TerminalRun::from).collect(),
        });
        Some(PictureView {
            start: picture.rows.start as u64,
            end: picture.rows.end as u64,
            first: picture.first as u64,
            columns: picture.size.cols.get(),
            news: news.collect(),
            cursor: picture.cursor.map(|cursor| CursorView {
                at: cursor.at.into(),
                columns: cursor.columns,
            }),
            takes_wheel: picture.takes_wheel,
        })
    }

    /// Returns whether it was sent. If not, the person still has it.
    pub fn send(&self, text: &str) -> bool {
        self.talk.send_text(text)
    }

    /// Like [`TalkScreen::send`], with a key. With `control`, it is pressed together with that.
    pub fn press(&self, key: &TalkKey, control: bool) -> bool {
        let (name, shift) = match key {
            TalkKey::Escape => ("escape", false),
            TalkKey::Enter => ("enter", false),
            TalkKey::Tab => ("tab", false),
            TalkKey::BackTab => ("tab", true),
            TalkKey::Up => ("up", false),
            TalkKey::Down => ("down", false),
            TalkKey::Left => ("left", false),
            TalkKey::Right => ("right", false),
            TalkKey::Character { text } => (text.as_str(), false),
        };
        let modifiers = Modifiers {
            control,
            shift,
            ..Modifiers::default()
        };
        self.talk.send_key(name, modifiers)
    }

    /// For a program that wants the wheel. Up if `rows` is negative.
    pub fn turn_wheel(&self, rows: i32, column: u16, row: u16) {
        self.talk.turn_wheel(rows, (column, row));
    }

    pub fn word_at(&self, at: SpotView) -> StretchView {
        let (from, to) = self.talk.word_at(at.into());
        StretchView {
            from: from.into(),
            to: to.into(),
        }
    }

    /// To copy.
    pub fn text(&self, from: SpotView, to: SpotView) -> String {
        self.talk.text(from.into(), to.into())
    }

    /// What the person has written and not sent, also from an earlier time.
    pub fn draft(&self) -> String {
        let kept = self.computer.kept();
        kept.text(&self.about(), "", &Notes::default())
    }

    pub fn keep_draft(&self, text: &str) {
        let mut kept = self.computer.kept();
        kept.set_text(self.about(), None, "", Notes::default(), text);
    }

    /// The person has read what may not have arrived.
    pub fn forget_unsure(&self) {
        self.talk.forget_unsure();
    }

    /// The app goes to the background. The agent goes on.
    pub fn leave(&self) {
        self.talk.leave();
    }

    pub fn come_back(&self) {
        self.talk.come_back();
    }

    pub fn decide(&self, is_decided: bool) {
        let snapshot = self.computer.snapshot();
        if let Whom::Task(key) = &self.whom
            && let Some(task) = snapshot.task(key)
        {
            self.computer.decided().set(key, task, is_decided);
        }
    }

    /// Ends the conversation about the task, and then the gates run. Returns what to say. It
    /// blocks.
    pub fn finish(&self) -> Result<String, Problem> {
        let Whom::Task(key) = &self.whom else {
            return Err(Problem::new(say!("This is not there anymore.")));
        };
        let id = key.task;
        self.talk.finish().map_err(|failure| {
            let goes_on = say!("The conversation about task {id} goes on.", id);
            Problem::new(format!("{goes_on} {}", failure.says()))
        })?;
        Ok(say!(
            "The conversation about task {id} ends. Then the gates run.",
            id
        ))
    }

    /// What to ask before [`TalkScreen::clear`].
    pub fn asks_to_clear(&self) -> QuestionView {
        let (title, says, button) = if matches!(self.whom, Whom::Terminal(_)) {
            let says = vec![say!("Everything that runs in it ends.")];
            let title = say!("Close the terminal?").to_owned();
            (title, says, say!("Close"))
        } else {
            let name = self.talk.stand().name;
            let says = vec![
                say!("The next one begins anew."),
                say!("The tasks that the lead started stay."),
            ];
            let title = say!("Clear the conversation with the lead of {name}?", name);
            (title, says, say!("Clear"))
        };
        QuestionView {
            title,
            facts: Vec::new(),
            says: says.into_iter().map(str::to_owned).collect(),
            warns: Vec::new(),
            field: None,
            button: button.to_owned(),
            is_harsh: true,
            ends_turn: false,
        }
    }

    /// Returns what to say. It blocks.
    pub fn clear(&self) -> Result<String, Problem> {
        let name = self.talk.stand().name;
        self.talk.clear()?;
        if let Whom::Terminal(key) = &self.whom {
            return Ok(key.of.has_closed(&name));
        }
        Ok(say!(
            "The conversation with the lead of {name} is cleared.",
            name
        ))
    }

    /// After it has ended, or if it did not begin.
    pub fn start_again(&self) {
        self.talk.start_again();
    }
}

impl TalkScreen {
    fn new(computer: Arc<Computer>, whom: Whom, listener: Arc<dyn TalkListener>) -> Arc<Self> {
        let machine = Arc::clone(&computer.machine);
        let texts = Mine {
            computer: Arc::clone(&computer),
            about: about(&whom),
        };
        let talk = Talk::open(machine, whom.clone(), texts, move || listener.changed());
        Arc::new(Self {
            computer,
            whom,
            talk,
        })
    }

    fn about(&self) -> About {
        about(&self.whom)
    }
}

fn about(whom: &Whom) -> About {
    match whom {
        Whom::Task(task) => About::Talk { task: task.clone() },
        Whom::Lead(lead) => About::Lead {
            of: lead.of.clone(),
        },
        Whom::Terminal(terminal) => About::Terminal {
            of: terminal.of.clone(),
        },
    }
}

/// The texts of one conversation, on this device.
struct Mine {
    computer: Arc<Computer>,
    about: About,
}

impl Texts for Mine {
    fn all(&self) -> Vec<String> {
        self.computer.kept().on_their_way(&self.about)
    }

    fn sent(&self, text: &str) {
        let mut kept = self.computer.kept();
        kept.is_on_its_way(self.about.clone(), text);
    }

    fn arrived(&self, text: &str) {
        self.computer.kept().has_arrived(&self.about, text);
    }
}

fn unsure(typed: &[Typed]) -> Option<UnsureView> {
    let says = |typed: &Typed| match typed {
        Typed::Text(text) => text.clone(),
        Typed::Key(name) => match name.as_str() {
            "escape" => "esc".to_owned(),
            "up" => "↑".to_owned(),
            "down" => "↓".to_owned(),
            "left" => "←".to_owned(),
            "right" => "→".to_owned(),
            _ => name.clone(),
        },
    };
    let all: Vec<_> = typed.iter().map(says).collect();
    let texts: Vec<_> = { typed.iter() }
        .filter_map(|typed| match typed {
            Typed::Text(text) => Some(text.as_str()),
            Typed::Key(_) => None,
        })
        .collect();
    (!all.is_empty()).then(|| UnsureView {
        says: all.join("\n"),
        text: (!texts.is_empty()).then(|| texts.join("\n")),
    })
}

impl From<&TalkColors> for Colors {
    fn from(colors: &TalkColors) -> Self {
        Self {
            ground: Rgb(colors.ground),
            body: Rgb(colors.body),
            dim: Rgb(colors.dim),
            red: Rgb(colors.red),
            green: Rgb(colors.green),
            yellow: Rgb(colors.yellow),
            blue: Rgb(colors.blue),
            mauve: Rgb(colors.mauve),
            cyan: Rgb(colors.cyan),
        }
    }
}

impl From<terminal::Run> for TerminalRun {
    fn from(run: terminal::Run) -> Self {
        Self {
            column: run.column,
            columns: run.columns,
            text: run.text,
            ink: run.look.ink.0,
            under: run.look.under.map(|color| color.0),
            is_bold: run.look.is_bold,
            is_dim: run.look.is_dim,
            is_underlined: run.look.is_underlined,
        }
    }
}

impl From<terminal::Place> for SpotView {
    fn from(place: terminal::Place) -> Self {
        Self {
            row: place.row as u64,
            column: place.column,
        }
    }
}

impl From<SpotView> for terminal::Place {
    fn from(place: SpotView) -> Self {
        Self {
            row: usize::try_from(place.row).unwrap_or(usize::MAX),
            column: place.column,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_not_have_arrived_can_be_put_back_if_it_came_from_the_field() {
        assert_eq!(unsure(&[]), None);
        let up = Typed::Key("up".to_owned());
        let view = unsure(std::slice::from_ref(&up)).unwrap();
        assert_eq!((view.says.as_str(), view.text), ("↑", None));
        let text = Typed::Text("五回に".to_owned());
        let view = unsure(&[up, text]).unwrap();
        assert_eq!(view.says, "↑\n五回に");
        assert_eq!(view.text.as_deref(), Some("五回に"));
    }
}
