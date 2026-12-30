use nook_protocol::event::{
    AgentStarted, BranchLeft, CommitRecorded, CommitsFound, Event, ProcessGroupStarted,
    StateChanged, WorktreeCreated,
};
use nook_test_support::{TempHome, TestRepo};

use super::samples::{sample_by_hand, sample_line};
use super::{ByHand, CommitBy, NewCommit, find, kept};
use crate::records::store::fixture::{created, recorded};
use crate::records::task::history::History;
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::run::by_hand::event::is_known;
use crate::run::recheck::{ensure_seen, to_check};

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
        from_base: false,
        lost: Vec::new(),
        ..sample_by_hand()
    }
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
        let kept = kept(self.repo.path(), &self.history(), &[&commit]).unwrap();
        let recorded = CommitRecorded { commit, created };
        self.events.push(Event::CommitRecorded(recorded));
        self.events.push(Event::CommitsFound(CommitsFound {
            by_hand: None,
            kept,
            without_base: false,
        }));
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

    /// The setup, the agent, or a gate begins.
    fn begin_step(&mut self) {
        let started = ProcessGroupStarted {
            pgid: 7,
            boot_id: "boot".to_owned(),
            leader_started: None,
            mark: None,
        };
        self.events.push(Event::ProcessGroupStarted(started));
    }

    fn begin_agent(&mut self) {
        self.change(TaskState::Preparing, Trigger::PreparationSucceeded);
        self.begin_step();
        let started = AgentStarted { pgid: 7 };
        self.events.push(Event::AgentStarted(started));
    }

    /// The agent ends now, and the task with it.
    fn fail(&mut self) {
        self.leave(true);
        self.change(TaskState::Running, Trigger::AgentFailed);
    }

    /// The agent ends now, and Nook records what it left. A gate begins.
    fn begin_gate(&mut self) {
        self.leave(true);
        self.change(TaskState::Running, Trigger::AgentSucceeded);
        self.record();
        self.begin_step();
    }

    /// The commits are known, and another run goes on with them, up to where its agent begins.
    fn retry(&mut self) {
        self.change(TaskState::Error, Trigger::Retry);
        self.note_all();
        self.begin_agent();
    }

    /// Records what a look finds.
    fn note_all(&mut self) -> Option<ByHand> {
        self.note_with(Some("main"))
    }

    fn note_with(&mut self, base: Option<&str>) -> Option<ByHand> {
        let found = self.find(base);
        self.events.push(Event::CommitsFound(found.clone()));
        found.by_hand.map(|it| *it)
    }

    fn note(&mut self) -> ByHand {
        self.note_all().unwrap()
    }

    /// The hashes of the commits by hand of the task.
    fn listed(&self) -> Vec<String> {
        let commits = self.history().commits_by_hand.into_iter();
        commits.map(|commit| commit.line.hash).collect()
    }

    fn history(&self) -> History {
        History::read(recorded(self.events.clone()))
    }

    fn look(&self) -> Option<ByHand> {
        self.find(Some("main")).by_hand.map(|it| *it)
    }

    fn find(&self, base: Option<&str>) -> CommitsFound {
        find(self.repo.path(), base, "nook/1", &self.history()).unwrap()
    }

    /// Who made the commits, and whether the branch may have moved after the agent.
    fn by(&self) -> (Vec<CommitBy>, bool) {
        let found = self.look().unwrap();
        let by = found.commits.iter().map(|commit| commit.by);
        (by.collect(), found.after_run)
    }
}

#[test]
fn who_made_a_commit_follows_from_where_the_branch_was_at_the_end_of_the_run() {
    // The agent made the first, and the person the second.
    for (is_quiet, expected) in [
        (Some(true), [Agent, Person]),
        (Some(false), [Unknown, Unknown]),
        (None, [Unknown, Unknown]),
    ] {
        let mut branch = Branch::new();
        branch.begin_agent();
        branch.commit("first");
        if let Some(is_quiet) = is_quiet {
            branch.leave(is_quiet);
        }
        branch.change(TaskState::Running, Trigger::AgentFailed);
        branch.commit("second");
        assert_eq!(branch.by(), (expected.to_vec(), true));
    }
}

