use std::time::UNIX_EPOCH;

use nook_test_support::{TempHome, TestRepo};

use super::samples::{sample_by_hand, sample_line};
use super::{ByHand, CommitBy, NewCommit, WorktreeNow, look};
use crate::event::{
    BranchLeft, CommitRecorded, CommitsFound, Event, RecordedEvent, Retry, StateChanged,
    WorktreeCreated,
};
use crate::recheck::{ensure_seen, to_check};
use crate::store::fixture::{created, recorded};
use crate::task::history::History;
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

use CommitBy::{Agent, Person, Unknown};

fn commit(hash: &str, by: CommitBy) -> NewCommit {
    let line = sample_line(hash, "Correct it");
    NewCommit { line, by }
}

/// Only new commits, by these.
fn new(by: &[CommitBy]) -> ByHand {
    ByHand {
        commits: by.iter().map(|&by| commit("c1", by)).collect(),
        count: by.len(),
        lost: Vec::new(),
        ..sample_by_hand()
    }
}

#[test]
fn what_there_is_is_described_and_needs_a_yes_unless_all_of_it_is_by_a_person() {
    for (by, said, needs_a_yes) in [
        (&[Person][..], "1 commit by you", false),
        (&[Person, Person], "2 commits by you", false),
        (&[Agent], "1 commit by the agent", true),
        (&[Agent, Agent], "2 commits by the agent", true),
        (&[Unknown], "1 newer commit", true),
        (&[Agent, Person], "2 newer commits", true),
    ] {
        let found = new(by);
        assert_eq!(
            (&*found.describe(), found.needs_a_yes()),
            (said, needs_a_yes)
        );
        assert!(!found.is_rewritten());
    }
    // Not all of them are named, so nobody knows about the others.
    let many = ByHand {
        count: 300,
        ..new(&[Person])
    };
    assert_eq!(many.describe(), "300 newer commits");
    assert!(many.needs_a_yes());
    let lost = vec![sample_line("c0ffee", "Add it")];
    for (by, said) in [
        (&[][..], "the branch was moved back"),
        (&[Person], "the branch was rewritten"),
    ] {
        let lost = lost.clone();
        let found = ByHand { lost, ..new(by) };
        assert_eq!(found.describe(), said);
        assert!(found.is_rewritten() && found.needs_a_yes());
    }
}

#[test]
fn a_commit_and_its_maker_are_described_on_one_line() {
    let line = sample_line("1f3c5a7d9b", "Correct it");
    assert_eq!(line.describe(), "1f3c5a7 Correct it (Ada)");
    assert_eq!(sample_line("1f3", "x").describe(), "1f3 x (Ada)");
    let by = [Person, Agent, Unknown].map(CommitBy::describe);
    assert_eq!(by, ["by you", "by the agent", "Nook cannot tell by whom"]);
}

#[test]
fn files_that_are_not_committed_are_described_with_how_many_more_there_are() {
    let mut now = WorktreeNow::default();
    assert!(now.is_empty());
    assert_eq!(now.describe_uncommitted(), None);
    now.uncommitted = vec!["a".to_owned(), "b c".to_owned()];
    assert!(!now.is_empty());
    assert_eq!(now.describe_uncommitted().unwrap(), "a, b c");
    now.more = 1;
    assert_eq!(now.describe_uncommitted().unwrap(), "a, b c, and 1 more");
}

#[test]
fn only_a_task_that_has_ended_and_is_not_closed_takes_commits() {
    use strum::VariantArray as _;

    let takes = |state: &&TaskState| task(**state).takes_commits();
    let states: Vec<_> = TaskState::VARIANTS.iter().filter(takes).collect();
    let expected = [
        TaskState::NeedsReview,
        TaskState::Passed,
        TaskState::Failed,
        TaskState::Error,
    ];
    assert_eq!(states.len(), expected.len());
    assert!(expected.iter().all(|state| states.contains(&state)));
}

/// A repository with one commit, the branch `nook/1` that is checked out, and what was recorded.
struct Branch {
    _home: TempHome,
    repo: TestRepo,
    events: Vec<Event>,
}

