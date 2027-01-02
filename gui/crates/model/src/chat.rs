//! A conversation as a chat: what an app shows of it, and what a press or a text of the person
//! does. It has no thread and no clock. [`Talk`](crate::talk::Talk) has the way to the agent.

use nook_protocol::chat::{
    AnswerOutcome, Asked, ChatNow, Entry, Question, Reply, TextOutcome, Turn,
};
use nook_words::say;

mod asks;
pub mod markdown;
mod rows;

pub use asks::{Asks, Button, Choice, Part, Press};
pub use rows::{Row, Step};

use crate::clean::lines;
use asks::Picks;

/// What an app draws of the conversation now, besides the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatStand {
    /// What the agent waits for.
    pub asks: Option<Asks>,
    /// Below the last row.
    pub says: Option<&'static str>,
    /// Texts that the agent has, and that are in no row yet. The oldest first.
    pub waiting: Vec<String>,
    pub notice: Option<Notice>,
    pub field: Field,
    /// The agent works, and a person can stop that.
    pub can_break_off: bool,
    pub has_earlier: bool,
}

/// What became of the last press or text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub says: String,
    pub help: Help,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Help {
    None,
    /// To show the terminal.
    Terminal,
    /// To erase what is in the field of the terminal, and then send the text.
    Erase,
}

/// Where the person writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// As long as it is empty.
    pub hint: &'static str,
    /// What sends the text.
    pub button: &'static str,
    /// The question that the text would answer. To send it, the app says what it showed.
    pub answers: Option<String>,
    pub can_send: bool,
    /// Goes up with each text that the agent got. The app then empties the field.
    pub sent: u64,
}

/// What an app has to do to show the rows of now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowNews {
    /// How many of its rows stay as they are, from the first one.
    pub keeps: usize,
    /// What comes after them.
    pub rows: Vec<Row>,
    /// To say the next time.
    pub version: u64,
}

/// What the daemon is asked to do for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wish {
    /// For the program of the agent that the person sees.
    Say {
        recording: String,
        text: String,
        erase: bool,
    },
    Answer {
        question: String,
        reply: Reply,
    },
}

#[derive(Debug)]
struct Kept {
    /// Of its entry. The first one that is here can have any.
    number: u64,
    /// The version in which it became what it is.
    since: u64,
    row: Row,
}

#[derive(Debug, Default)]
pub(crate) struct Chat {
    rows: Vec<Kept>,
    version: u64,
    has_earlier: bool,
    now: Option<ChatNow>,
    picks: Picks,
    /// The question whose answer is on its way.
    answering: Option<String>,
    /// The text that is on its way.
    sending: Option<String>,
    sent: u64,
    waiting: Vec<String>,
    notice: Option<Notice>,
}

impl Chat {
    pub(crate) fn hear_entries(&mut self, from: u64, entries: Vec<Entry>, has_earlier: bool) {
        self.version += 1;
        self.has_earlier = has_earlier;
        let keeps = self.rows.partition_point(|shown| shown.number < from);
        self.rows.truncate(keeps);
        for entry in entries {
            let number = entry.number;
            let row = Row::of(entry.what);
            if let Row::Person { text } = &row
                && let Some(at) = self.waiting.iter().position(|it| is_in(it, text))
            {
                self.waiting.remove(at);
            }
            let since = self.version;
            self.rows.push(Kept { number, since, row });
        }
    }

    pub(crate) fn hear_now(&mut self, now: ChatNow) {
        if now.turn == Turn::Ready {
            self.waiting.clear();
        }
        let question = question_of(&now);
        if question != self.now.as_ref().and_then(question_of) {
            self.picks = Picks::default();
            if question.is_some() {
                self.notice = None;
            }
        }
        if !now.has_unsent_text {
            self.notice.take_if(|notice| notice.help == Help::Erase);
        }
        self.now = Some(now);
    }

    /// After this, the daemon tells everything anew.
    /// Names the program of the agent that the person sees.
    pub(crate) fn recording(&self) -> Option<&str> {
        self.now.as_ref().map(|now| &*now.recording)
    }

