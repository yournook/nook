//! What Git said about a repository last, for who asks again and again.
//!
//! Each repository has its own answers, so that many projects do not push out those of each other.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// More than one look at a project needs.
const EACH: usize = 16;

type Answers<K, V> = BTreeMap<PathBuf, Vec<(K, V)>>;

pub(crate) struct Kept<K, V>(Mutex<Answers<K, V>>);

impl<K: PartialEq, V: Clone> Kept<K, V> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    pub(crate) fn get(&self, repo: &Path, key: &K) -> Option<V> {
        let kept = self.lock();
        let mut answers = kept.get(repo)?.iter();
        answers.find_map(|(of, answer)| (of == key).then(|| answer.clone()))
    }

    pub(crate) fn keep(&self, repo: &Path, key: K, answer: V) {
        let mut kept = self.lock();
        let answers = kept.entry(repo.to_owned()).or_default();
        answers.retain(|(of, _)| *of != key);
        answers.insert(0, (key, answer));
        answers.truncate(EACH);
    }

    fn lock(&self) -> MutexGuard<'_, Answers<K, V>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