#[test]
fn nobody_knows_who_committed_while_a_gate_ran() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.commit("by the agent");
    branch.begin_gate();
    branch.commit("first");
    branch.leave(true);
    assert_eq!(branch.by(), (vec![Unknown], true));
    branch.change(TaskState::Verifying, Trigger::CheckFailed);
    branch.commit("second");
    assert_eq!(branch.by(), (vec![Unknown, Person], true));
}

#[test]
fn only_the_work_of_an_agent_without_gates_is_not_from_after_the_run() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.commit("first");
    // Not known.
    assert_eq!(branch.by(), (vec![Unknown], true));
    branch.leave(true);
    assert_eq!(branch.by(), (vec![Agent], false));
}

/// The commit was there when Nook read the branch, but the agent had ended long before.
#[test]
fn a_commit_is_not_by_the_agent_if_the_branch_was_read_after_the_end_was_shown() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.commit("by whom?");
    branch.leave(true);
    // It does not hold a planned start back, or no killed daemon could go on by itself.
    assert_eq!(branch.by(), (vec![Unknown], false));
    branch.commit("by a person");
    assert_eq!(branch.by(), (vec![Unknown, Person], true));
}

#[test]
fn a_commit_during_a_setup_that_fails_is_not_by_the_agent() {
    let mut branch = Branch::new();
    branch.begin_step();
    branch.commit("during the setup");
    branch.leave(true);
    branch.change(TaskState::Preparing, Trigger::PreparationFailed);
    assert_eq!(branch.by(), (vec![Unknown], true));

    // Neither is it by that of the run before.
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.change(TaskState::Error, Trigger::Retry);
    branch.begin_step();
    branch.commit("during the setup");
    branch.leave(true);
    branch.change(TaskState::Preparing, Trigger::PreparationFailed);
    assert_eq!(branch.by(), (vec![Unknown], true));
}

#[test]
fn a_commit_during_a_run_without_an_agent_is_not_by_the_agent() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.change(TaskState::Error, Trigger::Recheck);
    // Before the run has recorded what it takes over.
    branch.begin_step();
    branch.commit("by whom?");
    branch.leave(true);
    branch.change(TaskState::Verifying, Trigger::CommitFailed);
    assert_eq!(branch.by(), (vec![Unknown], true));
}

#[test]
fn the_teardown_of_a_task_that_has_ended_does_not_hide_who_made_a_commit() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.begin_step();
    branch.commit("by a person");
    assert_eq!(branch.by(), (vec![Person], true));
}

/// Goes back to `main` and commits there `on_main` times.
fn go_on_with_main(branch: &Branch, on_main: usize) {
    branch.repo.git(&["checkout", "-q", "main"]);
    for number in 1..=on_main {
        let file = format!("main-{number}");
        branch.repo.write(&file, "x").commit(&file);
    }
    branch.repo.git(&["checkout", "-q", "nook/1"]);
}

/// The agent and then a person committed, and the person rebased both.
#[test]
fn a_rebase_brings_no_commit_of_the_base_branch_and_hides_who_made_the_others() {
    for is_recorded in [false, true] {
        let mut branch = Branch::new();
        branch.begin_agent();
        branch.repo.write("agent", "x").commit("by the agent");
        if is_recorded {
            branch.begin_gate();
            branch.leave(true);
            branch.change(TaskState::Verifying, Trigger::CheckFailed);
        } else {
            branch.fail();
        }
        branch.repo.write("person", "x").commit("by a person");
        go_on_with_main(&branch, 2);
        branch.repo.git(&["rebase", "-q", "main"]);
        let found = branch.look().unwrap();
        assert!(found.from_base && found.after_run && found.needs_a_yes());
        assert_eq!((found.count, found.is_rewritten()), (2, is_recorded));
        let commits = found.commits.iter();
        let commits: Vec<_> = commits.map(|it| (&*it.line.subject, it.by)).collect();
        assert_eq!(
            commits,
            [("by the agent", Unknown), ("by a person", Unknown)]
        );
        // Those of the base branch are part of the task once a run goes on with them.
        assert!(!branch.history().has_base_commits);
        branch.retry();
        assert!(branch.history().has_base_commits);
    }
}