impl Branch {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let base_commit = repo.write("README", "x").commit("start");
        repo.git(&["checkout", "-q", "-b", "nook/1"]);
        let made = WorktreeCreated {
            base_commit,
            contains: Vec::new(),
            from_github: None,
        };
        Self {
            _home: home,
            repo,
            events: vec![
                Event::TaskCreated(created("nook/1")),
                Event::WorktreeCreated(made),
            ],
        }
    }

    fn commit(&self, subject: &str) -> String {
        self.repo
            .git(&["commit", "-q", "--allow-empty", "-m", subject]);
        self.repo.head()
    }

    /// The gates ran on the commit of the branch.
    fn record(&mut self) {
        let (commit, created) = (self.repo.head(), true);
        let recorded = CommitRecorded { commit, created };
        self.events.push(Event::CommitRecorded(recorded));
    }

    fn leave(&mut self, is_quiet: bool) {
        let commit = self.repo.head();
        let left = BranchLeft { commit, is_quiet };
        self.events.push(Event::BranchLeft(left));
    }

    fn change(&mut self, from: TaskState, trigger: Trigger) {
        let change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        self.events.push(Event::StateChanged(change));
    }

    /// Another run, up to where its agent begins.
    fn retry(&mut self) {
        self.change(TaskState::Error, Trigger::Retry);
        self.change(TaskState::Preparing, Trigger::PreparationSucceeded);
    }

    fn note(&mut self) -> ByHand {
        let found = self.look().unwrap();
        self.events.push(found_event(Some(found.clone())));
        found
    }

    fn history(&self) -> History {
        History::read(recorded(self.events.clone()))
    }

    fn look(&self) -> Option<ByHand> {
        look(self.repo.path(), "nook/1", &self.history()).unwrap()
    }

    /// Who made the commits, and whether the branch may have moved after the agent.
    fn by(&self) -> (Vec<CommitBy>, bool) {
        let found = self.look().unwrap();
        let by = found.commits.iter().map(|commit| commit.by);
        (by.collect(), found.after_run)
    }
}

fn found_event(found: Option<ByHand>) -> Event {
    let by_hand = found.map(Box::new);
    Event::CommitsFound(CommitsFound { by_hand })
}

#[test]
fn who_made_a_commit_follows_from_where_the_branch_was_at_the_end_of_the_run() {
    // The agent made the first, and the person the second.
    for (is_quiet, has_gates, expected) in [
        (Some(true), false, [Agent, Person]),
        (Some(false), false, [Unknown, Unknown]),
        // Whoever committed while the gates ran.
        (Some(true), true, [Unknown, Person]),
        (None, false, [Unknown, Unknown]),
    ] {
        let mut branch = Branch::new();
        if has_gates {
            branch.record();
        }
        branch.commit("first");
        if let Some(is_quiet) = is_quiet {
            branch.leave(is_quiet);
        }
        branch.commit("second");
        assert_eq!(branch.by(), (expected.to_vec(), true));
    }
}

#[test]
fn only_the_work_of_an_agent_without_gates_is_not_from_after_the_run() {
    let mut branch = Branch::new();
    branch.commit("first");
    // Not known.
    assert_eq!(branch.by(), (vec![Unknown], true));
    branch.leave(true);
    assert_eq!(branch.by(), (vec![Agent], false));

    let mut branch = Branch::new();
    branch.record();
    branch.commit("first");
    branch.leave(true);
    assert_eq!(branch.by(), (vec![Unknown], true));
}

#[test]
fn a_commit_during_a_run_without_an_agent_is_not_by_the_agent() {
    let mut branch = Branch::new();
    branch.leave(true);
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.change(TaskState::Error, Trigger::Recheck);
    // Before the run has recorded what it takes over.
    branch.commit("by whom?");
    branch.change(TaskState::Verifying, Trigger::CommitFailed);
    branch.leave(true);
    assert_eq!(branch.by(), (vec![Unknown], false));
}

#[test]
fn what_was_said_first_about_a_commit_stays_after_a_run_that_did_not_get_to_its_gates() {
    let mut branch = Branch::new();
    branch.record();
    branch.commit("while the gates ran");
    branch.leave(true);
    branch.change(TaskState::Verifying, Trigger::CheckFailed);
    branch.commit("later");
    assert_eq!(branch.note().commits.len(), 2);
    let retry = Retry {
        agent: "fake".to_owned(),
        prompt: None,
        interactive: false,
        fix: Vec::new(),
    };
    let change = StateChanged::new(TaskState::Failed, Trigger::Retry, "test".to_owned());
    let change = change.unwrap().with_retry(retry);
    branch.events.push(Event::StateChanged(change));
    branch.change(TaskState::Preparing, Trigger::PreparationSucceeded);
    branch.commit("by the agent");
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.leave(true);
    assert_eq!(branch.by(), (vec![Unknown, Person, Agent], false));
    let kept = branch.history().commits_by_hand;
    let kept: Vec<_> = kept.iter().map(|commit| commit.by).collect();
    assert_eq!(kept, [Unknown, Person]);
}

