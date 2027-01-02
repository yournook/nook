//! A conversation with an agent as a chat: what was said, what the agent asks, and the answer of
//! the person. It is the same conversation as in the terminal of the agent, which stays there.

pub use nook_agent::chat::{
    CallEnd, Choice, Covered, Detail, Done, Entry, EntryKind, Item, Picked, Question, Reply,
};
use serde::{Deserialize, Serialize};

use crate::lead::LeadOf;
use crate::project::ProjectName;
use crate::task::TaskId;

/// With whom a person talks.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AgentOf {
    Task { project: ProjectName, task: TaskId },
    Lead(LeadOf),
}

impl AgentOf {
    #[must_use]
    pub fn project(&self) -> Option<&ProjectName> {
        match self {
            Self::Task { project, .. } => Some(project),
            Self::Lead(of) => of.project(),
        }
    }
}

/// What a person can do in the chat now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatNow {
    /// The ID of the program of the agent, as in
    /// [`SessionPlace`](crate::protocol::SessionPlace).
    pub recording: String,
    #[serde(flatten)]
    pub turn: Turn,
    /// Somebody typed in the terminal and did not send it. A text from the chat would become one
    /// with it.
    pub has_unsent_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "turn", rename_all = "snake_case")]
pub enum Turn {
    Starting,
    /// A text that it gets now waits until the agent looks at it.
    Working,
    /// It waits for the next text.
    Ready,
    Asks(Box<Asked>),
    /// The terminal shows something that nook does not know, such as a menu.
    Unclear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// An answer names it, so that it never goes to another question.
    pub id: String,
    /// `false` once somebody typed in the terminal while this was open there, because nobody knows
    /// what they picked. Also once nook left the question of a subagent to the terminal.
    pub can_answer: bool,
    /// The kind of the subagent that asks, which the agent started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    #[serde(flatten)]
    pub question: Question,
}

/// What became of the answer to a question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerOutcome {
    /// The record of the agent says so.
    Taken,
    /// The record of the agent did not say in time that it took the answer.
    NotTaken,
    /// The question is not open anymore.
    AlreadyAnswered,
    /// See [`Asked::can_answer`].
    InTerminal,
}