    pub(crate) fn begin(&mut self) {
        self.now = None;
    }

    pub(crate) fn rows(&self, known: u64) -> RowNews {
        let keeps = self
            .rows
            .iter()
            .take_while(|shown| shown.since <= known)
            .count();
        let rows = self.rows[keeps..].iter().map(|shown| shown.row.clone());
        RowNews {
            keeps,
            rows: rows.collect(),
            version: self.version,
        }
    }

    fn asked(&self) -> Option<&Asked> {
        match &self.now.as_ref()?.turn {
            Turn::Asks(asked) => Some(asked),
            _ => None,
        }
    }

    /// `is_open` is whether there is a way to the agent.
    pub(crate) fn stand(&self, is_open: bool) -> ChatStand {
        let asked = self.asked();
        let is_answering = asked.is_some_and(|it| self.answering.as_ref() == Some(&it.id));
        let turn = self.now.as_ref().map(|now| &now.turn);
        let (hint, button, takes_text) = match asked {
            Some(asked) if asked.can_answer => match &asked.question {
                Question::Choose { items } => {
                    let takes = self.picks.takes_own(items);
                    (say!("Your own answer"), say!("Answer"), takes)
                }
                Question::Permit { .. } => (say!("What to do instead"), say!("No"), true),
                Question::Plan { .. } => (
                    say!("What to change in the plan"),
                    say!("Ask for changes"),
                    true,
                ),
                Question::Unclear { .. } => (say!("Answer in the terminal"), say!("Send"), false),
            },
            Some(_) => (say!("Answer in the terminal"), say!("Send"), false),
            None => {
                let takes = matches!(turn, Some(Turn::Ready | Turn::Working));
                (say!("Message"), say!("Send"), takes)
            }
        };
        ChatStand {
            asks: asked.map(|asked| self.picks.show(asked, is_open, is_answering)),
            says: match turn {
                Some(Turn::Working) => Some(say!("Working")),
                // The terminal may show the question until the agent has the answer.
                Some(Turn::Unclear) if self.answering.is_some() => {
                    Some(say!("Sending your answer"))
                }
                Some(Turn::Unclear) => Some(say!("The agent shows something in the terminal")),
                _ => None,
            },
            waiting: self.waiting.clone(),
            notice: self.notice.clone(),
            field: Field {
                hint,
                button,
                answers: asked.map(|asked| asked.id.clone()),
                can_send: is_open && takes_text && !is_answering && self.sending.is_none(),
                sent: self.sent,
            },
            can_break_off: is_open && turn == Some(&Turn::Working),
            has_earlier: self.has_earlier,
        }
    }

    /// `shown` is the question that the person saw when they pressed. `None` if nothing goes to the
    /// daemon now.
    pub(crate) fn send(&mut self, text: &str, shown: Option<&str>, erase: bool) -> Option<Wish> {
        let field = self.stand(true).field;
        if text.trim().is_empty() || !field.can_send || field.answers.as_deref() != shown {
            return None;
        }
        self.notice = None;
        let Some(asked) = self.asked() else {
            self.sending = Some(text.to_owned());
            let recording = self.now.as_ref()?.recording.clone();
            let text = text.to_owned();
            return Some(Wish::Say {
                recording,
                text,
                erase,
            });
        };
        let question = asked.question.clone();
        let text = text.trim().to_owned();
        let reply = if let Question::Choose { items } = &question {
            // Before the last one, it is kept with the other answers.
            let Some(items) = self.picks.answer(items, text.clone()) else {
                self.sent += 1;
                return None;
            };
            Reply::Choose { items }
        } else {
            Reply::No { why: text.clone() }
        };
        self.sending = Some(text);
        self.reply(reply)
    }