#[test]
fn the_board_leaves_out_only_what_the_agent_committed_in_a_run_without_gates() {
    let lost = || vec![sample_line("c0ffee", "Add it")];
    for (by, after_run, lost, said) in [
        (&[Agent][..], false, Vec::new(), None),
        (&[Agent], true, Vec::new(), Some("1 commit by the agent")),
        (&[Person], false, Vec::new(), Some("1 commit by you")),
        (&[Unknown], false, Vec::new(), Some("1 newer commit")),
        (&[], false, lost(), Some("the branch was moved back")),
    ] {
        let found = ByHand {
            lost,
            after_run,
            ..new(by)
        };
        assert_eq!(found.note().as_deref(), said);
    }
}

#[test]
fn a_branch_at_the_recorded_commit_and_one_that_is_gone_have_nothing_new() {
    let mut branch = Branch::new();
    assert_eq!(branch.look(), None);
    branch.commit("first");
    assert!(branch.look().is_some());
    branch.record();
    assert_eq!(branch.look(), None);
    let history = branch.history();
    let nothing = look(branch.repo.path(), "nook/2", &history).unwrap();
    assert_eq!(nothing, None);
    // Without a worktree, nothing says where the branch began.
    let empty = History::read(recorded([Event::TaskCreated(created("nook/1"))]));
    assert_eq!(look(branch.repo.path(), "nook/1", &empty).unwrap(), None);
}

#[test]
fn a_recorded_commit_that_git_does_not_have_is_an_error() {
    let mut branch = Branch::new();
    branch.commit("first");
    let commit = "1".repeat(40);
    let created = false;
    let recorded = CommitRecorded { commit, created };
    branch.events.push(Event::CommitRecorded(recorded));
    look(branch.repo.path(), "nook/1", &branch.history()).unwrap_err();
}

/// Nook commits what is left before a drop, which can then be refused.
#[test]
fn nook_cannot_tell_whose_the_changes_in_its_own_commit_are() {
    let mut branch = Branch::new();
    branch.leave(true);
    branch.commit("Add it\n\nNook-Task: 1");
    branch.commit("Say Nook-Task: 1 in the subject");
    assert_eq!(branch.by().0, [Unknown, Person]);
}

#[test]
fn a_merge_is_one_commit() {
    let mut branch = Branch::new();
    branch.record();
    branch.leave(true);
    let git = |args: &[&str]| branch.repo.git(args);
    git(&["checkout", "-q", "main"]);
    branch.commit("on main");
    branch.commit("on main too");
    git(&["checkout", "-q", "nook/1"]);
    git(&["merge", "-q", "--no-ff", "-m", "Merge main", "main"]);
    let found = branch.look().unwrap();
    assert_eq!(found.describe(), "1 commit by you");
    assert_eq!(found.commits[0].line.subject, "Merge main");
}

#[test]
fn the_text_of_a_commit_is_one_line_without_escape_sequences() {
    let mut branch = Branch::new();
    branch.record();
    branch.leave(true);
    let subject = format!("a\u{1b}[31mb\rc\u{1f}d{}", "e".repeat(300));
    let author = "--author=E\u{1b}[2Jve <eve@example.com>";
    let git = |args: &[&str]| branch.repo.git(args);
    git(&["commit", "-q", "--allow-empty", author, "-m", &subject]);
    let line = &branch.look().unwrap().commits[0].line;
    let printed = line.describe();
    assert!(!printed.chars().any(char::is_control), "{printed:?}");
    assert!(line.author.starts_with('E') && line.author.ends_with("ve"));
    assert!(line.subject.starts_with('a') && line.subject.contains('d'));
    assert!(line.subject.chars().filter(|&e| e == 'e').count() < 200);
}

#[test]
fn very_many_commits_are_counted_and_the_newest_are_named() {
    let mut branch = Branch::new();
    branch.record();
    branch.leave(true);
    for number in 1..=101 {
        branch.commit(&format!("commit {number}"));
    }
    let found = branch.look().unwrap();
    assert_eq!((found.count, found.commits.len()), (101, 100));
    let subject = |at: usize| &found.commits[at].line.subject;
    assert_eq!([subject(0), subject(99)], ["commit 2", "commit 101"]);
    assert_eq!(found.describe(), "101 newer commits");
}

