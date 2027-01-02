//! Tests of a conversation as a chat, with a fake Claude Code. They protect
//! `docs/security-model.md#an-answer-in-a-conversation`.

mod common;

use std::fs;

use common::LONG;
use common::project::Project;
use nook_client::{SessionWriter, Subscription};
use nook_core::service::protocol::{ErrorCode, Request, Response};
use nook_protocol::chat::{
    AgentOf, AnswerOutcome, CallEnd, EntryKind, Question, Reply, TextOutcome, Turn,
};
use nook_protocol::lead::LeadOf;
use nook_protocol::operation::Operation;
use nook_test_support::{TempHome, Terminal, fakes, write_executable};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

fn project(kind: &str) -> Project {
    let home = TempHome::new();
    let agent = home.path().join("claude");
    write_executable(
        &agent,
        &format!("#!/bin/sh\nexec '{}' lead \"$@\"\n", fakes()),
    );
    let settings = format!(
        "[[agent]]\nname = \"claude\"\n{kind}command = \"{{home}}/claude\"\n\
         args = [\"--\", \"{{prompt}}\"]\ninteractive_args = [\"--talks\", \"--\", \"{{prompt}}\"]\n"
    );
    Project::create(home, &[], &settings)
}

/// What a client with a chat does.
struct Chat<'a> {
    project: &'a Project,
    of: AgentOf,
    messages: Subscription,
    _stays: SessionWriter,
    recording: String,
    turn: Option<Turn>,
    entries: Vec<EntryKind>,
}

impl<'a> Chat<'a> {
    fn open(project: &'a Project, of: AgentOf) -> Self {
        let (messages, stays) = project.connection().follow_chat(of.clone(), 100).unwrap();
        Self {
            project,
            of,
            messages,
            _stays: stays,
            recording: String::new(),
            turn: None,
            entries: Vec::new(),
        }
    }

    fn until(&mut self, is_it: impl Fn(&Self) -> bool) {
        while !is_it(self) {
            match self.messages.next().unwrap() {
                Response::ChatNow(now) => {
                    self.recording = now.recording;
                    self.turn = Some(now.turn);
                }
                Response::ChatEntries { from, entries, .. } => {
                    self.entries.truncate(usize::try_from(from).unwrap());
                    self.entries
                        .extend(entries.into_iter().map(|entry| entry.what));
                }
                other => panic!("no part of a chat: {other:?}"),
            }
        }
    }

    fn until_said(&mut self, answer: &str) {
        let text = answer.to_owned();
        let answer = EntryKind::Agent { text };
        self.until(|it| it.entries.contains(&answer) && it.turn == Some(Turn::Ready));
    }

    fn says(&self, id: &str, text: &str) -> TextOutcome {
        let request = Request::SayToAgent {
            of: self.of.clone(),
            recording: self.recording.clone(),
            id: id.to_owned(),
            text: text.to_owned(),
            erase: false,
        };
        match self.project.connection().request(&request).unwrap() {
            Response::AgentTold { outcome } => outcome,
            other => panic!("no outcome: {other:?}"),
        }
    }

    /// Waits for the question whether the agent may do something, and returns its ID.
    fn until_asked(&mut self, wanted: &str) -> String {
        self.until(|it| matches!(it.turn, Some(Turn::Asks(_))));
        let Some(Turn::Asks(asked)) = &self.turn else {
            unreachable!()
        };
        let Question::Permit { operation, .. } = &asked.question else {
            panic!("another question: {asked:?}");
        };
        let command = wanted.to_owned();
        assert_eq!(operation, &Operation::Command { command });
        asked.id.clone()
    }

    fn answers(&self, question: &str, reply: Reply) -> AnswerOutcome {
        let request = Request::AnswerAgent {
            of: self.of.clone(),
            question: question.to_owned(),
            reply,
        };
        match self.project.connection().request(&request).unwrap() {
            Response::AgentAnswered { outcome } => outcome,
            other => panic!("no outcome: {other:?}"),
        }
    }
}

fn yes() -> Reply {
    Reply::Yes {
        for_conversation: false,
    }
}

/// A person who talks with the lead in the terminal too.
fn lead(project: &Project) -> Terminal {
    let terminal = project.open(&["lead"], 40, 240);
    terminal.wait_for_text(LONG, "is new");
    terminal
}

fn of_lead() -> AgentOf {
    AgentOf::Lead(LeadOf::Project("app".parse().unwrap()))
}

