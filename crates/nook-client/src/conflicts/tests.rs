use nook_core::conflicts::{Comes, ConflictWith, OtherTask, TaskConflicts};
use nook_core::taken_in::Turned;
use nook_core::task::{TaskId, TaskState};

use super::{count, describe};

fn base(comes: Comes) -> ConflictWith {
    ConflictWith {
        base: "main".to_owned(),
        task: None,
        files: vec!["src/api.rs".to_owned()],
        more_files: 0,
        comes,
        turned: None,
    }
}

fn other(id: u64, state: TaskState, pull_request: Option<u64>) -> ConflictWith {
    ConflictWith {
        task: Some(OtherTask {
            id: TaskId::new(id).unwrap(),
            title: "Show unread messages".to_owned(),
            state,
            pull_request,
            merges_by_itself: false,
        }),
        ..base(Comes::AfterAMerge)
    }
}

/// Task 19, whose pull request 40 merges by itself.
fn merging(comes: Comes, turned: Option<Turned>) -> ConflictWith {
    let mut with = other(19, TaskState::Passed, Some(40));
    with.task.as_mut().unwrap().merges_by_itself = true;
    ConflictWith {
        comes,
        turned,
        ..with
    }
}

/// #644, "Show it"
#[test]
fn a_task_that_was_taken_in_is_shown_as_that() {
    let with = merging(Comes::TakenIn, None);
    let expected = "\
conflicts with 19 · Show unread messages (PR #40, merges by itself)
  src/api.rs
Taken in before the gates. This task comes after 19 now.";
    assert_eq!(describe(&known(&[with], None), "f"), expected);

    for (comes, expected) in [
        (
            Comes::BeingSolved,
            "Nothing to do now. The agent of this task solves it.",
        ),
        (Comes::Now, "f lets the agent of this task solve it."),
        (
            Comes::AfterAnotherRun,
            "This task comes after 19 now, but its branch does not have those changes yet. A fix can \
             solve it once the gates of this run or of the next one have ended.",
        ),
    ] {
        let said = describe(&known(&[merging(comes, None)], None), "f");
        assert_eq!(said.lines().last(), Some(expected));
    }
}

/// #644, "the task shows that and what a person can do"
#[test]
fn a_task_that_changed_its_mind_is_shown_with_what_a_person_can_do() {
    let says = |comes, turned, expected: &str| {
        let said = describe(&known(&[merging(comes, Some(turned))], None), "f");
        assert_eq!(said.lines().last(), Some(expected));
    };
    let taken_in = "Taken in before the gates. This task comes after 19 now.";
    let early = "task can only have a pull request that is opened early";
    let shows = "and shows the changes of 19 too. They stay in this branch.";
    for (turned, since) in [
        (
            Turned::Dropped,
            "But 19 was dropped since. Retry it. Without that, this",
        ),
        (
            Turned::Cleaned,
            "But 19 was cleaned since, so Nook does not follow its pull request anymore. This",
        ),
        (
            Turned::Closed,
            "But the pull request of 19 was closed since. Open that again or replace it. Without \
             that, this",
        ),
        (
            Turned::AutoMergeOff,
            "But the pull request of 19 does not merge by itself anymore. Merge it yourself. Without \
             that, this",
        ),
    ] {
        let expected = format!("{taken_in} {since} {early} {shows}");
        says(Comes::TakenIn, turned, &expected);
        // The branch does not have the changes.
        let expected = format!("f lets the agent of this task solve it. {since} {early}.");
        says(Comes::Now, turned, &expected);
        let approved = "This task was approved without the changes of 19.";
        let expected = format!("{approved} {since} {early}.");
        says(Comes::AfterAMerge, turned, &expected);
    }
    for (comes, begin, solved) in [
        (Comes::TakenIn, taken_in, ""),
        (
            Comes::AfterAMerge,
            "This task was approved without the changes of 19.",
            "",
        ),
        (
            Comes::Now,
            "f lets the agent of this task solve it.",
            "this conflict is solved, ",
        ),
    ] {
        let expected = format!(
            "{begin} But 19 has other commits since. Once {solved}Nook has them and 19 has passed, an \
             update of this task brings them in."
        );
        says(comes, Turned::NewCommits, &expected);
    }
}

fn known(with: &[ConflictWith], not_known: Option<&str>) -> TaskConflicts {
    TaskConflicts {
        looked_at: None,
        not_known: not_known.map(str::to_owned),
        with: with.to_vec(),
    }
}