#[test]
fn a_commit_stays_that_of_a_person_when_another_run_goes_on_with_it() {
    let mut branch = Branch::new();
    branch.commit("by the agent");
    branch.leave(true);
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.commit("first");
    let first = branch.note();
    branch.commit("second");
    let both = branch.note();
    assert_eq!(first.commits[..], both.commits[..2]);

    branch.retry();
    let kept = branch.history().commits_by_hand;
    assert_eq!(kept, both.commits[1..], "each is there once");
    // The next run failed before its gates. Its branch has nothing newer than its end.
    branch.leave(true);
    assert_eq!(branch.by().0, [Agent, Person, Person]);
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.note();
    branch.retry();
    let kept = branch.history().commits_by_hand;
    assert_eq!(kept, both.commits[1..], "and once after another run too");

    // What the branch does not have anymore is not shown either.
    branch.record();
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let found = branch.note();
    assert_eq!(found.lost, [both.commits[2].line.clone()]);
    branch.retry();
    assert_eq!(branch.history().commits_by_hand, both.commits[1..2]);
}

#[test]
fn what_an_earlier_run_left_does_not_make_the_commits_of_a_later_agent_those_of_a_person() {
    let mut branch = Branch::new();
    branch.leave(true);
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.retry();
    branch.commit("by the agent");
    // The daemon was killed before it recorded where this run left the branch.
    branch.change(TaskState::Running, Trigger::AgentFailed);
    assert_eq!(branch.by(), (vec![Unknown], true));
}

#[test]
fn a_conversation_without_a_word_changes_nothing_about_who_made_what() {
    let mut branch = Branch::new();
    branch.leave(true);
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.commit("by a person");
    let before = branch.note();
    branch.change(TaskState::Error, Trigger::Talk);
    assert_eq!(branch.history().left, None);
    let back = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "test".to_owned());
    let back = StateChanged {
        back_from: Some(TaskState::Running),
        ..back.unwrap()
    };
    branch.events.push(Event::StateChanged(back));
    assert_eq!(branch.look(), Some(before));
}

#[test]
fn a_run_takes_over_until_it_has_recorded_the_commit_or_has_ended() {
    let mut branch = Branch::new();
    branch.record();
    branch.leave(true);
    branch.change(TaskState::Verifying, Trigger::CheckFailed);
    let id = TaskId::new(1).unwrap();
    let recorded = branch.repo.head();
    let found = {
        branch.commit("first");
        branch.note()
    };
    branch
        .events
        .push(Event::CommitsTaken(Box::new(found.clone())));
    branch.change(TaskState::Failed, Trigger::Recheck);
    let history = branch.history();
    assert_eq!(to_check(id, &history).unwrap(), found.commit);
    assert_ne!(found.commit, recorded);
    let before = branch.events.len();
    branch.record();
    assert_eq!(branch.history().taken, None);
    branch.events.truncate(before);
    branch.change(TaskState::Verifying, Trigger::CommitFailed);
    assert_eq!(branch.history().taken, None);
}

#[test]
fn a_person_has_to_have_seen_what_is_taken_over() {
    let id = TaskId::new(1).unwrap();
    let found = new(&[Person]);
    let says = |found, seen| ensure_seen(id, found, seen).map_err(|error| error.to_string());
    assert_eq!(says(Some(&found), Some("ba5eba11")), Ok(()));
    assert_eq!(says(None, None), Ok(()));
    let again = "Look at it, and then recheck the task again";
    for (found, seen, there_is) in [
        (Some(&found), None, "1 commit by you"),
        (Some(&found), Some("c0ffee"), "1 commit by you"),
        (None, Some("c0ffee"), "the commits that you saw are gone"),
    ] {
        let expected = format!("the branch of task 1 has changed: {there_is}. {again}");
        assert_eq!(says(found, seen), Err(expected));
    }
}

#[test]
fn a_task_forgets_what_was_found_when_a_run_begins_or_ends() {
    let failed = task(TaskState::Failed);
    let after = |task: &Task, event| {
        let recorded = RecordedEvent {
            seq: 9,
            task: task.id,
            recorded_at: UNIX_EPOCH,
            event,
        };
        Task::after(Some(task.clone()), &recorded).unwrap()
    };
    let found = after(&failed, found_event(Some(sample_by_hand())));
    assert_eq!(found.by_hand, Some(Box::new(sample_by_hand())));
    let retry = StateChanged::new(TaskState::Failed, Trigger::Retry, "test".to_owned());
    // What a run that prepares goes on with is not there to be taken over.
    let prepares = after(
        &task(TaskState::Preparing),
        found_event(Some(sample_by_hand())),
    );
    assert_eq!(prepares.by_hand, None);
    let left = BranchLeft {
        commit: "c1".to_owned(),
        is_quiet: true,
    };
    for ends in [
        Event::StateChanged(retry.unwrap()),
        Event::BranchLeft(left),
        found_event(None),
    ] {
        assert_eq!(after(&found, ends).by_hand, None);
    }
}
