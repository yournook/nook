//! Checks of one commit that have the same name, such as the job of a workflow that runs for
//! the push and for the pull request, or names that differ only in what was cleaned away.
//!
//! Each gets its job into its name, so that the person and the agent can tell them apart. The
//! job is another one after a rerun, so what compares one answer of GitHub with the next goes
//! by the name that GitHub has, and by the job.

use std::collections::{HashMap, HashSet};

use super::status::{PullRequestCheck, PullRequestStatus};
use crate::text::SHORT;

/// Gives each of `checks`, which are all of one commit, a name of its own, also anew after
/// one of them was added or left out.
pub(super) fn tell_apart(checks: &mut [PullRequestCheck]) {
    let mut times: HashMap<String, usize> = HashMap::new();
    for check in checks.iter_mut() {
        if let Some(name) = check.alike.take() {
            check.name = name;
        }
        *times.entry(check.name.clone()).or_default() += 1;
    }
    // A check can be named as another one is told apart, which takes that name.
    let mut taken: HashSet<String> = times.keys().cloned().collect();
    for check in checks.iter_mut().filter(|check| times[&check.name] > 1) {
        let job = check.job.map(|job| format!("job {job}"));
        let job = job.unwrap_or_else(|| "no job".to_owned());
        let mut name = with_which(&check.name, &job);
        let mut count = 1;
        while !taken.insert(name.clone()) {
            count += 1;
            name = with_which(&check.name, &format!("{job}, {count}"));
        }
        check.alike = Some(std::mem::replace(&mut check.name, name));
    }
}

/// `name` with `which` of its checks it is, cut so that both are not longer than a name is.
fn with_which(name: &str, which: &str) -> String {
    let which = format!(" ({which})");
    // What says which one is plain ASCII, and short.
    let name: String = name.chars().take(SHORT - which.len()).collect();
    format!("{}{which}", name.trim_end())
}

impl PullRequestCheck {
    /// The name that GitHub has for it, which another check can have too.
    pub(crate) fn on_github(&self) -> &str {
        self.alike.as_deref().unwrap_or(&self.name)
    }

    /// Whether this check can be `known` of an earlier answer about the same commit: GitHub
    /// has the same name for both, and it is the same job, or one took the place of the other.
    /// Then neither job is one of those that `stayed`, which both answers list.
    pub(crate) fn follows(&self, known: &Self, stayed: &[Option<u64>]) -> bool {
        self.on_github() == known.on_github()
            && (self.job == known.job
                || !stayed.contains(&self.job) && !stayed.contains(&known.job))
    }
}

impl PullRequestStatus {
    /// The jobs that both this answer and the one `before` it list.
    pub(crate) fn stayed(&self, before: &Self) -> Vec<Option<u64>> {
        let listed = |job: &Option<u64>| before.checks.iter().any(|known| known.job == *job);
        let jobs = self.checks.iter().map(|check| check.job);
        jobs.filter(listed).collect()
    }
}

#[cfg(test)]
mod tests;