/// docs/terminal-ui/conflicts.md
#[test]
fn the_list_says_how_much_there_is() {
    let main = base(Comes::Now);
    let [one, two] = [23, 25].map(|id| other(id, TaskState::Running, None));
    for (with, not_known, expected) in [
        (vec![], None, None),
        (vec![], Some("no answer"), Some("not known")),
        (vec![main.clone()], None, Some("main")),
        (vec![one.clone()], Some("no answer"), Some("1 task")),
        (vec![one.clone(), two.clone()], None, Some("2 tasks")),
        (vec![main, one, two], None, Some("main and 2 tasks")),
    ] {
        assert_eq!(count(&known(&with, not_known)).as_deref(), expected);
    }
}

/// #644, "Show it"
#[test]
fn a_conflict_with_a_task_names_it_with_its_state_and_the_files() {
    let mut with = other(23, TaskState::Running, None);
    with.files.push("src/config.rs".to_owned());
    let expected = "\
conflicts with 23 · Show unread messages (working)
  src/api.rs
  src/config.rs
Nothing to do now. The one that is merged later gets the conflict with main then. \
Before its gates, Nook can ask its agent once to solve that. Later, a fix does it.";
    assert_eq!(describe(&known(&[with.clone()], None), "f"), expected);

    with.more_files = 1;
    let said = describe(&known(&[with], None), "f");
    assert!(
        said.contains("  src/config.rs\n  and 1 more\nNothing"),
        "{said}"
    );
}

/// #644, "The state of the other task is in the brackets, and its pull request if it has one"
#[test]
fn the_brackets_say_how_far_the_other_task_is() {
    for (state, pull_request, expected) in [
        (TaskState::Preparing, None, "(working)"),
        (TaskState::Running, Some(40), "(working, PR #40)"),
        (TaskState::Verifying, None, "(the gates run)"),
        (TaskState::NeedsReview, None, "(needs review)"),
        (TaskState::NeedsReview, Some(40), "(needs review, PR #40)"),
        (TaskState::Passed, None, "(passed)"),
        (TaskState::Passed, Some(40), "(PR #40)"),
    ] {
        let said = describe(&known(&[other(23, state, pull_request)], None), "f");
        let first = said.lines().next().unwrap();
        assert!(first.ends_with(expected), "{first}");
    }
}

#[test]
fn a_conflict_with_the_base_branch_says_when_it_comes() {
    for (comes, expected) in [
        (
            Comes::AfterTheAgent,
            "Nothing to do now. If Nook takes main in before the gates, the conflict comes then, and \
             Nook can ask the agent once to solve it.",
        ),
        (
            Comes::BeingSolved,
            "Nothing to do now. The agent of this task solves it.",
        ),
        (
            Comes::AfterAnotherRun,
            "Nothing takes in main now. The conflict comes after",
        ),
        (
            Comes::Now,
            "`nook task fix 7` lets the agent of this task solve it.",
        ),
    ] {
        let said = describe(&known(&[base(comes)], None), "`nook task fix 7`");
        let begin = format!("conflicts with main\n  src/api.rs\n{expected}");
        assert!(said.starts_with(&begin), "{said}");
    }
}

/// #644, "Not known is never 'no conflict'"
#[test]
fn what_is_not_known_is_said_in_one_line() {
    assert_eq!(describe(&known(&[], None), "f"), "");
    let said = describe(&known(&[], Some("fatal: a\nfatal: b\n")), "f");
    assert_eq!(said, "conflicts not known: fatal: a fatal: b");
    let with = [base(Comes::Now)];
    let said = describe(&known(&with, Some("it took too long")), "f");
    let expected = "solve it.\n\nnot known if there are more: it took too long";
    assert!(said.ends_with(expected), "{said}");
}

/// #644, "Titles and paths are text that nobody checked"
#[test]
fn titles_and_paths_cannot_change_what_a_terminal_shows() {
    let mut with = other(23, TaskState::Running, None);
    with.task.as_mut().unwrap().title = "a\nb\u{1b}[2J".to_owned();
    with.files = vec!["c\nd\u{202e}".to_owned()];
    with.base = "e\u{7}".to_owned();
    let main = ConflictWith {
        task: None,
        ..with.clone()
    };
    let known = known(&[main, with], None);
    let said = describe(&known, "f") + &count(&known).unwrap();
    let is_bad = |char: char| (char.is_control() && char != '\n') || char == '\u{202e}';
    assert!(!said.contains(is_bad), "{said:?}");
    assert!(
        said.contains("23 · a b") && said.contains("  c d"),
        "{said}"
    );
}