    /// `question` is the one that the button was shown with. What is `written` in the field goes
    /// along with a no.
    pub(crate) fn press(&mut self, question: &str, press: Press, written: &str) -> Option<Wish> {
        let asks = self.stand(true).asks?;
        if asks.id != question || !asks.can_press(press) {
            return None;
        }
        let asked = self.asked()?.question.clone();
        let reply = match (&asked, press) {
            (Question::Choose { items }, press) => Reply::Choose {
                items: self.picks.press(items, press)?,
            },
            (_, Press::Yes) => Reply::Yes {
                for_conversation: false,
            },
            (_, Press::YesForConversation) => Reply::Yes {
                for_conversation: true,
            },
            (_, Press::No) => {
                let why = written.trim().to_owned();
                self.sending = (!why.is_empty()).then(|| why.clone());
                Reply::No { why }
            }
            _ => return None,
        };
        self.reply(reply)
    }

    fn reply(&mut self, reply: Reply) -> Option<Wish> {
        let question = self.asked()?.id.clone();
        self.answering = Some(question.clone());
        self.notice = None;
        Some(Wish::Answer { question, reply })
    }

    /// What the daemon says of a text, or why it does not.
    pub(crate) fn hear_of_text(&mut self, outcome: Result<TextOutcome, String>) {
        let text = self.sending.take().unwrap_or_default();
        let (says, help) = match outcome {
            Ok(TextOutcome::Taken) => {
                self.sent += 1;
                // The record of the agent can be faster than the answer of the daemon.
                let mut last = self.rows.iter().rev().take(3);
                let is_it = |row: &Row| matches!(row, Row::Person { text: it } if is_in(&text, it));
                if !last.any(|kept| is_it(&kept.row)) {
                    self.waiting.push(lines(&text));
                }
                return;
            }
            Ok(TextOutcome::NotTaken) => (
                say!(
                    "The agent did not confirm the text. Look in the terminal before you send it \
                     again."
                ),
                Help::Terminal,
            ),
            Ok(TextOutcome::Unsent) => (say!("There is unsent text in the terminal"), Help::Erase),
            Ok(TextOutcome::Asks) => (say!("Answer the question of the agent first"), Help::None),
            Ok(TextOutcome::Command) => (say!("Commands work in the terminal"), Help::Terminal),
            Ok(TextOutcome::Unclear) => (
                say!("The agent shows something in the terminal"),
                Help::Terminal,
            ),
            Ok(TextOutcome::OtherProgram) => (
                say!(
                    "The agent was started again meanwhile. Look whether it has the text before \
                     you send it again."
                ),
                Help::None,
            ),
            Err(why) => return self.tell(why, Help::None),
        };
        self.tell(says.to_owned(), help);
    }

    /// What the daemon says of the answer `reply`, or why it does not.
    pub(crate) fn hear_of_answer(&mut self, reply: &Reply, outcome: Result<AnswerOutcome, String>) {
        self.answering = None;
        let had_text = self.sending.take().is_some();
        let (says, help) = match outcome {
            Ok(AnswerOutcome::Taken) => {
                self.sent += u64::from(had_text);
                let says = match reply {
                    Reply::Choose { .. } => say!("Answered"),
                    Reply::Yes { .. } => say!("Allowed"),
                    Reply::No { .. } => say!("Not allowed"),
                };
                (says, Help::None)
            }
            Ok(AnswerOutcome::NotTaken) => (
                say!("The agent has not confirmed the answer yet"),
                Help::Terminal,
            ),
            Ok(AnswerOutcome::AlreadyAnswered) => (say!("This was already answered"), Help::None),
            Ok(AnswerOutcome::InTerminal) => (say!("Answer in the terminal"), Help::Terminal),
            Err(why) => return self.tell(why, Help::None),
        };
        self.tell(says.to_owned(), help);
    }

    pub(crate) fn tell(&mut self, says: String, help: Help) {
        self.notice = Some(Notice { says, help });
    }
}

fn question_of(now: &ChatNow) -> Option<&str> {
    match &now.turn {
        Turn::Asks(asked) => Some(&asked.id),
        _ => None,
    }
}

/// The agent changes the space around a text, and can put several into one.
fn is_in(text: &str, shown: &str) -> bool {
    let letters = |text: &str| text.split_whitespace().collect::<String>();
    letters(shown).contains(&letters(text))
}

#[cfg(test)]
mod tests;
