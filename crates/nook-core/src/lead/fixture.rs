//! The program of a lead without a process, for the tests of what is decided about it.

use std::sync::Arc;
use std::time::Duration;

use nook_agent::{Message, Said};
use nook_shell::Rules;
use nook_test_support::{TempHome, TestRepo, system_path};

use super::program::{Heard, Program};
use super::record::Talk;
use crate::activity::Session;
use crate::environment::Environment;
use crate::operation::Guard;
use crate::project::Project;
use crate::terminal::{Host, Terminal, channel};

/// What a lead says that is about to wait for the person.
pub(super) const ENDS: Said = Said::Ends { last_message: None };

/// A program that has just started, and whose terminal and hook a test plays.
pub(super) struct Played {
    pub(super) program: Arc<Program>,
    pub(super) terminal: Terminal,
    _host: Host,
    _home: TempHome,
}

impl Played {
    /// One with this hook `secret`.
    pub(super) fn new(secret: &str) -> Self {
        Self::in_talk(secret, &Talk::new(1))
    }

    /// One whose hook may not tell of messages, for this reason.
    pub(super) fn doubted(why: &str) -> Self {
        Self::with("secret", &Talk::new(1), Some(why.to_owned()))
    }

    pub(super) fn in_talk(secret: &str, talk: &Talk) -> Self {
        Self::with(secret, talk, None)
    }

    fn with(secret: &str, talk: &Talk, doubt: Option<String>) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let environment = Environment::from_iter([("PATH", system_path())]);
        let (nook, rules) = (home.nook_dir(), Rules::default());
        let guard = Guard::new(rules, &nook, repo.path(), &environment, true).unwrap();
        let project = Project {
            name: "app".parse().unwrap(),
            display_name: "app".parse().unwrap(),
            git_dir: repo.path().join(".git"),
        };
        let (host, terminal) = channel();
        terminal.watch.begin_session(false);
        let said = vec!["Said.".to_owned()];
        let secret = secret.to_owned();
        Self {
            program: Program::new(
                secret,
                terminal.clone(),
                guard,
                ("app".to_owned(), vec![project]),
                talk,
                (said, doubt),
            ),
            terminal,
            _host: host,
            _home: home,
        }
    }

    /// Its screen rests, and has done so for a while.
    pub(super) fn rests(&self) {
        self.terminal.watch.in_session(|session, now| {
            let time = Duration::from_mins(1);
            *session = Session::new(now - time, false);
            session.passes(time);
        });
    }

    /// Its hook says this and nothing of the conversation.
    pub(super) fn hears(&self, said: Said) -> Option<Heard> {
        self.hears_with(None, said)
    }

    /// The same with this `text` of a message.
    pub(super) fn hears_with(&self, text: Option<&str>, said: Said) -> Option<Heard> {
        let (session, transcript) = (None, None);
        self.program.hear(&Message {
            session,
            transcript,
            text: text.map(str::to_owned),
            said,
        })
    }
}
