//! Whether Nook merges the pull request of a task by itself. [`Task::merge_by_nook`] is the only
//! place that decides it, for the daemon, which merges, and for every client, which says it.
//!
//! It never allows what [`Task::pull_request_to_merge`] refuses a person. That person reads the
//! dialog before they confirm, and here nobody does. So what they would see and think about, such
//! as the comment of a member, keeps Nook from a merge.
//!
//! An agent can change files, commit, and write messages. None of that may bring about a merge that
//! a person would not have allowed: what weakens the checks of GitHub, or keeps them from running,
//! leaves the merge to a person.

use serde::{Deserialize, Serialize};

use super::readiness::if_open;
use super::{BaseBranch, Checks, MergeQueue, PullRequestState, PullRequestStatus, ReviewVerdict};
use crate::event::{
    ConfigRecorded, DiffSummary, HoldBy, MergeFailed, MergeHeld, MergeStarted, PullRequest,
};
use crate::task::{Task, TaskId, TaskState};

/// The first of these that is so counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ByNook<'a> {
    /// The settings with which the last run started do not ask for it, or the task is closed.
    Off,
    /// A person can still merge it.
    Never(Never<'a>),
    Held(Held),
    NotYet(Wait<'a>),
    /// Once GitHub, asked again, has said the same.
    Now,
}

/// Apart from [`Never::Decided`], this is about the last commit, and over with the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Never<'a> {
    /// A person approved or rejected the task once. What a person had to look at is theirs to
    /// merge.
    Decided,
    /// GitHub refused the merge, for this reason.
    Refused(&'a str),
    /// A person took it out of the merge queue.
    TakenOutOfQueue,
    /// It changes this file, which says what the checks on GitHub do. They ran as the change has
    /// them.
    ChangesCi(&'a str),
    /// The message of one of its commits tells GitHub to run no checks.
    SkipsCi,
    /// The base branch has checks for GitHub, but none ran.
    NothingRan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    ByPerson,
    /// No person started the task in Nook, or gave it what it was asked last.
    NobodyStarted,
    /// One of the two files does not ask for it anymore.
    TurnedOff,
    ProjectStopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait<'a> {
    /// The task is not Passed.
    Verdict,
    /// Something else needs a person first, see [`Task::needs_from_person`].
    Person,
    /// Its pull request would bring in the changes of this task too.
    EarlierTask(TaskId),
    /// It cannot be merged, see [`Task::pull_request_to_merge`].
    Readiness,
    NoAnswer,
    /// It goes into this branch, which is not the one that the task was made for.
    OtherBase(&'a BaseBranch),
    /// This person requested changes, and has neither approved nor taken it back since. A push is
    /// no answer to them here.
    ChangesRequested(&'a str),
    /// Nobody has resolved what this member wrote on a line.
    Comment(&'a str),
    /// GitHub has more checks, reviews, or comments than Nook reads.
    Unread,
    /// Another check can still appear, because the commit is new.
    Checks,
    /// The base branch moved, and GitHub has not decided about that yet.
    BaseMoved,
    /// Nook has not looked yet at what the base branch has on GitHub.
    BaseUnknown,
    /// The base branch on GitHub lacks the commit that the changes were compared with. The pull
    /// request would bring in what is between them, and nobody has judged that.
    StartNotOnGitHub,
}

/// What the events say about it, see [`fold`](crate::task::fold).
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the task"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Merging {
    /// When the last run started.
    is_on: bool,
    /// The branch that the last run was made for.
    base: Option<String>,
    is_turned_off: bool,
    /// Never [`HoldBy::Settings`].
    hold: Option<HoldBy>,
    is_decided: bool,
    ci_file: Option<String>,
    skips_ci: bool,
    /// The commit that was in the merge queue last.
    queued: Option<String>,
    started: Option<MergeStarted>,
    refused: Option<MergeFailed>,
}

impl Merging {
    pub(crate) fn new(hold: Option<HoldBy>, by_label: bool) -> Self {
        Self {
            hold: hold.or(by_label.then_some(HoldBy::Nobody)),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Why GitHub refused the merge, for a client that names the commands in it for another machine.
    pub fn refusal_mut(&mut self) -> Option<&mut String> {
        self.refused.as_mut().map(|refused| &mut refused.detail)
    }

    pub(crate) fn take_config(&mut self, config: &ConfigRecorded) {
        self.is_on = config.auto_merge && config.auto_pull_request;
        self.base.clone_from(&config.base_branch);
        self.is_turned_off = false;
    }

    pub(crate) fn change_hold(&mut self, change: MergeHeld) {
        match (change.by, change.held) {
            (HoldBy::Settings, held) => self.is_turned_off = held,
            (HoldBy::Person, true) => self.hold = Some(HoldBy::Person),
            (HoldBy::Person, false) => self.hold = None,
            (HoldBy::Nobody, true) => self.hold_for_nobody(),
            // Only a person ends it.
            (HoldBy::Nobody, false) => {}
        }
    }

    /// What the task is asked now is from nobody who started it.
    pub(crate) fn hold_for_nobody(&mut self) {
        self.hold.get_or_insert(HoldBy::Nobody);
    }

    /// Nothing takes this back, also not a retry, which forgets the decision itself.
    pub(crate) fn note_decision(&mut self) {
        self.is_decided = true;
    }

    pub(crate) fn note_commit(&mut self, skips_ci: bool) {
        self.skips_ci = skips_ci;
    }

    pub(crate) fn note_changes(&mut self, changes: &DiffSummary) {
        let mut files = changes.files.iter().map(|file| &file.path);
        self.ci_file = files.find(|path| is_about_ci(path)).cloned();
    }

    /// `known` is the one that the task had before.
    pub(crate) fn note_push(&mut self, known: Option<&PullRequest>, pushed: &PullRequest) {
        if known.is_some_and(|known| known.number != pushed.number) {
            (self.queued, self.started, self.refused) = (None, None, None);
        }
    }

    pub(crate) fn note_queue(&mut self, status: &PullRequestStatus) {
        if let MergeQueue::Queued { commit, .. } = &status.merge_queue {
            self.queued = Some(commit.clone());
        }
    }

    pub(crate) fn start(&mut self, started: &MergeStarted) {
        self.started = Some(started.clone());
        self.refused = None;
    }

    pub(crate) fn fail(&mut self, failed: &MergeFailed) {
        self.started = None;
        self.refused = Some(failed.clone());
    }
}

impl Task {
    #[must_use]
    pub fn merge_by_nook(&self, project_is_stopped: bool) -> ByNook<'_> {
        if !self.merging.is_on || self.state.is_closed() {
            return ByNook::Off;
        }
        if let Some(never) = self.never_merged_by_nook() {
            return ByNook::Never(never);
        }
        if let Some(held) = self.merge_held(project_is_stopped) {
            return ByNook::Held(held);
        }
        self.merge_waits_for().map_or(ByNook::Now, ByNook::NotYet)
    }

    /// What GitHub merged is the commit that Nook had begun to merge.
    #[must_use]
    pub fn was_merged_by_nook(&self) -> bool {
        let merged = { self.pull_request_status.as_ref() }
            .filter(|status| status.state == PullRequestState::Merged);
        let started = self.merging.started.as_ref();
        merged
            .zip(started)
            .is_some_and(|(merged, started)| merged.commit == started.commit)
    }

    fn never_merged_by_nook(&self) -> Option<Never<'_>> {
        let merging = &self.merging;
        if merging.is_decided {
            return Some(Never::Decided);
        }
        if let Some(pull_request) = &self.pull_request {
            let refused = { merging.refused.as_ref() }
                .filter(|refused| refused.commit == pull_request.commit);
            if let Some(refused) = refused {
                return Some(Never::Refused(&refused.detail));
            }
            if self.was_taken_out_by_person(pull_request) {
                return Some(Never::TakenOutOfQueue);
            }
        }
        if let Some(file) = &merging.ci_file {
            return Some(Never::ChangesCi(file));
        }
        if merging.skips_ci {
            return Some(Never::SkipsCi);
        }
        self.has_missed_its_checks().then_some(Never::NothingRan)
    }

    /// If GitHub takes it out, the task needs a person, and this is over with the next commit.
    fn was_taken_out_by_person(&self, pull_request: &PullRequest) -> bool {
        let queue = self.pull_request_status.as_ref().map(|it| &it.merge_queue);
        queue == Some(&MergeQueue::NotQueued)
            && self.merging.queued.as_ref() == Some(&pull_request.commit)
    }

    fn has_missed_its_checks(&self) -> bool {
        let Some((pull_request, status)) = self.pull_request.as_ref().zip(self.open_status())
        else {
            return false;
        };
        let has_ended = matches!(
            if_open(pull_request, status).checks,
            Checks::Passed | Checks::None
        );
        has_ended
            && status.had_time_for_checks
            && status.base_now.is_some_and(|base| base.has_checks)
            && !status.has_proof()
    }

    fn open_status(&self) -> Option<&PullRequestStatus> {
        { self.pull_request_status.as_ref() }
            .filter(|status| status.state == PullRequestState::Open)
    }

    fn merge_held(&self, project_is_stopped: bool) -> Option<Held> {
        match self.merging.hold {
            Some(HoldBy::Nobody) => Some(Held::NobodyStarted),
            Some(HoldBy::Person | HoldBy::Settings) => Some(Held::ByPerson),
            None if self.merging.is_turned_off => Some(Held::TurnedOff),
            None => project_is_stopped.then_some(Held::ProjectStopped),
        }
    }

    fn merge_waits_for(&self) -> Option<Wait<'_>> {
        if self.state != TaskState::Passed {
            return Some(Wait::Verdict);
        }
        if self.needs_person() {
            return Some(Wait::Person);
        }
        let mut earlier = self.earlier.iter();
        // One without a commit has nothing that could be merged.
        if let Some(earlier) = earlier.find(|it| !it.is_merged() && it.now.is_some()) {
            return Some(Wait::EarlierTask(earlier.task));
        }
        if self.pull_request_to_merge().is_err() {
            return Some(Wait::Readiness);
        }
        if self.pull_request_unreachable.is_some() {
            return Some(Wait::NoAnswer);
        }
        // One that can be merged has a status.
        let Some(status) = self.open_status() else {
            return Some(Wait::Readiness);
        };
        if self.merging.base.as_deref() != Some(status.base.as_git()) {
            return Some(Wait::OtherBase(&status.base));
        }
        status.keeps_nook_from_merging()
    }
}

impl PullRequestStatus {
    fn keeps_nook_from_merging(&self) -> Option<Wait<'_>> {
        let mut reviews = self.reviews.iter();
        let requests = reviews.find(|it| it.verdict == ReviewVerdict::ChangesRequested);
        if let Some(review) = requests {
            return Some(Wait::ChangesRequested(&review.author));
        }
        // Of the comments on a line, only those that nobody has resolved are known.
        let mut comments = self.comments.iter();
        if let Some(comment) = comments.find(|it| it.by_member && it.path.is_some()) {
            return Some(Wait::Comment(&comment.author));
        }
        if self.has_more {
            return Some(Wait::Unread);
        }
        if !self.had_time_for_checks {
            return Some(Wait::Checks);
        }
        if self.is_before_base_moved {
            return Some(Wait::BaseMoved);
        }
        match self.base_now {
            None => Some(Wait::BaseUnknown),
            Some(base) if !base.has_start => Some(Wait::StartNotOnGitHub),
            Some(_) => None,
        }
    }

    fn has_proof(&self) -> bool {
        self.checks.iter().any(|check| !check.proves_nothing)
    }
}

/// Files that say what the checks of GitHub do. What such a file runs, such as a script, is not
/// known here: a `[[protect]]` rule is for that.
fn is_about_ci(path: &str) -> bool {
    const DIRS: [&str; 5] = [
        ".github/",
        ".circleci/",
        ".buildkite/",
        ".semaphore/",
        ".woodpecker/",
    ];
    const FILES: [&str; 10] = [
        ".appveyor.yml",
        ".cirrus.yml",
        ".drone.yml",
        ".gitlab-ci.yml",
        ".travis.yml",
        ".woodpecker.yml",
        "appveyor.yml",
        "azure-pipelines.yml",
        "bitrise.yml",
        "jenkinsfile",
    ];
    // Some of these services do not care about the case.
    let path = path.to_lowercase();
    DIRS.iter().any(|dir| path.starts_with(dir)) || FILES.contains(&path.as_str())
}

/// Whether the message of a commit tells GitHub, or another service, to run no checks for it. The
/// message of a merge can have those of all commits in it, and then the base branch has no checks
/// either.
#[must_use]
pub fn skips_ci(message: &str) -> bool {
    let message = message.to_lowercase();
    let mut in_brackets = message.split('[').skip(1).filter_map(|rest| {
        let (text, _) = rest.split_once(']')?;
        Some(text)
    });
    in_brackets.any(|text| text.contains("skip") || text.trim() == "no ci")
        || message.contains("***no_ci***")
        || message.lines().any(|line| {
            let line: String = line.split_whitespace().collect();
            line == "skip-checks:true"
        })
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::Merging;
    use crate::event::HoldBy;
    use crate::pull_request::event::samples::{sample_merge_failed, sample_merge_started};

    #[must_use]
    pub fn sample_merging() -> Merging {
        Merging {
            is_on: true,
            base: Some("main".to_owned()),
            is_turned_off: true,
            hold: Some(HoldBy::Nobody),
            is_decided: true,
            ci_file: Some(".github/workflows/ci.yml".to_owned()),
            skips_ci: true,
            queued: Some("c0ffee".to_owned()),
            started: Some(sample_merge_started()),
            refused: Some(sample_merge_failed()),
        }
    }
}

#[cfg(test)]
mod tests;
