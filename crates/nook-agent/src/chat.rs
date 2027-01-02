//! One form for what a person and an agent say to each other in a conversation, and for what an
//! agent asks the person there.
//!
//! The texts are as the agent gave them. Whoever shows one makes it plain.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::usage::maybe_unix_millis;
use crate::{Operation, Told};

/// What nook can do in a conversation with an agent of this kind, next to its terminal.
#[derive(Debug, Clone, Copy)]
pub struct Chat {
    /// The directory in which the agent keeps the records of all its conversations, in this
    /// environment. A path that an agent names counts only below it. `None` if nobody knows it.
    pub records: fn(&BTreeMap<OsString, OsString>) -> Option<PathBuf>,
    /// Reads one line of a record. What is of no interest to a person gives nothing, and what has an
    /// unknown form gives [`Noted::Unknown`].
    pub read: fn(line: &[u8]) -> Vec<Noted>,
    /// What tells the agent the answer of a person to what it asked with `input`, see
    /// [`Said::AsksPerson`](crate::Said::AsksPerson).
    ///
    /// This is the only place where nook gives an agent a permission. Nobody may call it but for
    /// the press of a person.
    pub answer: fn(input: &[u8], reply: &Reply) -> Result<Told, String>,
    /// What to send to its terminal, so that this text is in its field as if a person had typed it
    /// there. The text has no control characters but line breaks and tabs.
    pub keys: fn(text: &str) -> Vec<u8>,
    /// What its terminal shows, so that no text goes into a dialog.
    pub look: fn(&Shown<'_>) -> Look,
    /// What erases everything in its field, which has up to so many rows, wherever the cursor is.
    pub erase: fn(rows: usize) -> Vec<u8>,
    /// A text that begins with one of these is no message. It opens something in the terminal or
    /// runs a command.
    pub commands: &'static [char],
}

/// The terminal of an agent.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    pub rows: &'a [String],
    /// That of the window, which a program can set.
    pub title: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// What is typed goes into the field for texts, and the agent works.
    Works,
    /// What is typed goes into the field for texts.
    Rests,
    /// There can be a dialog or a menu.
    Other,
}

/// What an agent asks the person who talks with it. It waits for the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "asks", rename_all = "snake_case")]
pub enum Question {
    Choose {
        items: Vec<Item>,
    },
    /// Whether the agent may do this.
    Permit {
        operation: Operation,
        /// Everything else that the agent said about it, so that nobody allows what they did not see.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        details: Vec<Detail>,
        /// What a yes for the whole conversation also allows. Empty if the agent offers none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        for_conversation: Vec<Covered>,
    },
    Plan {
        text: String,
    },
    /// Nook did not understand every part, so this can only be answered in the terminal.
    Unclear {
        text: String,
    },
}

