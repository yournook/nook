//! Finds in the record of an agent what became of a question.

use std::collections::{HashMap, HashSet};
use std::future::pending;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use nook_agent::chat::{CallKey, Noted};
use tokio::time::sleep;

use super::asking::Record;
use super::record::{LOOK_AGAIN, Tail};

/// What the record says of the call that the agent asked about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Seen {
    /// `None` if the record does not say what was decided.
    pub(super) allowed: Option<bool>,
    pub(super) answers: Vec<(String, String)>,
}

/// An agent can ask the same twice at once. So each call belongs to one question. A clone is the
/// same.
#[derive(Debug, Clone, Default)]
pub(super) struct Claims(Arc<Mutex<Claimed>>);

#[derive(Debug, Default)]
struct Claimed {
    /// The oldest first.
    questions: Vec<Waits>,
    /// The question that a call of a record belongs to.
    calls: HashMap<(PathBuf, String), String>,
}

#[derive(Debug)]
struct Waits {
    question: String,
    record: PathBuf,
    key: CallKey,
    /// Whether the record has a call with the same input. Then no other one can be it.
    has_own_call: bool,
    is_answered: bool,
}

impl Claims {
    pub(super) fn is_answered(&self, question: &str) {
        for waits in &mut self.lock().questions {
            waits.is_answered |= waits.question == question;
        }
    }

    fn has_own_call(&self, question: &str) {
        for waits in &mut self.lock().questions {
            waits.has_own_call |= waits.question == question;
        }
    }

    fn wait(&self, question: &str, record: &Path, key: &CallKey) {
        let mut claimed = self.lock();
        if !claimed.questions.iter().any(|it| it.question == question) {
            claimed.questions.push(Waits {
                question: question.to_owned(),
                record: record.to_owned(),
                key: key.clone(),
                has_own_call: false,
                is_answered: false,
            });
        }
    }

    /// Nobody asks any more. An answer that is on its way still needs its proof.
    pub(super) fn asks_no_more(&self, question: &str) {
        self.retain(|it| it.is_answered || it.question != question);
    }

    pub(super) fn forget(&self, question: &str) {
        self.retain(|it| it.question != question);
    }

    fn retain(&self, keeps: impl FnMut(&Waits) -> bool) {
        let mut claimed = self.lock();
        claimed.questions.retain(keeps);
        if claimed.questions.is_empty() {
            claimed.calls.clear();
        }
    }

    /// Whether the call is the one that `question` is about. Of several questions, it is that with
    /// the same input, then one that a person has answered, and then the oldest.
    fn is_about(&self, question: &str, record: &Path, call: &str, key: &CallKey) -> bool {
        let mut claimed = self.lock();
        let of_record = (record.to_owned(), call.to_owned());
        if let Some(known) = claimed.calls.get(&of_record) {
            return known == question;
        }
        let fits = |waits: &&Waits| {
            let is_same = waits.key.input == key.input;
            waits.record == record
                && (is_same || !waits.has_own_call && waits.key.is_same_call(key))
        };
        let fitting = claimed.questions.iter().filter(fits);
        let first = fitting.min_by_key(|waits| (waits.key.input != key.input, !waits.is_answered));
        let Some(first) = first.map(|waits| waits.question.clone()) else {
            return false;
        };
        let is_it = first == question;
        claimed.calls.insert(of_record, first);
        is_it
    }

    fn lock(&self) -> MutexGuard<'_, Claimed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub(super) struct Proof {
    question: String,
    /// `None` if the agent has named no record. Then there is never a proof.
    record: Option<(Tail, Record)>,
    key: CallKey,
    /// The calls that could be the one that it asked about.
    calls: HashMap<String, CallKey>,
    /// Those that had begun before it asked.
    begun: HashSet<String>,
    claims: Claims,
}

impl Proof {
    pub(super) fn new(
        question: &str,
        record: Option<Record>,
        key: CallKey,
        claims: &Claims,
    ) -> Self {
        if let Some(record) = &record {
            claims.wait(question, &record.path, &key);
        }
        Self {
            question: question.to_owned(),
            record: record.map(|it| (Tail::around(it.path.clone(), it.len), it)),
            key,
            calls: HashMap::new(),
            begun: HashSet::new(),
            claims: claims.clone(),
        }
    }

    /// Waits until the agent goes on with what it asked about. With `to_its_end`, until that has
    /// ended, which is when the record has the answers to a question.
    pub(super) async fn seen(&mut self, to_its_end: bool) -> Seen {
        let Some((mut tail, record)) = self.record.take() else {
            return pending().await;
        };
        loop {
            let news = tail.read_new().await;
            for line in news.lines {
                let noted = line.text.map_or_else(Vec::new, |text| (record.read)(&text));
                let is_new = line.end > record.len;
                for it in noted {
                    let begins = matches!(it, Noted::Begins { .. });
                    if let Some(seen) = self.takes(it, is_new, &record.path)
                        && !(begins && to_its_end)
                    {
                        return seen;
                    }
                }
            }
            if !news.goes_on {
                sleep(LOOK_AGAIN).await;
            }
        }
    }

    /// It can do the same again, so what it did before it asked proves nothing.
    fn takes(&mut self, noted: Noted, is_new: bool, record: &Path) -> Option<Seen> {
        let is_mine =
            |id: &str, key: &CallKey| self.claims.is_about(&self.question, record, id, key);
        match noted {
            Noted::Calls { id, call, .. } => {
                if call.key.input == self.key.input {
                    self.claims.has_own_call(&self.question);
                }
                if call.key.is_same_call(&self.key) {
                    self.calls.insert(id, call.key);
                }
                None
            }
            Noted::Begins { id, .. } if !is_new => {
                self.begun.insert(id);
                None
            }
            Noted::Begins { id, key } => {
                (key.is_same_call(&self.key) && is_mine(&id, &key)).then(|| Seen {
                    allowed: Some(true),
                    answers: Vec::new(),
                })
            }
            Noted::Ends {
                id,
                allowed,
                answers,
                ..
            } => {
                let key = self.calls.remove(&id)?;
                let is_it = is_new && !self.begun.contains(&id) && is_mine(&id, &key);
                is_it.then_some(Seen { allowed, answers })
            }
            Noted::Person { .. } | Noted::Agent { .. } | Noted::Unknown { .. } => None,
        }
    }
}
