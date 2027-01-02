//! A conversation as a chat.

use nook_app_model::chat::markdown::{Block, Look, Span};
use nook_app_model::chat::{Asks, ChatStand, Help, Part, Press, Row, RowNews};
use nook_app_model::talk::View;

use crate::talk::TalkScreen;

/// What an app draws of the chat now, besides the rows.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatView {
    pub asks: Option<AsksView>,
    /// Below the last row, such as that the agent works.
    pub says: Option<String>,
    /// Texts that the agent has, and that are in no row yet.
    pub waiting: Vec<String>,
    pub notice: Option<ChatNotice>,
    pub field: ChatField,
    pub can_break_off: bool,
    pub has_earlier: bool,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatNotice {
    pub says: String,
    pub help: ChatHelp,
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ChatHelp {
    None,
    Terminal,
    /// To erase what is in the field of the terminal, and then send the text.
    Erase,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatField {
    /// As long as it is empty.
    pub hint: String,
    pub button: String,
    /// The question that the text would answer, to say when it is sent.
    pub answers: Option<String>,
    pub can_send: bool,
    /// Once it goes up, the field is empty again.
    pub sent: u64,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct AsksView {
    /// To say with each press.
    pub id: String,
    pub title: String,
    pub parts: Vec<AskedPart>,
    pub step: Option<String>,
    pub choices: Vec<AskedChoice>,
    pub several: bool,
    pub buttons: Vec<PressView>,
    /// Why nobody can answer here now.
    pub says: Option<String>,
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AskedPart {
    Text { text: String },
    Code { text: String },
    Detail { name: String, text: String },
    Blocks { blocks: Vec<BlockView> },
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct AskedChoice {
    pub label: String,
    pub about: String,
    pub is_picked: bool,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct PressView {
    pub press: ChatPress,
    pub label: String,
    /// What it covers.
    pub about: Option<String>,
    /// What most people want.
    pub is_main: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatPress {
    Choice {
        place: u32,
    },
    Next,
    Back,
    Yes,
    YesForConversation,
    No,
    /// The app shows the terminal.
    Terminal,
}

/// What changed in the rows.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatNews {
    /// How many rows stay as they are, from the first one. The `rows` come after them.
    pub keeps: u32,
    pub rows: Vec<ChatRow>,
    /// To say the next time.
    pub version: u64,
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ChatRow {
    Person {
        text: String,
    },
    Agent {
        blocks: Vec<BlockView>,
    },
    Did {
        says: String,
        steps: Vec<DoneStep>,
    },
    Answered {
        question: String,
        answer: String,
    },
    Planned {
        says: String,
        blocks: Vec<BlockView>,
    },
    NotShown {
        says: String,
    },
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct DoneStep {
    pub text: String,
    /// What became of it, if that is not what one expects.
    pub says: Option<String>,
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum BlockView {
    Text {
        look: BlockLook,
        /// How deep it is in lists and quotes.
        depth: u32,
        marker: Option<String>,
        spans: Vec<SpanView>,
    },
    Code {
        depth: u32,
        text: String,
    },
    Rule,
}

#[derive(Debug, PartialEq, Eq, uniffi::Enum)]
pub enum BlockLook {
    Body,
    Heading,
    Quote,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct SpanView {
    pub text: String,
    pub is_strong: bool,
    pub is_emphasized: bool,
    pub is_code: bool,
}

#[uniffi::export]
impl TalkScreen {
    /// Shows the chat instead of the terminal, or the terminal again.
    pub fn show_chat(&self, is_chat: bool) {
        self.talk
            .show(if is_chat { View::Chat } else { View::Terminal });
    }

    /// The `known` version is that of the rows that the app has, and 0 without any.
    pub fn chat_rows(&self, known: u64) -> ChatNews {
        self.talk.chat_rows(known).into()
    }

    pub fn show_earlier(&self) {
        self.talk.show_earlier();
    }

    /// Sends what is in the field. `answers` is that of the field that the person saw. The app keeps
    /// the text until the field says that it was sent.
    #[expect(clippy::needless_pass_by_value, reason = "UniFFI hands it over")]
    pub fn say(&self, text: &str, answers: Option<String>, erase: bool) {
        self.talk.say(text, answers.as_deref(), erase);
    }

    /// What is `written` in the field goes along with a no.
    pub fn press_button(&self, question: &str, press: ChatPress, written: &str) {
        self.talk.press(question, press.into(), written);
    }

    /// Stops what the agent does now. It blocks.
    pub fn break_off(&self) {
        self.talk.break_off();
    }
}

impl From<ChatStand> for ChatView {
    fn from(chat: ChatStand) -> Self {
        Self {
            asks: chat.asks.map(AsksView::from),
            says: chat.says.map(str::to_owned),
            waiting: chat.waiting,
            notice: chat.notice.map(|notice| ChatNotice {
                says: notice.says,
                help: match notice.help {
                    Help::None => ChatHelp::None,
                    Help::Terminal => ChatHelp::Terminal,
                    Help::Erase => ChatHelp::Erase,
                },
            }),
            field: ChatField {
                hint: chat.field.hint.to_owned(),
                button: chat.field.button.to_owned(),
                answers: chat.field.answers,
                can_send: chat.field.can_send,
                sent: chat.field.sent,
            },
            can_break_off: chat.can_break_off,
            has_earlier: chat.has_earlier,
        }
    }
}

impl From<Asks> for AsksView {
    fn from(asks: Asks) -> Self {
        let choices = asks.choices.into_iter().map(|choice| AskedChoice {
            label: choice.label,
            about: choice.about,
            is_picked: choice.is_picked,
        });
        let buttons = asks.buttons.into_iter().map(|button| PressView {
            press: button.press.into(),
            label: button.label.to_owned(),
            about: button.about,
            is_main: button.is_main,
        });
        Self {
            id: asks.id,
            title: asks.title,
            parts: asks.parts.into_iter().map(AskedPart::from).collect(),
            step: asks.step,
            choices: choices.collect(),
            several: asks.several,
            buttons: buttons.collect(),
            says: asks.says.map(str::to_owned),
        }
    }
}

impl From<Part> for AskedPart {
    fn from(part: Part) -> Self {
        match part {
            Part::Text(text) => Self::Text { text },
            Part::Code(text) => Self::Code { text },
            Part::Detail(name, text) => Self::Detail { name, text },
            Part::Blocks(blocks) => Self::Blocks {
                blocks: views(blocks),
            },
        }
    }
}

impl From<Press> for ChatPress {
    fn from(press: Press) -> Self {
        match press {
            Press::Choice(place) => Self::Choice {
                place: count(place),
            },
            Press::Next => Self::Next,
            Press::Back => Self::Back,
            Press::Yes => Self::Yes,
            Press::YesForConversation => Self::YesForConversation,
            Press::No => Self::No,
            Press::Terminal => Self::Terminal,
        }
    }
}

impl From<ChatPress> for Press {
    fn from(press: ChatPress) -> Self {
        match press {
            ChatPress::Choice { place } => Self::Choice(place as usize),
            ChatPress::Next => Self::Next,
            ChatPress::Back => Self::Back,
            ChatPress::Yes => Self::Yes,
            ChatPress::YesForConversation => Self::YesForConversation,
            ChatPress::No => Self::No,
            ChatPress::Terminal => Self::Terminal,
        }
    }
}

impl From<RowNews> for ChatNews {
    fn from(news: RowNews) -> Self {
        Self {
            keeps: count(news.keeps),
            rows: news.rows.into_iter().map(ChatRow::from).collect(),
            version: news.version,
        }
    }
}

impl From<Row> for ChatRow {
    fn from(row: Row) -> Self {
        match row {
            Row::Person { text } => Self::Person { text },
            Row::Agent { blocks } => Self::Agent {
                blocks: views(blocks),
            },
            Row::Did { says, steps } => Self::Did {
                says,
                steps: { steps.into_iter() }
                    .map(|step| DoneStep {
                        text: step.text,
                        says: step.says.map(str::to_owned),
                    })
                    .collect(),
            },
            Row::Answered { question, answer } => Self::Answered { question, answer },
            Row::Planned { says, blocks } => Self::Planned {
                says: says.to_owned(),
                blocks: views(blocks),
            },
            Row::NotShown { says } => Self::NotShown {
                says: says.to_owned(),
            },
        }
    }
}

fn views(blocks: Vec<Block>) -> Vec<BlockView> {
    blocks.into_iter().map(BlockView::from).collect()
}

impl From<Block> for BlockView {
    fn from(block: Block) -> Self {
        match block {
            Block::Text {
                look,
                depth,
                marker,
                spans,
            } => Self::Text {
                look: match look {
                    Look::Body => BlockLook::Body,
                    Look::Heading => BlockLook::Heading,
                    Look::Quote => BlockLook::Quote,
                },
                depth: count(depth),
                marker,
                spans: spans.into_iter().map(SpanView::from).collect(),
            },
            Block::Code { depth, text } => Self::Code {
                depth: count(depth),
                text,
            },
            Block::Rule => Self::Rule,
        }
    }
}

impl From<Span> for SpanView {
    fn from(span: Span) -> Self {
        Self {
            text: span.text,
            is_strong: span.is_strong,
            is_emphasized: span.is_emphasized,
            is_code: span.is_code,
        }
    }
}

fn count(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}