#[test]
fn a_branch_that_only_caught_up_with_the_base_branch_has_no_commit_of_anybody() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    go_on_with_main(&branch, 2);
    branch.repo.git(&["merge", "-q", "--ff-only", "main"]);
    let found = branch.look().unwrap();
    assert_eq!(found.describe(), "newer commits of the base branch");
    assert_eq!((found.count, found.commits.len()), (0, 0));
    assert!(found.from_base && found.after_run);
    // That stays while the base branch is not known, because they would look like those of somebody.
    branch.note();
    assert_eq!(branch.find(None).by_hand.as_deref(), Some(&found));
    // What a person adds to that is theirs.
    branch.commit("by a person");
    assert_eq!(branch.look().unwrap().describe(), "1 commit by you");
}

/// GitHub merged something, and the person fetched that and nothing else.
#[test]
fn the_base_branch_is_also_known_as_it_was_fetched() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    go_on_with_main(&branch, 1);
    let git = |args: &[&str]| branch.repo.git(args);
    git(&["update-ref", "refs/remotes/origin/main", "main"]);
    git(&["branch", "-q", "-f", "main", "main~1"]);
    git(&["merge", "-q", "--ff-only", "origin/main"]);
    let found = branch.look().unwrap();
    assert_eq!(found.describe(), "newer commits of the base branch");
}

#[test]
fn nobody_is_named_for_a_commit_if_the_base_branch_is_not_known() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.commit("by whom?");
    for base in [None, Some("trunk")] {
        let found = branch.find(base);
        assert!(found.without_base, "{base:?}");
        let found = found.by_hand.unwrap();
        assert_eq!(found.describe(), "1 newer commit");
        assert!(!found.from_base);
    }
    // That is no last word. Once the base branch is known, nobody has to ask anymore.
    branch.note_with(None);
    let found = branch.find(Some("main"));
    assert!(!found.without_base);
    let found = found.by_hand.unwrap();
    assert_eq!(found.describe(), "1 commit by you");
    // And what was said about it with the base stays if that is not known for a while.
    branch.note();
    let found = branch.find(None);
    assert!(found.without_base && is_known(&found, &branch.history()));
    branch.commit("later");
    let found = branch.find(None).by_hand.unwrap();
    let by: Vec<_> = found.commits.iter().map(|commit| commit.by).collect();
    assert_eq!(by, [Person, Unknown]);
}

/// The base branch was not known until the next agent began.
#[test]
fn a_commit_that_nobody_was_named_for_does_not_become_that_of_the_next_agent() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.commit("by whom?");
    branch.change(TaskState::Error, Trigger::Retry);
    branch.note_with(None);
    branch.begin_agent();
    branch.commit("by the agent");
    branch.fail();
    assert_eq!(branch.by().0, [Unknown, Agent]);
}

/// A finding that is not true anymore says nothing about what comes after it.
#[test]
fn a_commit_that_was_undone_is_not_listed_and_is_the_same_once_it_is_back() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    let start = branch.repo.head();
    let undone = branch.commit("by a person");
    let known = branch.note();
    branch.change(TaskState::Error, Trigger::Retry);
    let history = branch.history();
    assert_eq!(history.by_hand, None, "it is as in the task");
    branch.repo.git(&["reset", "-q", "--hard", &start]);
    assert_eq!(branch.note_all(), None);
    branch.begin_agent();
    assert_eq!(branch.history().commits_by_hand, []);

    // A person takes it back in after the agent has ended.
    branch.fail();
    branch.repo.git(&["reset", "-q", "--hard", &undone]);
    assert_eq!(branch.look(), Some(known));
}

