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
use super::{
    BaseBranch, BaseChecks, Checks, MergeQueue, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus, ReviewVerdict,
};
use crate::event::{
    ConfigRecorded, DiffSummary, HoldBy, MergeFailed, MergeHeld, MergeStarted, PullRequest,
    StartedBy,
};
use crate::task::{Task, TaskId, TaskState};

/// The first of these that is so counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ByNook<'a> {
    /// The settings with which the last run started do not ask for it, or the task is closed.
    Off,
    /// A person can still merge it.
    Never(Never<'a>),
    /// All that keep it, and never none.
    Held(Vec<Held>),
    NotYet(Wait<'a>),
    /// Once GitHub, asked again, has said the same.
    Now,
}

/// Apart from [`Never::NeededPerson`], this is about the last commit, and over with the next one.
/// A person who ends the holds of the task ends a [`Never::Refused`] too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Never<'a> {
    /// The task needed the decision of a person once, whatever they did then. What a person had to
    /// look at is theirs to merge.
    NeededPerson,
    /// GitHub refused the merge, or Nook found right before it that a person has to do it.
    Refused(&'a str),
    /// A person took it out of the merge queue.
    TakenOutOfQueue,
    /// It changes this file, which says what the checks on GitHub do. They ran as the change has
    /// them.
    ChangesCi(&'a str),
    /// The message of one of its commits, or its title, tells GitHub to run no checks.
    SkipsCi,
    /// Nobody can tell whether the messages say so, or an older Nook recorded the commit and did not
    /// look.
    MessagesUnread,
    /// The base branch has checks for GitHub, but none of that kind ran.
    NothingRan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    ByPerson,
    /// No person started the task in Nook, or gave it what it was asked last. It is also so if an
    /// older Nook made it, which did not record who asked for that.
    NobodyStarted,
    /// One of the two files does not ask for it anymore, or cannot be read, or the tasks go into
    /// another branch now.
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
    /// Another check can still appear, because the commit is new, or because what makes them has
    /// not ended.
    Checks,
    /// The base branch moved, and GitHub has not decided about that yet.
    BaseMoved,
    /// Nook has not looked yet at what the base branch has on GitHub.
    BaseUnknown,
    /// GitHub compares the last commit with another one than the gates and the signals did. So it
    /// would merge changes that nobody has judged. This is so if the task started at commits that
    /// GitHub does not have, or if the agent merged the base branch and Nook could not tell.
    OtherChanges,
}

/// What the events say about it, see [`fold`](crate::task::fold).
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a fact of its own about the task"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Merging {
    /// What the task is asked is from a person, or a person has allowed the merge since.
    is_from_person: bool,
    is_held_by_person: bool,
    /// When the last run started.
    is_on: bool,
    /// The branch that the last run was made for.
    base: Option<String>,
    is_turned_off: bool,
    has_needed_person: bool,
    /// `None` before the first commit.
    compared: Option<Compared>,
    /// The commit that was in the merge queue last.
    queued: Option<String>,
    started: Option<MergeStarted>,
    refused: Option<MergeFailed>,
}

/// What counts here of the last [`DiffSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Compared {
    with: String,
    ci_file: Option<String>,
    skips_ci: Option<bool>,
}