/// What the agent may do from then on without asking. Without a `rule`, all of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "covers", rename_all = "snake_case")]
pub enum Covered {
    Commands {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
    },
    Tool {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub header: String,
    pub text: String,
    pub options: Vec<Choice>,
    /// Whether more than one option can be picked.
    pub several: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detail {
    /// What the agent calls it.
    pub name: String,
    pub text: String,
}

/// The answer of a person to a [`Question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    /// One for each [`Item`], in their order.
    Choose { items: Vec<Picked> },
    /// To a permission or a plan.
    Yes {
        #[serde(default)]
        for_conversation: bool,
    },
    No {
        /// What the agent is told. Empty if the person gave no reason.
        #[serde(default)]
        why: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    /// The places of the options, counted from 0.
    #[serde(default)]
    pub options: Vec<usize>,
    /// An answer in the words of the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<String>,
}

impl Question {
    /// Whether `reply` answers every part of this, and nothing else.
    #[must_use]
    pub fn is_answered_by(&self, reply: &Reply) -> bool {
        match (self, reply) {
            (Self::Choose { items }, Reply::Choose { items: picked }) => {
                items.len() == picked.len()
                    && items.iter().zip(picked).all(|(item, it)| it.answers(item))
            }
            (
                Self::Permit {
                    for_conversation: offered,
                    ..
                },
                Reply::Yes { for_conversation },
            ) => !(*for_conversation && offered.is_empty()),
            (Self::Plan { .. }, Reply::Yes { for_conversation }) => !for_conversation,
            (Self::Choose { .. } | Self::Permit { .. } | Self::Plan { .. }, Reply::No { .. }) => {
                true
            }
            _ => false,
        }
    }

    /// Each question of this with what the agent is told of `reply`. Empty if there is nothing to
    /// choose.
    #[must_use]
    pub fn answers(&self, reply: &Reply) -> Vec<(String, String)> {
        let (Self::Choose { items }, Reply::Choose { items: picked }) = (self, reply) else {
            return Vec::new();
        };
        let answers = items.iter().zip(picked).map(|(item, picked)| {
            let options = picked.options.iter().filter_map(|&at| item.options.get(at));
            let labels = options.map(|option| option.label.as_str());
            let all: Vec<_> = labels.chain(picked.own.as_deref().map(str::trim)).collect();
            (item.text.clone(), all.join(", "))
        });
        answers.collect()
    }
}

impl Picked {
    fn answers(&self, item: &Item) -> bool {
        let own = self.own.as_ref().map(|own| !own.trim().is_empty());
        let count = self.options.len() + usize::from(own.is_some());
        let is_known = |at: &usize| *at < item.options.len();
        let is_rising = self.options.is_sorted_by(|one, next| one < next);
        own != Some(false)
            && self.options.iter().all(is_known)
            && is_rising
            && (count == 1 || item.several && count > 1)
    }
}

/// What a line of a record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Noted {
    Person {
        at: Option<SystemTime>,
        text: String,
    },
    Agent {
        at: Option<SystemTime>,
        text: String,
    },
    /// The agent wants to do something, or asks. Whether that happens comes later, with the same
    /// `id`.
    Calls {
        at: Option<SystemTime>,
        id: String,
        call: Call,
    },
    /// It may do this, and has begun. It can come before [`Noted::Calls`].
    Begins { id: String, key: CallKey },
    Ends {
        id: String,
        end: CallEnd,
        /// What was decided about it. `None` if the record does not say.
        allowed: Option<bool>,
        /// To a [`Called::Question`]: each question with its answer.
        answers: Vec<(String, String)>,
    },
    /// Something for a person that nook cannot show.
    Unknown { at: Option<SystemTime> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub key: CallKey,
    pub what: Called,
}

/// Brings a call in the record together with what the agent asks about it, see
/// [`Asking`](crate::Asking). That has no ID of the call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallKey {
    pub input: String,
    /// What the agent says that the call is for. A hook of the person can change the input between
    /// the record and the question, but hardly this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
}

impl CallKey {
    #[must_use]
    pub fn is_same_call(&self, other: &Self) -> bool {
        self.input == other.input || (self.purpose.is_some() && self.purpose == other.purpose)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Called {
    Operation(Operation),
    Question { texts: Vec<String> },
    Plan { text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallEnd {
    Succeeded,
    Failed,
    /// The person or a rule said no, so it did not happen.
    Refused,
}

/// A part of a conversation as the chat shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Counted from where the record was first read. An entry that changed keeps its own.
    pub number: u64,
    #[serde(
        rename = "at_ms",
        with = "maybe_unix_millis",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub at: Option<SystemTime>,
    #[serde(flatten)]
    pub what: EntryKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "entry", rename_all = "snake_case")]
pub enum EntryKind {
    Person {
        text: String,
    },
    /// In Markdown.
    Agent {
        text: String,
    },
    /// Nothing was said between these.
    Did {
        operations: Vec<Done>,
    },
    Answered {
        question: String,
        /// `None` if the person did not answer it.
        answer: Option<String>,
    },
    /// In Markdown.
    Planned {
        text: String,
        is_approved: bool,
    },
    NotShown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// What Nook [keeps](Operation::to_keep) of it.
    pub operation: Operation,
    /// `None` as long as it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<CallEnd>,
}

#[cfg(test)]
mod tests;