#[test]
fn what_was_said_first_about_a_commit_stays_after_a_run_that_did_not_get_to_its_gates() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.begin_gate();
    branch.commit("while the gates ran");
    branch.leave(true);
    branch.change(TaskState::Verifying, Trigger::CheckNotStarted);
    branch.commit("later");
    assert_eq!(branch.note().commits.len(), 2);
    branch.retry();
    branch.commit("by the agent");
    branch.fail();
    assert_eq!(branch.by(), (vec![Unknown, Person, Agent], false));
    let kept = branch.history().commits_by_hand;
    let kept: Vec<_> = kept.iter().map(|commit| commit.by).collect();
    assert_eq!(kept, [Unknown, Person]);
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
    let nothing = find(branch.repo.path(), Some("main"), "nook/2", &history).unwrap();
    assert_eq!(nothing.by_hand, None);
    // Without a worktree, nothing says where the branch began.
    let empty = History::read(recorded([Event::TaskCreated(created("nook/1"))]));
    let nothing = find(branch.repo.path(), Some("main"), "nook/1", &empty).unwrap();
    assert_eq!(nothing.by_hand, None);
}

#[test]
fn a_recorded_commit_that_git_does_not_have_is_an_error() {
    let mut branch = Branch::new();
    branch.commit("first");
    let commit = "1".repeat(40);
    let created = false;
    let recorded = CommitRecorded { commit, created };
    branch.events.push(Event::CommitRecorded(recorded));
    find(
        branch.repo.path(),
        Some("main"),
        "nook/1",
        &branch.history(),
    )
    .unwrap_err();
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
    branch.begin_agent();
    branch.commit("by the agent");
    branch.fail();
    branch.commit("first");
    let first = branch.note();
    branch.commit("second");
    let both = branch.note();
    assert_eq!(first.commits[..], both.commits[..2]);

    branch.retry();
    let kept = branch.history().commits_by_hand;
    assert_eq!(kept, both.commits[1..], "each is there once");
    // The next run failed before its gates. Its branch has nothing newer than its end.
    branch.fail();
    assert_eq!(branch.by().0, [Agent, Person, Person]);
    branch.retry();
    let kept = branch.history().commits_by_hand;
    assert_eq!(kept, both.commits[1..], "and once after another run too");

    // The recorded commit has both, also if the branch does not anymore.
    branch.record();
    branch.change(TaskState::Running, Trigger::AgentFailed);
    branch.repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let found = branch.note();
    assert_eq!(found.lost, [both.commits[2].line.clone()]);
    branch.retry();
    assert_eq!(branch.history().commits_by_hand, both.commits[1..]);
    // The next one has only the first.
    branch.record();
    assert_eq!(branch.history().commits_by_hand, both.commits[1..2]);
}

#[test]
fn a_commit_that_the_agent_dropped_is_not_one_of_the_task_once_its_work_is_recorded() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    let start = branch.repo.head();
    let dropped = branch.commit("by a person");
    let kept = branch.commit("by a person too");
    branch.retry();
    assert_eq!(branch.listed(), [&*dropped, &*kept]);
    // It takes only one of them over, with another hash.
    branch.repo.git(&["reset", "-q", "--hard", &start]);
    branch
        .repo
        .git(&["cherry-pick", "--allow-empty", "--no-ff", &kept]);
    branch.commit("by the agent");
    branch.begin_gate();
    assert_eq!(branch.listed(), [""; 0]);
}

#[test]
fn a_commit_that_came_with_a_merge_and_one_that_git_has_deleted_are_told_apart() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    let start = branch.repo.head();
    let merged = branch.commit("merged later");
    branch.retry();
    branch.fail();
    let git = |args: &[&str]| branch.repo.git(args);
    git(&["reset", "-q", "--hard", &start]);
    git(&["merge", "-q", "--no-ff", "-m", "Merge it", &merged]);
    branch.note();
    assert_eq!(branch.listed(), [&*merged], "the branch still has it");

    let git = |args: &[&str]| branch.repo.git(args);
    git(&["reset", "-q", "--hard", &start]);
    let (dir, file) = merged.split_at(2);
    let object = branch.repo.path().join(".git/objects").join(dir).join(file);
    std::fs::remove_file(object).unwrap();
    assert_eq!(branch.note_all(), None);
    assert_eq!(branch.listed(), [""; 0]);
}

