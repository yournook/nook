//! What an agent asks its person, and the buttons for it.

use nook_protocol::chat::{Asked, Covered, Item, Picked, Question};
use nook_protocol::operation::Operation;
use nook_words::{list, say};

use super::markdown::{Block, blocks};
use crate::clean::{everything, one_line};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asks {
    /// To say with each press.
    pub id: String,
    pub title: String,
    pub parts: Vec<Part>,
    /// Such as `2 of 3`, if the agent asks several things at once.
    pub step: Option<String>,
    /// Empty if there is nothing to choose.
    pub choices: Vec<Choice>,
    /// More than one choice can be picked.
    pub several: bool,
    pub buttons: Vec<Button>,
    /// Why nobody can answer here now.
    pub says: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// Every character of it can be seen.
    Code(String),
    /// What the agent calls it, and what it says about it.
    Detail(String, String),
    Blocks(Vec<Block>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    /// Empty if the agent says nothing about it.
    pub about: String,
    pub is_picked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub press: Press,
    pub label: &'static str,
    /// What it covers.
    pub about: Option<String>,
    /// What most people want.
    pub is_main: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// By its place.
    Choice(usize),
    /// To the next question, or sends the answers after the last one.
    Next,
    Back,
    Yes,
    YesForConversation,
    No,
    /// For the app, which shows the terminal.
    Terminal,
}

impl Asks {
    pub(super) fn can_press(&self, press: Press) -> bool {
        match press {
            Press::Choice(at) => self.says.is_none() && at < self.choices.len(),
            _ => self.buttons.iter().any(|button| button.press == press),
        }
    }

    fn part(&mut self, part: Part) {
        self.parts.push(part);
    }

    fn button(&mut self, press: Press, label: &'static str) {
        self.buttons.push(Button {
            press,
            label,
            about: None,
            is_main: self.buttons.is_empty() && press != Press::Back,
        });
    }
}

/// What the person has picked, until they send it.
#[derive(Debug, Default)]
pub(super) struct Picks {
    /// The question that is shown. After the last one, all answers are.
    at: usize,
    /// For the questions until now.
    picked: Vec<Picked>,
}

impl Picks {
    /// The answers to all `items`, once the person sends them.
    pub(super) fn press(&mut self, items: &[Item], press: Press) -> Option<Vec<Picked>> {
        match press {
            Press::Choice(place) => {
                let item = items.get(self.at)?;
                let picked = self.picked_of(items);
                if !item.several {
                    *picked = Picked {
                        options: vec![place],
                        own: None,
                    };
                    return self.go_on(items);
                }
                match picked.options.binary_search(&place) {
                    Ok(known) => drop(picked.options.remove(known)),
                    Err(next) => picked.options.insert(next, place),
                }
                None
            }
            Press::Next => self.go_on(items),
            Press::Back => {
                self.at = self.at.saturating_sub(1);
                None
            }
            _ => None,
        }
    }

    pub(super) fn takes_own(&self, items: &[Item]) -> bool {
        self.at < items.len()
    }

    /// An answer in own words to the question that is shown.
    pub(super) fn answer(&mut self, items: &[Item], own: String) -> Option<Vec<Picked>> {
        let item = items.get(self.at)?;
        let picked = self.picked_of(items);
        if !item.several {
            picked.options.clear();
        }
        picked.own = Some(own);
        self.go_on(items)
    }

    fn picked_of(&mut self, items: &[Item]) -> &mut Picked {
        self.picked.resize(items.len(), Picked::default());
        &mut self.picked[self.at]
    }

    /// Of several answers, the person sees all before they are sent.
    fn go_on(&mut self, items: &[Item]) -> Option<Vec<Picked>> {
        if items.len() == 1 || self.at == items.len() {
            return Some(self.picked.clone());
        }
        self.at += 1;
        None
    }

    pub(super) fn show(&self, asked: &Asked, is_open: bool, is_answering: bool) -> Asks {
        let mut asks = self.ask(&asked.question);
        asks.id.clone_from(&asked.id);
        if let Some(subagent) = &asked.subagent {
            let who = Part::Detail(say!("Subagent").to_owned(), name_of(subagent));
            asks.parts.insert(0, who);
        }
        let is_unclear = matches!(asked.question, Question::Unclear { .. });
        asks.says = if !is_open {
            Some(say!("Connecting"))
        } else if is_answering {
            Some(say!("Sending your answer"))
        } else if is_unclear {
            Some(say!("Something is not shown here"))
        } else if !asked.can_answer {
            Some(say!("Only the terminal can answer this now"))
        } else {
            return asks;
        };
        asks.buttons.clear();
        if is_open && !is_answering {
            asks.button(Press::Terminal, say!("Answer in the terminal"));
        }
        asks
    }

    fn ask(&self, question: &Question) -> Asks {
        let mut asks = Asks::default();
        match question {
            Question::Choose { items } => match items.get(self.at) {
                Some(item) => self.show_item(item, items.len(), &mut asks),
                None => self.show_answers(items, &mut asks),
            },
            Question::Permit {
                operation,
                details,
                for_conversation,
            } => {
                let (title, what) = permission(operation);
                title.clone_into(&mut asks.title);
                asks.part(Part::Code(everything(&what)));
                for detail in details {
                    let (name, text) = (name_of(&detail.name), everything(&detail.text));
                    asks.part(Part::Detail(name, text));
                }
                asks.button(Press::Yes, say!("Yes"));
                if !for_conversation.is_empty() {
                    let all = list(for_conversation.iter().map(covers));
                    asks.buttons.push(Button {
                        press: Press::YesForConversation,
                        label: say!("Yes, for this conversation"),
                        about: Some(all),
                        is_main: false,
                    });
                }
                asks.button(Press::No, say!("No"));
            }
            Question::Plan { text } => {
                say!("The agent has a plan").clone_into(&mut asks.title);
                asks.part(Part::Blocks(blocks(text)));
                asks.button(Press::Yes, say!("Approve the plan"));
            }
            Question::Unclear { text } => {
                say!("The agent asks something").clone_into(&mut asks.title);
                asks.part(Part::Text(everything(text)));
            }
        }
        asks
    }

    fn show_item(&self, item: &Item, all: usize, asks: &mut Asks) {
        let none = Picked::default();
        let picked = self.picked.get(self.at).unwrap_or(&none);
        asks.title = one_line(&item.header);
        asks.part(Part::Text(everything(&item.text)));
        if all > 1 {
            asks.step = Some(say!("{at} of {all}", at = self.at + 1, all));
        }
        let choices = item.options.iter().enumerate().map(|(at, option)| Choice {
            label: one_line(&option.label),
            about: everything(&option.about),
            is_picked: picked.options.contains(&at),
        });
        asks.choices = choices.collect();
        asks.several = item.several;
        if *picked != none {
            if all > 1 {
                asks.button(Press::Next, say!("Next"));
            } else {
                asks.button(Press::Next, say!("Send the answer"));
            }
        }
        if self.at > 0 {
            asks.button(Press::Back, say!("Back"));
        }
    }

    fn show_answers(&self, items: &[Item], asks: &mut Asks) {
        say!("Your answers").clone_into(&mut asks.title);
        for (item, picked) in items.iter().zip(&self.picked) {
            let options = picked.options.iter().filter_map(|&at| item.options.get(at));
            let labels = options.map(|option| one_line(&option.label));
            let answers: Vec<_> = labels
                .chain(picked.own.as_deref().map(everything))
                .collect();
            asks.part(Part::Detail(everything(&item.text), answers.join(", ")));
        }
        asks.button(Press::Next, say!("Send the answers"));
        asks.button(Press::Back, say!("Back"));
    }
}

/// In one line, and every character of it can be seen.
fn name_of(text: &str) -> String {
    one_line(&everything(text))
}

/// All of a tool is said in words, because its name alone looks like less.
fn covers(covered: &Covered) -> String {
    match covered {
        Covered::Commands { rule: None } => say!("Every command in the shell").to_owned(),
        Covered::Commands { rule: Some(rule) } => name_of(rule),
        Covered::Tool { name, rule: None } => say!("Every use of {tool}", tool = name_of(name)),
        Covered::Tool {
            name,
            rule: Some(rule),
        } => format!("{}: {}", name_of(name), name_of(rule)),
    }
}

fn permission(operation: &Operation) -> (&'static str, String) {
    let title = match operation {
        Operation::Command { .. } => say!("May the agent run this command?"),
        Operation::Edit { .. } => say!("May the agent change this?"),
        Operation::Read { .. } => say!("May the agent read this?"),
        Operation::Web { .. } => say!("May the agent ask the web for this?"),
        Operation::Subagent { .. } => say!("May the agent start a subagent?"),
        Operation::Skill { .. } => say!("May the agent use this skill?"),
        Operation::Other { .. } => say!("May the agent use this tool?"),
    };
    let what = match operation {
        Operation::Edit { paths } => paths.join("\n"),
        _ => operation.describe().1,
    };
    (title, what)
}