#[test]
fn a_person_talks_with_a_lead_and_allows_what_it_asks_for() {
    let project = project("kind = \"claude-code\"\n");
    let terminal = lead(&project);
    let mut chat = Chat::open(&project, of_lead());
    chat.until(|it| it.turn == Some(Turn::Ready));

    for (id, text) in [("1", "hello"), ("2", "日本語"), ("3", "hello")] {
        assert_eq!(chat.says(id, text), TextOutcome::Taken);
        chat.until_said(&format!("answer to <{text}>"));
    }
    assert_eq!(chat.says("3", "hello"), TextOutcome::Taken);
    assert_eq!(chat.says("4", "/clear"), TextOutcome::Command);
    let now = std::mem::replace(&mut chat.recording, "another".to_owned());
    assert_eq!(chat.says("3", "hello"), TextOutcome::OtherProgram);
    chat.recording = now;

    assert_eq!(chat.says("5", "ask echo yes > allowed"), TextOutcome::Taken);
    let id = chat.until_asked("echo yes > allowed");
    assert_eq!(chat.says("6", "1"), TextOutcome::Asks);
    assert_eq!(chat.answers(&id, yes()), AnswerOutcome::Taken);
    chat.until_said("answer to <ask echo yes > allowed>");
    let allowed = fs::read_to_string(project.repo.path().join("allowed"));
    assert_eq!(allowed.unwrap(), "yes\n");

    assert_eq!(chat.says("7", "ask echo no > refused"), TextOutcome::Taken);
    let refused = chat.until_asked("echo no > refused");
    assert_eq!(chat.answers(&id, yes()), AnswerOutcome::AlreadyAnswered);
    let why = "Not now.".to_owned();
    assert_eq!(
        chat.answers(&refused, Reply::No { why }),
        AnswerOutcome::Taken
    );
    chat.until_said("answer to <ask echo no > refused>");
    assert!(!project.repo.path().join("refused").exists());

    let ends = chat.entries.iter().filter_map(|entry| match entry {
        EntryKind::Did { operations } => operations[0].end,
        _ => None,
    });
    let ends: Vec<_> = ends.collect();
    assert_eq!(ends, [CallEnd::Succeeded, CallEnd::Refused]);
    let hello = EntryKind::Person {
        text: "hello".to_owned(),
    };
    // The third time was the same text as the second time, sent again.
    assert_eq!(chat.entries.iter().filter(|it| **it == hello).count(), 2);

    // The terminal is the same conversation.
    terminal.wait_for_text(LONG, "answer to <ask echo no > refused>");
}

/// A lead has the rights of its person, but it does not speak for them.
#[test]
fn a_lead_cannot_get_into_a_conversation() {
    let project = project("kind = \"claude-code\"\n");
    project.prints(&["group", "add", "shop"]);
    let terminal = lead(&project);
    for (command, instead) in [
        ("lead", "run `nook run` there"),
        ("lead --group shop", "run `nook run` there"),
        (
            "run --interactive hello",
            "`nook run` starts an agent that works on its own",
        ),
    ] {
        terminal.send(format!("run clear; '{NOOK}' {command}\r").as_bytes());
        terminal.wait_for_text(LONG, &format!("{command}>"));
        let shown = terminal.screen_text();
        for part in ["only a person can do this, and no agent for them", instead] {
            assert!(shown.contains(part), "{command}: {shown}");
        }
    }
    assert!(project.tasks().is_empty(), "nothing was made before");
}

#[test]
fn a_person_talks_with_the_agent_of_a_task() {
    let project = project("kind = \"claude-code\"\n");
    let terminal = project.open(&["run", "--interactive", "ask echo yes > allowed"], 40, 240);
    terminal.wait_for_text(LONG, "may I run <echo yes > allowed>?");
    let of = AgentOf::Task {
        project: "app".parse().unwrap(),
        task: common::task_id(1),
    };
    let mut chat = Chat::open(&project, of);
    let id = chat.until_asked("echo yes > allowed");
    assert_eq!(chat.answers(&id, yes()), AnswerOutcome::Taken);
    chat.until_said("answer to <ask echo yes > allowed>");
}

#[test]
fn an_agent_without_a_chat_says_so() {
    let project = project("");
    let _terminal = lead(&project);
    let (mut messages, _stays) = project.connection().follow_chat(of_lead(), 100).unwrap();
    match messages.next().unwrap() {
        Response::Error { code, .. } => assert_eq!(code, ErrorCode::NoChat),
        other => panic!("no error: {other:?}"),
    }
}