/// Its run ended before a commit was recorded.
#[test]
fn a_commit_that_was_undone_after_a_run_is_not_shown_as_one_of_the_task() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    let start = branch.repo.head();
    let first = branch.commit("first");
    branch.note();
    branch.retry();
    branch.fail();
    assert!(!branch.history().has_base_commits);
    // So many come after it that it is not named anymore.
    for number in 1..=100 {
        branch.commit(&format!("commit {number}"));
    }
    branch.note();
    assert_eq!(branch.listed(), [first]);
    branch.repo.git(&["reset", "-q", "--hard", &start]);
    let found = branch.find(Some("main"));
    assert!(!is_known(&found, &branch.history()));
    assert_eq!(branch.note_all(), None);
    assert_eq!(branch.listed(), [""; 0]);
}

/// Nobody found the commit after the last run, so nothing but the list says that it was there.
#[test]
fn a_look_that_finds_nothing_is_news_if_the_task_still_lists_a_commit() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    let start = branch.repo.head();
    branch.commit("by a person");
    branch.retry();
    branch.fail();
    branch.repo.git(&["reset", "-q", "--hard", &start]);
    assert_eq!(branch.history().by_hand, None);
    let found = branch.find(Some("main"));
    assert_eq!((&found.by_hand, &found.kept), (&None, &Vec::new()));
    assert!(!is_known(&found, &branch.history()));
}

#[test]
fn what_an_earlier_run_left_does_not_make_the_commits_of_a_later_agent_those_of_a_person() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.retry();
    branch.commit("by the agent");
    // The daemon was killed before it recorded where this run left the branch.
    branch.change(TaskState::Running, Trigger::AgentFailed);
    assert_eq!(branch.by(), (vec![Unknown], true));
}

#[test]
fn a_conversation_without_a_word_changes_nothing_about_who_made_what() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.commit("by the agent");
    branch.fail();
    let left = branch.history().agent_left;
    branch.commit("by a person");
    let before = branch.note();
    branch.change(TaskState::Error, Trigger::Talk);
    branch.begin_step();
    assert_eq!(branch.history().left, None);
    let started = AgentStarted { pgid: 7 };
    branch.events.push(Event::AgentStarted(started));
    branch.leave(true);
    assert_ne!(branch.history().agent_left, left);
    let back = StateChanged::new(TaskState::Running, Trigger::AgentFailed, "test".to_owned());
    let back = StateChanged {
        back_from: Some(TaskState::Running),
        ..back.unwrap()
    };
    branch.events.push(Event::StateChanged(back));
    assert_eq!(branch.history().agent_left, left);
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
fn without_a_commit_to_compare_with_no_commit_of_a_person_is_kept() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.commit("agent");
    branch.fail();
    branch.commit("person");
    branch.retry();
    let history = branch.history();
    assert_eq!(history.commits_by_hand.len(), 1);
    assert_eq!(kept(branch.repo.path(), &history, &[]).unwrap(), []);
}

#[test]
fn a_run_that_ends_before_its_agent_does_not_take_the_commits_of_a_person_over() {
    let mut branch = Branch::new();
    branch.begin_agent();
    branch.fail();
    branch.commit("person");
    branch.note_all();
    branch.change(TaskState::Error, Trigger::Retry);
    assert_eq!(branch.history().commits_by_hand, [], "no agent has them");
    branch.note_all();
    branch.change(TaskState::Preparing, Trigger::PreparationFailed);
    assert_eq!(branch.history().commits_by_hand, [], "no agent had them");
}