/// What became of a text for an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextOutcome {
    /// The agent itself said that it got this text.
    Taken,
    /// The agent did not say so in time. The text can be in its field.
    NotTaken,
    /// Nothing was typed because of [`ChatNow::has_unsent_text`].
    Unsent,
    /// Nothing was typed because the agent asks something, and the text could become the answer.
    Asks,
    /// Nothing was typed because the agent would take the text for a command.
    Command,
    /// Nothing was typed because nook does not know what the terminal would do with it.
    Unclear,
    /// Nothing was typed because the program that the text was for has ended, and another one goes
    /// on with the conversation. The agent can have got the text before.
    OtherProgram,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{
        AgentOf, AnswerOutcome, Asked, CallEnd, ChatNow, Choice, Covered, Detail, Done, Entry,
        EntryKind, Item, Picked, Question, Reply, TextOutcome, Turn,
    };
    use crate::lead::LeadOf;
    use crate::operation::Operation;
    use crate::protocol::samples::Samples;
    use crate::protocol::{Request, Response};
    use crate::task::TaskId;

    fn task() -> AgentOf {
        AgentOf::Task {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
        }
    }

    fn requests() -> Vec<Request> {
        let answer = |reply| Request::AnswerAgent {
            of: task(),
            question: "5f3a".to_owned(),
            reply,
        };
        let (one, own) = (vec![1], Some("On paper".to_owned()));
        let picked = Reply::Choose {
            items: vec![
                Picked {
                    options: one,
                    own: None,
                },
                Picked {
                    options: Vec::new(),
                    own,
                },
            ],
        };
        vec![
            Request::FollowChat {
                of: task(),
                last: 200,
            },
            Request::FollowChat {
                of: AgentOf::Lead(LeadOf::Project("app".parse().unwrap())),
                last: 200,
            },
            Request::FollowChat {
                of: AgentOf::Lead(LeadOf::Group("group-x4f2k9".parse().unwrap())),
                last: 200,
            },
            answer(picked),
            answer(Reply::Yes {
                for_conversation: true,
            }),
            Request::AnswerAgent {
                of: AgentOf::Lead(LeadOf::Project("app".parse().unwrap())),
                question: "5f3a".to_owned(),
                reply: Reply::Yes {
                    for_conversation: false,
                },
            },
            answer(Reply::No {
                why: "Use the tool of the project.".to_owned(),
            }),
            Request::SayToAgent {
                of: task(),
                recording: "00c0ffee".to_owned(),
                id: "9c1d".to_owned(),
                text: "Go on.\nAnd test it.".to_owned(),
                erase: false,
            },
            Request::BreakOffAgent {
                of: task(),
                recording: "00c0ffee".to_owned(),
            },
        ]
    }

    fn questions() -> Vec<Question> {
        vec![
            Question::Choose {
                items: vec![Item {
                    header: "Count".to_owned(),
                    text: "Where should the count be kept?".to_owned(),
                    options: vec![
                        Choice {
                            label: "Database".to_owned(),
                            about: "Survives a restart".to_owned(),
                        },
                        Choice {
                            label: "Memory".to_owned(),
                            about: String::new(),
                        },
                    ],
                    several: false,
                }],
            },
            Question::Permit {
                operation: Operation::Command {
                    command: "npm run lint".to_owned(),
                },
                details: vec![Detail {
                    name: "description".to_owned(),
                    text: "Check the style".to_owned(),
                }],
                for_conversation: vec![
                    Covered::Commands {
                        rule: Some("npm run *".to_owned()),
                    },
                    Covered::Tool {
                        name: "WebSearch".to_owned(),
                        rule: None,
                    },
                ],
            },
            Question::Plan {
                text: "1. Count".to_owned(),
            },
            Question::Unclear {
                text: "Which one?".to_owned(),
            },
        ]
    }

    fn entries() -> Vec<Entry> {
        let did = |command: &str, end| Done {
            operation: Operation::Command {
                command: command.to_owned(),
            },
            end,
        };
        let kinds = [
            EntryKind::Person {
                text: "Count the visits.".to_owned(),
            },
            EntryKind::Did {
                operations: vec![
                    did("ls", Some(CallEnd::Succeeded)),
                    did("make", Some(CallEnd::Failed)),
                    did("rm a", Some(CallEnd::Refused)),
                    did("npm test", None),
                ],
            },
            EntryKind::Answered {
                question: "Where?".to_owned(),
                answer: Some("Memory".to_owned()),
            },
            EntryKind::Answered {
                question: "Which?".to_owned(),
                answer: None,
            },
            EntryKind::Planned {
                text: "1. Count".to_owned(),
                is_approved: true,
            },
            EntryKind::Agent {
                text: "**Done.**".to_owned(),
            },
            EntryKind::NotShown,
        ];
        (40..)
            .zip(kinds)
            .map(|(number, what)| Entry {
                number,
                at: (number != 46).then(|| UNIX_EPOCH + Duration::from_millis(1_798_881_442_576)),
                what,
            })
            .collect()
    }

    #[must_use]
    pub fn all() -> Samples {
        let asks = |question| {
            let is_subagent = matches!(question, Question::Permit { .. });
            Turn::Asks(Box::new(Asked {
                id: "5f3a".to_owned(),
                can_answer: true,
                subagent: is_subagent.then(|| "general-purpose".to_owned()),
                question,
            }))
        };
        let turns = [Turn::Starting, Turn::Working, Turn::Ready, Turn::Unclear];
        let turns = turns.into_iter().chain(questions().into_iter().map(asks));
        let mut responses = vec![Response::ChatEntries {
            from: 40,
            entries: entries(),
            has_earlier: true,
        }];
        responses.extend(turns.map(|turn| {
            let has_unsent_text = turn == Turn::Ready;
            Response::ChatNow(ChatNow {
                recording: "00c0ffee".to_owned(),
                turn,
                has_unsent_text,
            })
        }));
        let answers = [
            AnswerOutcome::Taken,
            AnswerOutcome::NotTaken,
            AnswerOutcome::AlreadyAnswered,
            AnswerOutcome::InTerminal,
        ];
        responses.extend(answers.map(|outcome| Response::AgentAnswered { outcome }));
        let texts = [
            TextOutcome::Taken,
            TextOutcome::NotTaken,
            TextOutcome::Unsent,
            TextOutcome::Asks,
            TextOutcome::Command,
            TextOutcome::Unclear,
            TextOutcome::OtherProgram,
        ];
        responses.extend(texts.map(|outcome| Response::AgentTold { outcome }));
        responses.push(Response::AgentBrokenOff { was_working: true });
        responses.push(Response::PersonAnswered { reply: None });
        let yes = Reply::Yes {
            for_conversation: false,
        };
        responses.push(Response::PersonAnswered { reply: Some(yes) });
        Samples {
            requests: requests(),
            responses,
            ..Samples::default()
        }
    }
}
