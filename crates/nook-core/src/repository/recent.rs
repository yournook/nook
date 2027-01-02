//! What nook found out last about each repository, for who asks again and again. It keeps a few
//! answers for each of them, so it fits any number of projects.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Two branches count for a project, the default one and the one that tasks start from, each here
/// and on GitHub.
const EACH: usize = 4;

pub(crate) struct Recent<K, V>(Mutex<BTreeMap<PathBuf, Vec<(K, V)>>>);

impl<K: PartialEq, V: Clone> Recent<K, V> {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    fn all(&self) -> MutexGuard<'_, BTreeMap<PathBuf, Vec<(K, V)>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn get(&self, repo: &Path, key: &K) -> Option<V> {
        let all = self.all();
        let (_, value) = all.get(repo)?.iter().find(|(of, _)| of == key)?;
        Some(value.clone())
    }

    pub(crate) fn keep(&self, repo: &Path, key: K, value: V) {
        let mut all = self.all();
        let of_repo = all.entry(repo.to_owned()).or_default();
        of_repo.retain(|(of, _)| *of != key);
        of_repo.insert(0, (key, value));
        of_repo.truncate(EACH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_repository_keeps_its_last_answers_whatever_the_others_ask() {
        let recent = Recent::new();
        let repos: Vec<PathBuf> = (0..1000).map(|it| format!("{it}").into()).collect();
        for key in 0..=EACH {
            for repo in &repos {
                recent.keep(repo, key, key);
            }
        }
        for repo in &repos {
            assert_eq!(recent.get(repo, &0), None, "nobody has asked for it lately");
            assert!((1..=EACH).all(|key| recent.get(repo, &key) == Some(key)));
        }
        recent.keep(&repos[0], 1, 7);
        recent.keep(&repos[0], 9, 9);
        assert_eq!(recent.get(&repos[0], &1), Some(7));
        assert_eq!(recent.get(&repos[0], &3), Some(3), "the key was there once");
    }
}
