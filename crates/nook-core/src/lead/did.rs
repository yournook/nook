//! What a lead did without being asked, and when: what is recorded of it, and what a client gets.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::record::Record;
use crate::event::{from_millis, to_millis, unix_millis};

/// How many are kept. The history of each task has its own part for good.
const KEPT: usize = 200;

/// One thing that a lead did by itself, in its [`Record`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Did {
    at_ms: i64,
    conversation: u32,
    /// The call of the lead that it comes from, and the issue that it is about. Nothing is done twice for
    /// both, so a daemon that is killed right after it was recorded does not record it again.
    call: String,
    issue: u64,
    text: String,
    /// Whether it had promised a task for the issue that cannot be made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_refused: bool,
    /// Whether a person has opened the conversation since.
    #[serde(default)]
    is_seen: bool,
}

/// Something that a lead did without being asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadDid {
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// What it did and why. An agent wrote parts of it.
    pub text: String,
    /// Whether nobody has opened the conversation since.
    pub is_new: bool,
}

impl Did {
    pub(crate) fn new(
        at: SystemTime,
        conversation: u32,
        (call, issue): (&str, u64),
        text: String,
    ) -> Self {
        Self {
            at_ms: to_millis(at),
            conversation,
            call: call.to_owned(),
            issue,
            text,
            is_refused: false,
            is_seen: false,
        }
    }

    /// The same, and whether the task that it had promised for the issue `is_refused`.
    pub(crate) fn refused(self, is_refused: bool) -> Self {
        Self { is_refused, ..self }
    }

    fn shown(&self) -> LeadDid {
        LeadDid {
            at: from_millis(self.at_ms),
            text: self.text.clone(),
            is_new: !self.is_seen,
        }
    }
}

impl Record {
    /// Keeps what the lead did, once.
    pub(crate) fn keep_did(&mut self, did: Did) {
        let is_same = |it: &Did| {
            (it.conversation, &it.call, it.issue) == (did.conversation, &did.call, did.issue)
        };
        if self.did.iter().any(is_same) {
            return;
        }
        self.did.push(did);
        let more = self.did.len().saturating_sub(KEPT);
        self.did.drain(..more);
    }

    /// Whether the task that another call than this one had promised for the `issue` was refused.
    pub(crate) fn was_refused(&self, conversation: u32, call: &str, issue: u64) -> bool {
        let mut refused = self.did.iter().filter(|it| it.is_refused);
        refused.any(|it| it.conversation == conversation && it.call != call && it.issue == issue)
    }

    /// What the call with this ID made the lead do, for a person.
    pub(crate) fn did_with(&self, conversation: u32, call: &str) -> Vec<String> {
        let of_it = self.did.iter();
        let of_it = of_it.filter(|it| it.conversation == conversation && it.call == call);
        of_it.map(|it| it.text.clone()).collect()
    }

    /// What the lead did in the `conversation`, the first first, and before that what nobody has seen of
    /// the earlier ones.
    pub(crate) fn all_did(&self, conversation: u32) -> Vec<LeadDid> {
        let all = self.did.iter();
        let all = all.filter(|it| it.conversation == conversation || !it.is_seen);
        all.map(Did::shown).collect()
    }

    /// Notes that a person had what was done until `then` in front of them.
    pub(crate) fn see_did(&mut self, then: SystemTime) {
        let then = to_millis(then);
        self.did_seen_ms = self.did_seen_ms.max(Some(then));
        for did in self.did.iter_mut().filter(|it| it.at_ms <= then) {
            did.is_seen = true;
        }
    }

    /// Whether nobody has opened the conversation since `at`.
    pub(crate) fn is_new(&self, at: SystemTime) -> bool {
        self.did_seen_ms.is_none_or(|seen| to_millis(at) > seen)
    }

    /// Takes everything away, because another project can get the same name.
    pub(crate) fn forget_did(&mut self) {
        self.did.clear();
        self.did_seen_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn at(second: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(second)
    }

    fn did(second: u64, conversation: u32, call: &str, issue: u64) -> Did {
        let text = format!("{conversation} {call} #{issue}");
        Did::new(at(second), conversation, (call, issue), text)
    }

    fn texts(all: &[LeadDid]) -> Vec<(&str, bool)> {
        all.iter().map(|it| (it.text.as_str(), it.is_new)).collect()
    }

    #[test]
    fn the_same_is_kept_once_with_its_first_time_and_only_the_last_ones_stay() {
        let mut record = Record::default();
        for it in [
            did(1, 1, "a", 7),
            did(2, 1, "a", 7),
            did(3, 1, "a", 8),
            did(4, 1, "b", 7),
            did(5, 2, "a", 7),
        ] {
            record.keep_did(it);
        }
        let all: Vec<_> = record.did.iter().map(|it| it.at_ms).collect();
        assert_eq!(all, [1000, 3000, 4000, 5000]);
        assert_eq!(record.did_with(1, "a"), ["1 a #7", "1 a #8"]);
        assert_eq!(record.did_with(2, "a"), ["2 a #7"]);
        // Only another call of the same conversation about the same issue, whose task was refused.
        assert!(!record.was_refused(1, "c", 7));
        for did in std::mem::take(&mut record.did) {
            record.keep_did(did.refused(true));
        }
        for (conversation, call, issue, expected) in [
            (1, "c", 7, true),
            (1, "a", 7, true),
            (1, "a", 8, false),
            (1, "c", 9, false),
            (2, "a", 7, false),
        ] {
            let before = record.was_refused(conversation, call, issue);
            assert_eq!(before, expected, "{conversation} {call} {issue}");
        }

        for issue in 0..200 {
            record.keep_did(did(9, 3, "c", issue));
        }
        assert_eq!(record.did.len(), 200);
        assert_eq!(record.did[0].text, "3 c #0");
    }

    #[test]
    fn what_was_done_until_a_person_looked_is_not_new_and_goes_with_its_conversation() {
        let mut record = Record::default();
        record.keep_did(did(1, 1, "a", 7));
        record.keep_did(did(2, 1, "a", 8));
        record.keep_did(did(3, 1, "a", 9));
        assert!(record.is_new(at(1)), "nobody has looked");
        record.see_did(at(2));
        assert_eq!(
            [1, 2, 3].map(|it| record.is_new(at(it))),
            [false, false, true]
        );
        let seen = [("1 a #7", false), ("1 a #8", false), ("1 a #9", true)];
        assert_eq!(texts(&record.all_did(1)), seen);
        assert_eq!(record.all_did(1)[2].at, at(3));
        record.keep_did(did(4, 2, "b", 7));
        // Nobody has seen the last one of the conversation before.
        let now = [("1 a #9", true), ("2 b #7", true)];
        assert_eq!(texts(&record.all_did(2)), now);
    }
}