impl Merging {
    pub(crate) fn new(started_by: Option<StartedBy>, by_label: bool) -> Self {
        Self {
            is_from_person: started_by == Some(StartedBy::Person) && !by_label,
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
        match change.by {
            HoldBy::Settings => {
                self.is_turned_off = change.held;
                return;
            }
            HoldBy::Person => self.is_held_by_person = change.held,
            HoldBy::Nobody => self.is_from_person = !change.held,
        }
        if !change.held {
            self.refused = None;
        }
    }

    /// What the task is asked now is from nobody who started it.
    pub(crate) fn hold_for_nobody(&mut self) {
        self.is_from_person = false;
    }

    /// Nothing takes this back, also not a retry, which forgets the decision itself.
    pub(crate) fn note_need(&mut self) {
        self.has_needed_person = true;
    }

    pub(crate) fn note_changes(&mut self, changes: &DiffSummary) {
        let mut files = changes.files.iter().map(|file| &file.path);
        self.compared = Some(Compared {
            with: changes.base_commit.clone(),
            ci_file: files.find(|path| is_about_ci(path)).cloned(),
            skips_ci: changes.skips_ci,
        });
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
        let holds = self.merge_held(project_is_stopped);
        if !holds.is_empty() {
            return ByNook::Held(holds);
        }
        self.merge_waits_for().map_or(ByNook::Now, ByNook::NotYet)
    }

    /// Whether the settings of its last run ask for it. Nook asks GitHub more about such a task.
    #[must_use]
    pub fn asks_nook_to_merge(&self) -> bool {
        self.merging.is_on && !self.state.is_closed()
    }

    #[must_use]
    pub fn is_merge_turned_off(&self) -> bool {
        self.merging.is_turned_off
    }

    /// The last run was made for this branch.
    #[must_use]
    pub fn is_made_for(&self, branch: &str) -> bool {
        self.merging.base.as_deref() == Some(branch)
    }

    /// Nook has asked GitHub to merge the last commit, or is about to.
    #[must_use]
    pub fn has_begun_to_merge(&self) -> bool {
        let pushed = self.pull_request.as_ref().map(|it| &it.commit);
        pushed.is_some() && self.merging.started.as_ref().map(|it| &it.commit) == pushed
    }

    /// What is to be recorded if a person holds the merge back, or lets Nook do it from now on. The
    /// hold of the settings is theirs alone.
    #[must_use]
    pub fn change_merge_holds(&self, held: bool) -> Vec<MergeHeld> {
        let merging = &self.merging;
        let change = |by| MergeHeld { held, by };
        if held {
            let is_new = !merging.is_held_by_person;
            return is_new.then(|| change(HoldBy::Person)).into_iter().collect();
        }
        let is_refused = merging.refused.is_some() && merging.is_from_person;
        let holds = [
            (!merging.is_from_person, HoldBy::Nobody),
            (merging.is_held_by_person || is_refused, HoldBy::Person),
        ];
        let holds = holds.into_iter().filter(|(is_so, _)| *is_so);
        holds.map(|(_, by)| change(by)).collect()
    }

    /// What is to be recorded if the task is asked something that is not from a person.
    #[must_use]
    pub fn hold_merge_for_nobody(&self) -> Option<MergeHeld> {
        self.merging.is_from_person.then_some(MergeHeld {
            held: true,
            by: HoldBy::Nobody,
        })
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
        if merging.has_needed_person {
            return Some(Never::NeededPerson);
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
        if let Some(compared) = &merging.compared {
            if let Some(file) = &compared.ci_file {
                return Some(Never::ChangesCi(file));
            }
            match compared.skips_ci {
                Some(false) => {}
                Some(true) => return Some(Never::SkipsCi),
                None => return Some(Never::MessagesUnread),
            }
        }
        if self.has_title_that_skips_ci() {
            return Some(Never::SkipsCi);
        }
        self.has_missed_its_checks().then_some(Never::NothingRan)
    }

    /// GitHub writes the title into the message of the commit that it makes on the base branch.
    fn has_title_that_skips_ci(&self) -> bool {
        let given = self.pull_request.as_ref().map(|it| it.title.as_str());
        skips_ci(&self.title()) || given.is_some_and(skips_ci)
    }

    /// If GitHub takes it out, the task needs a person.
    fn was_taken_out_by_person(&self, pull_request: &PullRequest) -> bool {
        let commit = &pull_request.commit;
        match self.pull_request_status.as_ref().map(|it| &it.merge_queue) {
            Some(MergeQueue::TakenOutByPerson { commit: queued, .. }) => queued == commit,
            // It is not there anymore, and GitHub does not say why.
            Some(MergeQueue::NotQueued) => self.merging.queued.as_ref() == Some(commit),
            _ => false,
        }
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
        has_ended && status.had_time_for_checks && status.lacks_proof()
    }

    fn open_status(&self) -> Option<&PullRequestStatus> {
        { self.pull_request_status.as_ref() }
            .filter(|status| status.state == PullRequestState::Open)
    }

    fn merge_held(&self, project_is_stopped: bool) -> Vec<Held> {
        let merging = &self.merging;
        let holds = [
            (!merging.is_from_person, Held::NobodyStarted),
            (merging.is_held_by_person, Held::ByPerson),
            (merging.is_turned_off, Held::TurnedOff),
            (project_is_stopped, Held::ProjectStopped),
        ];
        let holds = holds.into_iter().filter(|(is_so, _)| *is_so);
        holds.map(|(_, hold)| hold).collect()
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
        status
            .keeps_nook_from_merging()
            .or_else(|| self.is_compared_otherwise(status))
    }

    fn is_compared_otherwise(&self, status: &PullRequestStatus) -> Option<Wait<'_>> {
        let Some(base) = &status.base_now else {
            return Some(Wait::BaseUnknown);
        };
        let compared = self.merging.compared.as_ref().map(|it| &it.with);
        let is_same = compared.is_some() && compared == base.merge_base.as_ref();
        (!is_same).then_some(Wait::OtherChanges)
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
        if !self.had_time_for_checks || self.has_open_suite {
            return Some(Wait::Checks);
        }
        self.is_before_base_moved.then_some(Wait::BaseMoved)
    }

    /// If the base branch has workflows, only a job of them proves that they ran. A failed check
    /// keeps the pull request from every merge, so nothing is to be proved then.
    fn lacks_proof(&self) -> bool {
        let mut checks = self.checks.iter();
        if checks.any(|check| check.outcome == PullRequestCheckOutcome::Failed) {
            return false;
        }
        let mut ran = self.checks.iter().filter(|check| !check.proves_nothing);
        match self.base_now.as_ref().map(|base| base.checks) {
            None | Some(BaseChecks::None) => false,
            Some(BaseChecks::Workflows) => !ran.any(|check| check.job.is_some()),
            Some(BaseChecks::Others) => ran.next().is_none(),
        }
    }
}

/// The files and directories, in the root of a repository, in which a service other than GitHub
/// Actions finds what to run.
const SERVICES: [&str; 18] = [
    ".appveyor.yml",
    ".azure-pipelines",
    ".buildkite",
    ".circleci",
    ".cirrus.star",
    ".cirrus.yml",
    ".drone.yml",
    ".gitlab-ci.yml",
    ".semaphore",
    ".tekton",
    ".travis.yml",
    ".woodpecker",
    ".woodpecker.yml",
    "appveyor.yml",
    "azure-pipelines.yml",
    "bitrise.yml",
    "cloudbuild.yml",
    "jenkinsfile",
];

/// Files that say what the checks of GitHub do. What such a file runs, such as a script, is not
/// known here: a `[[protect]]` rule is for that.
fn is_about_ci(path: &str) -> bool {
    /// These do not say that there is a check, but what one asks for, or who has to agree.
    const OTHERS: [&str; 7] = [
        ".codecov.yml",
        ".github",
        ".mergify",
        ".mergify.yml",
        ".pre-commit-config.yml",
        "codecov.yml",
        "codeowners",
    ];
    let path = same_for_services(path);
    let root = path.split('/').next().unwrap_or_default();
    // A workflow can use an action of its own repository from any directory.
    let is_action = path.rsplit('/').next() == Some("action.yml");
    is_action || path == "docs/codeowners" || SERVICES.contains(&root) || OTHERS.contains(&root)
}

/// Some of these services do not care about the case, and most take both endings.
fn same_for_services(path: &str) -> String {
    let path = path.to_lowercase();
    { path.strip_suffix(".yaml") }.map_or_else(|| path.clone(), |it| format!("{it}.yml"))
}

impl BaseChecks {
    /// `root` is what is in the root of the branch, and `workflows` what is in `.github/workflows`.
    #[must_use]
    pub fn of(root: &[String], workflows: &[String]) -> Self {
        let (mut root, mut workflows) = (root.iter(), workflows.iter());
        if workflows.any(|name| same_for_services(name).strip_suffix(".yml").is_some()) {
            Self::Workflows
        } else if root.any(|name| SERVICES.contains(&same_for_services(name).as_str())) {
            Self::Others
        } else {
            Self::None
        }
    }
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
    use super::{Compared, Merging};
    use crate::pull_request::event::samples::{sample_merge_failed, sample_merge_started};

    #[must_use]
    pub fn sample_merging() -> Merging {
        Merging {
            is_from_person: true,
            is_held_by_person: true,
            is_on: true,
            base: Some("main".to_owned()),
            is_turned_off: true,
            has_needed_person: true,
            compared: Some(Compared {
                with: "ba5e".to_owned(),
                ci_file: Some(".github/workflows/ci.yml".to_owned()),
                skips_ci: Some(true),
            }),
            queued: Some("c0ffee".to_owned()),
            started: Some(sample_merge_started()),
            refused: Some(sample_merge_failed()),
        }
    }
}

#[cfg(test)]
mod tests;
