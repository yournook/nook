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
    BaseBranch, BaseChecks, Checks, HeldFor, MergeHold, MergeQueue, Mergeability, NotPassed,
    PullRequestCheckOutcome, PullRequestState, PullRequestStatus, ReviewVerdict, SettingsThere,
};
use crate::by_hand::ByHand;
use crate::event::{
    ConfigRecorded, DiffSummary, HoldBy, MergeFailed, MergeHeld, MergeStarted, Origin, PullRequest,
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
    Held {
        /// All that keep it, and never none.
        by: Vec<Held<'a>>,
        /// See [`Task::is_held_too_late`].
        may_be_merged: bool,
    },
    NotYet(Wait<'a>),
    /// Once GitHub, asked again, has said the same.
    Now,
}

/// Apart from [`Never::NeededPerson`], this is about the last commit, and over with the next one.
/// [`Never::SettingsNotThere`] is over as soon as they are there, and [`Never::NotPassed`] once it
/// has passed.
/// A person who was shown a [`Never::Refused`] can end that one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Never<'a> {
    /// The task needed the decision of a person once, whatever they did then. What a person had to
    /// look at is theirs to merge.
    NeededPerson,
    /// GitHub refused the merge, or Nook found right before it that a person has to do it.
    Refused(&'a str),
    /// A person took it out of the merge queue.
    TakenOutOfQueue,
    /// GitHub called this commit conflicting once. While it does, it runs no workflow for the pull
    /// request, and the end of the conflict starts none.
    HadConflict,
    /// The gates and the other settings of the last run are from a commit that the default branch
    /// on GitHub does not have. So maybe nobody but the one who wrote them knows them.
    SettingsNotThere,
    /// It changes this file, which says what the checks on GitHub do. They ran as the change has
    /// them.
    ChangesCi(&'a str),
    /// The message of one of its commits, or its title, tells GitHub to run no checks.
    SkipsCi,
    /// Nobody can tell whether the messages say so, or an older Nook recorded the commit and did not
    /// look.
    MessagesUnread,
    /// What GitHub ran has ended, and not all of it well, although no check in the list failed.
    NotPassed(&'a NotPassed),
    /// The base branch has checks for GitHub, but none of that kind ran.
    NothingRan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held<'a> {
    ByPerson,
    /// Not all of it is from a person who asked for it and an agent of Nook who wrote it. Each
    /// reason is one of its own, in the order in which they came.
    By(&'a Origin),
    /// One of the two files does not ask for it anymore, or cannot be read, or the tasks go into
    /// another branch now.
    TurnedOff,
    ProjectStopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait<'a> {
    /// The task is not Passed.
    Verdict,
    /// Something else needs a person first.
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
    /// Nook has not looked yet at what the base branch and the default branch have on GitHub.
    BaseUnknown,
    /// GitHub compares the last commit with another one than the gates and the signals did. So it
    /// would merge changes that nobody has judged. This is so if the task started at commits that
    /// GitHub does not have, or if the agent merged the base branch and Nook could not tell.
    OtherChanges,
    /// Nook tried it, and tries again. Nobody knows yet what becomes of it. Such as
    /// `gh: Bad Gateway (HTTP 502)`.
    NotDone(&'a str),
}

/// What the events say about it, see [`fold`](crate::task::fold).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Merging {
    others: Others,
    /// The number that [`Origin::Unwatched`] had before the agent started that runs now.
    unwatched_before: Option<u64>,
    /// The last commit of the branch when somebody else was found to have made commits in it.
    found_at: Option<String>,
    /// The number of the event that said so.
    held_by_person: Option<u64>,
    /// When the last run started.
    is_on: bool,
    /// The branch that the last run was made for.
    base: Option<String>,
    /// The commit that the last run read its `nook.toml` from.
    settings: Option<String>,
    is_turned_off: bool,
    has_needed_person: bool,
    /// `None` before the first commit.
    compared: Option<Compared>,
    /// The last commit that GitHub called conflicting.
    conflicted: Option<String>,
    /// The commit that was in the merge queue last.
    queued: Option<String>,
    started: Option<MergeStarted>,
    refused: Option<Refused>,
}

/// GitHub refused to merge this commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Refused {
    number: u64,
    commit: String,
    detail: String,
}

/// What in the task is not known to be from the person who started it or from its agent, in the order
/// in which it came. Each of them stays until a person allows the merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Others(Vec<FromOthers>);

impl Default for Others {
    fn default() -> Self {
        Self(vec![FromOthers::default()])
    }
}

/// One reason for which a person has to read the task before it is merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromOthers {
    /// That of the event that said it last. So a release names what a person has read, and an equal
    /// reason that came later has another number.
    pub number: u64,
    pub origin: Origin,
}

/// What counts here of the last [`DiffSummary`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Compared {
    with: String,
    ci_file: Option<String>,
    skips_ci: Option<bool>,
}

impl Merging {
    /// `number` is that of the event, here and below.
    pub(crate) fn new(number: u64, started_by: Option<StartedBy>, by_label: bool) -> Self {
        let other = match started_by {
            _ if by_label => Some(Origin::Issue),
            Some(StartedBy::Person) => None,
            Some(StartedBy::Lead) => Some(Origin::Lead),
            None => Some(Origin::Unknown),
        };
        Self {
            others: Others(
                { other.into_iter() }
                    .map(|origin| FromOthers { number, origin })
                    .collect(),
            ),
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
        self.settings = Some(config.config_commit.clone());
        self.is_turned_off = false;
    }

    pub(crate) fn change_hold(&mut self, number: u64, change: &MergeHeld) {
        match change.by {
            HoldBy::Settings => self.is_turned_off = change.held,
            HoldBy::Person if change.held => self.held_by_person = Some(number),
            HoldBy::Nobody if change.held => {
                self.hold_because(number, change.what.clone().unwrap_or_default());
            }
            HoldBy::Person | HoldBy::Nobody => self.end_hold(change),
        }
    }

    /// An older Nook did not say which one, and ended every one of that kind and the refusal.
    fn end_hold(&mut self, change: &MergeHeld) {
        let is_over = |number: u64| change.ends.is_none_or(|ended| ended == number);
        if change.by == HoldBy::Nobody {
            self.others.0.retain(|it| !is_over(it.number));
        } else {
            self.held_by_person.take_if(|number| is_over(*number));
        }
        self.refused.take_if(|refused| is_over(refused.number));
    }

    /// Without the setting, Nook does not look whether somebody else changed the files before.
    pub(crate) fn start_agent(&mut self, number: u64) {
        if !self.is_on {
            self.unwatched_before = self.number_of(&Origin::Unwatched);
            self.hold_because(number, Origin::Unwatched);
        }
    }

    /// If the agent `did_nothing`, its start is no news for a person who knew the reason before.
    pub(crate) fn end_agent(&mut self, did_nothing: bool) {
        let Some(before) = self.unwatched_before.take().filter(|_| did_nothing) else {
            return;
        };
        for it in &mut self.others.0 {
            if it.origin == Origin::Unwatched {
                it.number = before;
            }
        }
        self.others.0.sort_by_key(|it| it.number);
    }

    /// They are found again after each change of the state, which is no news either, as long as the
    /// branch ends in the same commit.
    pub(crate) fn find_commits(&mut self, number: u64, by_hand: &ByHand) {
        let Some(origin) = by_hand.origin_of_others() else {
            return;
        };
        let last = self.found_at.replace(by_hand.commit.clone());
        let is_known = last.as_ref() == Some(&by_hand.commit);
        if !is_known || self.number_of(&origin).is_none() {
            self.hold_because(number, origin);
        }
    }

    fn number_of(&self, origin: &Origin) -> Option<u64> {
        let held = self.others.0.iter().find(|it| it.origin == *origin);
        held.map(|it| it.number)
    }

    /// A reason that comes again is there once, and as new as the last time.
    pub(crate) fn hold_because(&mut self, number: u64, origin: Origin) {
        self.others.0.retain(|it| it.origin != origin);
        self.others.0.push(FromOthers { number, origin });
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
            (self.conflicted, self.queued) = (None, None);
            (self.started, self.refused) = (None, None);
        }
    }

    pub(crate) fn note_status(&mut self, status: &PullRequestStatus) {
        if matches!(status.mergeability, Mergeability::Conflict(_)) {
            self.conflicted = Some(status.commit.clone());
        }
        match &status.merge_queue {
            MergeQueue::Queued { commit, .. } => self.queued = Some(commit.clone()),
            // Whoever merges it now does it anew. GitHub says `NotQueued` of one that the queue
            // merged.
            MergeQueue::TakenOut { commit, .. } | MergeQueue::TakenOutByPerson { commit, .. }
                if { self.started.as_ref() }.is_some_and(|it| it.commit == *commit) =>
            {
                self.started = None;
            }
            _ => {}
        }
    }

    pub(crate) fn start(&mut self, started: &MergeStarted) {
        self.started = Some(started.clone());
        self.refused = None;
    }

    pub(crate) fn fail(&mut self, number: u64, failed: &MergeFailed) {
        self.started = None;
        self.refused = (!failed.was_held).then(|| Refused {
            number,
            commit: failed.commit.clone(),
            detail: failed.detail.clone(),
        });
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
        let by = self.merge_held(project_is_stopped);
        if !by.is_empty() {
            let may_be_merged = self.is_held_too_late(project_is_stopped);
            return ByNook::Held { by, may_be_merged };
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

    /// The commit that its last run read the `nook.toml` from.
    #[must_use]
    pub fn settings_to_merge_with(&self) -> Option<&str> {
        self.merging.settings.as_deref()
    }

    /// Nook has asked GitHub to merge the last commit, or is about to.
    #[must_use]
    pub fn has_begun_to_merge(&self) -> bool {
        let pushed = self.pull_request.as_ref().map(|it| &it.commit);
        pushed.is_some() && self.merging.started.as_ref().map(|it| &it.commit) == pushed
    }

    /// Nook had asked GitHub for the merge before the task was held back, and GitHub has not said
    /// since that the pull request is open. So it can still be merged, and nobody here can keep
    /// GitHub from that.
    #[must_use]
    pub fn is_held_too_late(&self, project_is_stopped: bool) -> bool {
        let status = self.pull_request_status.as_ref();
        let is_merged = status.is_some_and(|it| it.state == PullRequestState::Merged);
        let is_over = is_merged || self.state.is_closed();
        !is_over && self.has_begun_to_merge() && !self.merge_held(project_is_stopped).is_empty()
    }

    /// What a person has to read before they let Nook merge the task, in the order in which it came.
    /// Empty if all of the task is from a person who asked for it and from its agent.
    #[must_use]
    pub fn others_in_it(&self) -> &[FromOthers] {
        &self.merging.others.0
    }

    /// Everything that a [release](crate::protocol::Request::release_merge) can end, also if Nook
    /// would not merge the task then. What the person did themselves comes first, then the rest as
    /// it came, and then what GitHub said.
    #[must_use]
    pub fn merge_holds(&self) -> Vec<MergeHold> {
        let merging = &self.merging;
        let by_person = merging.held_by_person.map(|number| MergeHold {
            number,
            what: HeldFor::ByPerson,
        });
        let others = self.others_in_it().iter().map(|it| MergeHold {
            number: it.number,
            what: HeldFor::By(it.origin.clone()),
        });
        let refused = self.refused().map(|it| MergeHold {
            number: it.number,
            what: HeldFor::Refused(it.detail.clone()),
        });
        { by_person.into_iter() }
            .chain(others)
            .chain(refused)
            .collect()
    }

    /// Those of [`merge_holds`](Self::merge_holds) that have one of these numbers.
    #[must_use]
    pub fn holds_shown(&self, shown: &[u64]) -> Vec<MergeHold> {
        let mut holds = self.merge_holds();
        holds.retain(|hold| shown.contains(&hold.number));
        holds
    }

    /// What GitHub said about the last commit.
    fn refused(&self) -> Option<&Refused> {
        let pushed = self.pull_request.as_ref()?;
        { self.merging.refused.as_ref() }.filter(|refused| refused.commit == pushed.commit)
    }

    /// Whether nobody knows what the files of the task were after some step of it. So nothing can
    /// be compared with that until a person takes the files as they are.
    #[must_use]
    pub fn has_unseen_files(&self) -> bool {
        self.unseen().next().is_some()
    }

    /// Whether a release of what has the numbers `shown` takes the files as they are, because it
    /// leaves none of the reasons for [`has_unseen_files`](Self::has_unseen_files).
    #[must_use]
    pub fn accepts_unseen_files(&self, shown: &[u64]) -> bool {
        self.has_unseen_files() && self.unseen().all(|it| shown.contains(&it.number))
    }

    fn unseen(&self) -> impl Iterator<Item = &FromOthers> {
        self.others_in_it().iter().filter(|it| match it.origin {
            // An older Nook did not note what the files were.
            Origin::Unknown | Origin::Unseen { .. } | Origin::Unwatched => true,
            Origin::Issue
            | Origin::Lead
            | Origin::Commit { .. }
            | Origin::Files { .. }
            | Origin::InGates { .. } => false,
        })
    }

    /// What is to be recorded if a person holds the merge back, or lets Nook do it from now on. Of
    /// [what holds it](Self::merge_holds), that ends only what has one of the numbers that they were
    /// `shown`.
    #[must_use]
    pub fn change_merge_holds(&self, held: bool, shown: &[u64]) -> Vec<MergeHeld> {
        if held {
            let by_person = MergeHeld {
                held,
                by: HoldBy::Person,
                what: None,
                ends: None,
            };
            let is_new = self.merging.held_by_person.is_none();
            return is_new.then_some(by_person).into_iter().collect();
        }
        let released = self.holds_shown(shown).into_iter().map(|hold| {
            let (by, what) = match hold.what {
                HeldFor::By(origin) => (HoldBy::Nobody, Some(origin)),
                HeldFor::ByPerson | HeldFor::Refused(_) => (HoldBy::Person, None),
            };
            MergeHeld {
                held,
                by,
                what,
                ends: Some(hold.number),
            }
        });
        released.collect()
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
            if let Some(refused) = self.refused() {
                return Some(Never::Refused(&refused.detail));
            }
            if self.was_taken_out_by_person(pull_request) {
                return Some(Never::TakenOutOfQueue);
            }
            if merging.conflicted.as_ref() == Some(&pull_request.commit) {
                return Some(Never::HadConflict);
            }
        }
        if self.settings_there().is_some_and(|found| !found.are_there) {
            return Some(Never::SettingsNotThere);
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
        self.ended_checks()
    }

    /// As far as Nook knows it about the settings of the last run.
    fn settings_there(&self) -> Option<&SettingsThere> {
        let found = self.open_status()?.if_nook_merges.as_ref()?;
        let found = found.settings.as_ref()?;
        (Some(&found.commit) == self.merging.settings.as_ref()).then_some(found)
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

    /// What speaks against the checks once all of them have ended. One in the list that failed
    /// keeps the pull request from every merge, so nothing else is to be said then.
    fn ended_checks(&self) -> Option<Never<'_>> {
        let (pull_request, status) = self.pull_request.as_ref().zip(self.open_status())?;
        let checks = if_open(pull_request, status).checks;
        let mut listed = status.checks.iter();
        let has_failed = listed.any(|it| it.outcome == PullRequestCheckOutcome::Failed);
        if has_failed || !matches!(checks, Checks::Passed | Checks::None) {
            return None;
        }
        let not_passed = { status.if_nook_merges.as_ref() }
            .and_then(|known| known.not_passed.as_ref())
            .filter(|_| !status.has_open_suite);
        if let Some(not_passed) = not_passed {
            return Some(Never::NotPassed(not_passed));
        }
        (status.had_time_for_checks && status.lacks_proof()).then_some(Never::NothingRan)
    }

    fn open_status(&self) -> Option<&PullRequestStatus> {
        { self.pull_request_status.as_ref() }
            .filter(|status| status.state == PullRequestState::Open)
    }

    fn merge_held(&self, project_is_stopped: bool) -> Vec<Held<'_>> {
        let merging = &self.merging;
        let holds = [
            (merging.held_by_person.is_some(), Held::ByPerson),
            (merging.is_turned_off, Held::TurnedOff),
            (project_is_stopped, Held::ProjectStopped),
        ];
        let holds = holds.into_iter().filter(|(is_so, _)| *is_so);
        let others = self.others_in_it().iter().map(|it| Held::By(&it.origin));
        others.chain(holds.map(|(_, hold)| hold)).collect()
    }

    fn merge_waits_for(&self) -> Option<Wait<'_>> {
        if self.state != TaskState::Passed {
            return Some(Wait::Verdict);
        }
        if !self.needs_before_merge().is_empty() {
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
        if let Some(other) = self.goes_into_other_base(status) {
            return Some(other);
        }
        status
            .keeps_nook_from_merging()
            .or_else(|| self.is_compared_otherwise(status))
            .or_else(|| self.was_in_vain())
    }

    /// What a person has to look at and Nook knows already, although it cannot be merged yet. So
    /// nobody is told that Nook merges it then.
    pub(super) fn keeps_nook_from_it_later(&self) -> Option<Wait<'_>> {
        // What GitHub says about an older commit can be over.
        let status =
            { self.open_status() }.filter(|status| self.commit.as_ref() == Some(&status.commit))?;
        self.goes_into_other_base(status)
            .or_else(|| status.needs_reader())
            .or_else(|| {
                { self.is_compared_otherwise(status) }.filter(|it| *it == Wait::OtherChanges)
            })
    }

    fn goes_into_other_base<'a>(&self, status: &'a PullRequestStatus) -> Option<Wait<'a>> {
        let is_other = self.merging.base.as_deref() != Some(status.base.as_git());
        is_other.then_some(Wait::OtherBase(&status.base))
    }

    fn was_in_vain(&self) -> Option<Wait<'_>> {
        self.not_merged.as_deref().map(Wait::NotDone)
    }

    fn is_compared_otherwise(&self, status: &PullRequestStatus) -> Option<Wait<'_>> {
        let Some(base) = status
            .base_now
            .as_ref()
            .filter(|_| self.settings_there().is_some())
        else {
            // It can be that Nook cannot look.
            return Some(self.was_in_vain().unwrap_or(Wait::BaseUnknown));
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
        if let Some(unread) = self.needs_reader() {
            return Some(unread);
        }
        if !self.had_time_for_checks || self.has_open_suite {
            return Some(Wait::Checks);
        }
        self.is_before_base_moved.then_some(Wait::BaseMoved)
    }

    fn needs_reader(&self) -> Option<Wait<'_>> {
        // Of the comments on a line, only those that nobody has resolved are known.
        let mut comments = self.comments.iter();
        if let Some(comment) = comments.find(|it| it.by_member && it.path.is_some()) {
            return Some(Wait::Comment(&comment.author));
        }
        self.has_more.then_some(Wait::Unread)
    }

    /// If the base branch has workflows, only a job of them proves that they ran.
    fn lacks_proof(&self) -> bool {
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
    use super::{Compared, FromOthers, Merging, Others, Refused};
    use crate::event::Origin;
    use crate::pull_request::event::samples::{sample_merge_failed, sample_merge_started};

    #[must_use]
    pub fn sample_merging() -> Merging {
        let failed = sample_merge_failed();
        Merging {
            others: Others(vec![
                FromOthers {
                    number: 3,
                    origin: Origin::Lead,
                },
                FromOthers {
                    number: 5,
                    origin: Origin::Unwatched,
                },
            ]),
            unwatched_before: Some(2),
            found_at: Some("ba5eba11".to_owned()),
            held_by_person: Some(6),
            is_on: true,
            base: Some("main".to_owned()),
            settings: Some("ba5e".to_owned()),
            is_turned_off: true,
            has_needed_person: true,
            compared: Some(Compared {
                with: "ba5e".to_owned(),
                ci_file: Some(".github/workflows/ci.yml".to_owned()),
                skips_ci: Some(true),
            }),
            conflicted: Some("01d".to_owned()),
            queued: Some("c0ffee".to_owned()),
            started: Some(sample_merge_started()),
            refused: Some(Refused {
                number: 7,
                commit: failed.commit,
                detail: failed.detail,
            }),
        }
    }
}

#[cfg(test)]
mod tests;
