//! Tests of what an issue says after the file of a task gave the task another issue, or none.

use nook_protocol::event::{Event, Replanned};

use super::*;
use crate::records::task::TaskState::Waiting;

const REVIEW: [&str; 1] = ["nook: needs review"];

impl Fixture {
    /// A task from the issue `number` that has not started, but waits for a person, because it
    /// needs one that was dropped.
    fn stuck(&self, number: u64) -> TaskId {
        let mut store = self.store();
        let dropped = TaskCreated {
            state: Dropped,
            ..created(&format!("dropped/{}", store.last_seq().unwrap()))
        };
        let dropped = store.create_task(|_| dropped).unwrap().id;
        let new = TaskCreated {
            state: Waiting,
            after: vec![dropped],
            ..created(&format!("nook/{dropped}"))
        };
        let new = new.with_issue(Some(issue(number)));
        store.create_task(|_| new).unwrap().id
    }

    /// As if the file of the task named the issue `number` now, or none.
    fn give(&self, id: TaskId, number: Option<u64>) {
        let replanned = Replanned {
            issue: number.map(issue),
            ..Replanned::without_file(&self.task(id))
        };
        let mut store = self.store();
        let mut attempt = store.attempt().unwrap();
        let event = Event::Replanned(Box::new(replanned));
        attempt.add(vec![(id, event)]).unwrap();
        attempt.record().unwrap();
    }

    /// Nothing is left to write in the next rounds.
    async fn assert_settled(&mut self) {
        let requests = self.requests();
        self.round().await;
        self.restart();
        self.round().await;
        assert_eq!(self.requests(), requests);
    }
}

fn is_stuck(id: TaskId) -> String {
    let state = "waits for something else to be done first";
    waits(id.get(), state, "a task that it needs was given up")
}

fn has_left(id: TaskId) -> String {
    let state = "has left this issue, and does not work on it anymore";
    says(id.get(), state)
}

#[tokio::test]
async fn the_old_issue_hears_that_the_task_has_left_it_and_the_new_one_begins_anew() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.stuck(7);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [is_stuck(id)]);
    assert_eq!(fixture.github.issue_labels(7), REVIEW);
    let first = fixture.github.issue_comments(7);

    fixture.give(id, Some(8));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(id)]);
    assert_eq!(fixture.github.issue_labels(7), none());
    assert_eq!(fixture.comments(8), [is_stuck(id)]);
    assert_eq!(fixture.github.issue_labels(8), REVIEW);
    fixture.assert_settled().await;

    // Now it has no issue at all.
    fixture.give(id, None);
    fixture.round().await;
    assert_eq!(fixture.comments(8), [has_left(id)]);
    assert_eq!(fixture.github.issue_labels(8), none());
    fixture.assert_settled().await;

    // Back on the first one, it goes on with the comment that is there.
    fixture.give(id, Some(7));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [is_stuck(id)]);
    assert_eq!(fixture.github.issue_labels(7), REVIEW);
    let now = fixture.github.issue_comments(7);
    assert!(now.keys().eq(first.keys()), "{now:?}");
    fixture.give(id, Some(8));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(id)]);
    assert_eq!(fixture.comments(8), [is_stuck(id)]);
    assert_eq!(fixture.problem(id).await, None);
}

#[tokio::test]
async fn a_label_stays_on_the_old_issue_while_another_task_of_it_needs_it() {
    let mut fixture = Fixture::new(LABELS);
    let [leaves, stays] = [7, 7].map(|number| fixture.stuck(number));
    fixture.round().await;

    fixture.give(leaves, Some(8));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(leaves), is_stuck(stays)]);
    assert_eq!(fixture.github.issue_labels(7), REVIEW);

    // The one that has left it set the label too, so it is still removed after the other one.
    fixture.go(stays, &[Dropped]);
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), none());
    assert_eq!(fixture.github.issue_labels(8), REVIEW);
    fixture.assert_settled().await;
}

#[tokio::test]
async fn an_old_issue_that_takes_nothing_does_not_hold_up_the_new_one() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.stuck(7);
    fixture.round().await;
    fixture.github.refuse_comments(Some("This issue is locked"));
    fixture.give(id, None);
    // It fails twice, so three rounds are left out after that.
    for _ in 0..3 {
        fixture.round().await;
    }
    let why = "issue #7, which the task has left: This issue is locked (HTTP 403)";
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

    fixture.github.refuse_comments(None);
    fixture.give(id, Some(8));
    fixture.round().await;
    assert_eq!(fixture.comments(8), [is_stuck(id)]);
    assert_eq!(fixture.comments(7), [is_stuck(id)]);
    assert_eq!(fixture.problem(id).await.as_deref(), Some(why));
    for _ in 0..3 {
        fixture.round().await;
    }
    assert_eq!(fixture.comments(7), [has_left(id)]);
    assert_eq!(fixture.problem(id).await, None);

    // What went wrong with both is told of both.
    fixture.github.refuse_comments(Some("No"));
    fixture.give(id, Some(7));
    fixture.round().await;
    let both = "No (HTTP 403); issue #8, which the task has left: No (HTTP 403)";
    let told = fixture.problem(id).await.unwrap();
    let mut told: Vec<_> = told.split("; ").collect();
    told.sort_unstable();
    assert_eq!(told.join("; "), both);
}

#[tokio::test]
async fn a_comment_whose_answer_was_lost_is_found_after_a_restart_also_if_the_task_has_left() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.stuck(7);
    fixture.github.lose_answers(true);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [is_stuck(id)]);
    fixture.github.lose_answers(false);

    fixture.give(id, None);
    fixture.restart();
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(id)]);
    fixture.assert_settled().await;
}

#[tokio::test]
async fn another_login_that_may_not_change_the_old_comment_writes_one_of_its_own() {
    for is_answer_lost in [false, true] {
        let mut fixture = Fixture::new(WRITE);
        let id = fixture.stuck(7);
        // Without the answer, Nook knows the comment only by its first line.
        fixture.github.lose_answers(is_answer_lost);
        fixture.round().await;
        fixture.github.lose_answers(false);
        fixture.github.switch_login();
        fixture.give(id, None);

        // It has no right to write at all yet, which is told, and tried again.
        fixture.github.refuse_comments(Some("Must have access"));
        fixture.restart();
        fixture.round().await;
        assert_eq!(fixture.comments(7), [is_stuck(id)]);
        let why = "issue #7, which the task has left: Must have access (HTTP 403)";
        assert_eq!(fixture.problem(id).await.as_deref(), Some(why));

        fixture.github.refuse_comments(None);
        fixture.restart();
        fixture.round().await;
        assert_eq!(fixture.comments(7), [is_stuck(id), has_left(id)]);
        assert_eq!(fixture.problem(id).await, None);
        fixture.assert_settled().await;

        // Back on the issue, it goes on with its own.
        fixture.give(id, Some(7));
        fixture.round().await;
        assert_eq!(fixture.comments(7), [is_stuck(id), is_stuck(id)]);
    }
}

#[tokio::test]
async fn the_comment_of_another_login_is_found_among_those_that_it_may_not_change() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.stuck(7);
    fixture.round().await;
    let (_, first) = fixture.github.issue_comments(7).pop_first().unwrap();
    fixture.github.switch_login();
    fixture.give(id, None);
    fixture.github.lose_answers(true);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [is_stuck(id), has_left(id)]);

    // Somebody can copy one with its first line, which GitHub does not show.
    fixture.github.lose_answers(false);
    let (last, _) = fixture.github.issue_comments(7).pop_last().unwrap();
    fixture.github.add_foreign_comment(7, last + 1, &first);
    fixture.restart();
    fixture.round().await;
    let all = [is_stuck(id), has_left(id), is_stuck(id)];
    assert_eq!(fixture.comments(7), all);
    assert_eq!(fixture.problem(id).await, None);
    fixture.assert_settled().await;
}

#[tokio::test]
async fn an_old_comment_that_somebody_else_rewrote_is_still_there() {
    let mut fixture = Fixture::new(WRITE);
    let id = fixture.stuck(7);
    fixture.round().await;
    let (&first, _) = fixture.github.issue_comments(7).first_key_value().unwrap();
    // It has lost the first line, by which Nook finds it.
    fixture.github.switch_login();
    fixture.github.add_foreign_comment(7, first, "Rewritten");
    fixture.give(id, None);
    fixture.round().await;
    let own = has_left(id);
    assert_eq!(fixture.comments(7), ["Rewritten", own.as_str()]);
    fixture.assert_settled().await;
}

#[tokio::test]
async fn an_old_issue_without_a_comment_gets_none() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.stuck(7);
    fixture.round().await;
    let (&first, _) = fixture.github.issue_comments(7).first_key_value().unwrap();
    fixture.github.delete_comment(7, first);
    fixture.give(id, None);
    fixture.round().await;
    assert_eq!(fixture.comments(7), none());
    assert_eq!(fixture.github.issue_labels(7), none());
    fixture.assert_settled().await;

    // It gets one once the task is back, and that hears of the next change.
    fixture.give(id, Some(7));
    fixture.round().await;
    assert_eq!(fixture.comments(7), [is_stuck(id)]);
    // No round has seen the task with this one.
    fixture.give(id, Some(8));
    fixture.give(id, None);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(id)]);
    assert_eq!(fixture.comments(8), none());
    fixture.assert_settled().await;
}

#[tokio::test]
async fn an_old_issue_that_was_deleted_is_no_problem() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.stuck(7);
    fixture.round().await;
    fixture.github.delete_issue(7);
    fixture.give(id, None);
    fixture.round().await;
    assert_eq!(fixture.problem(id).await, None);
    fixture.assert_settled().await;
}

#[tokio::test]
async fn an_old_issue_hears_of_it_once_the_setting_is_on_again_also_if_the_task_is_closed() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.stuck(7);
    fixture.round().await;
    fixture.github.refuse_comments(Some("This issue is locked"));
    fixture.give(id, None);
    fixture.round().await;
    fixture.github.refuse_comments(None);
    assert!(fixture.problem(id).await.is_some());

    fixture.set("");
    fixture.assert_settled().await;
    assert_eq!(fixture.comments(7), [is_stuck(id)]);
    assert_eq!(fixture.problem(id).await, None);

    fixture.set(LABELS);
    fixture.go(id, &[Dropped]);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(id)]);
    assert_eq!(fixture.github.issue_labels(7), none());
}

#[tokio::test]
async fn an_old_issue_keeps_its_labels_while_a_project_cannot_be_read() {
    let mut fixture = Fixture::new(LABELS);
    let id = fixture.stuck(7);
    fixture.round().await;
    let (clone, mut store) = fixture.clone_project();
    create_in(&mut store, 7);
    clone.write_nook_toml("[");
    clone.commit("broken settings");
    fixture.give(id, None);
    fixture.round().await;
    assert_eq!(fixture.comments(7), [has_left(id)]);
    assert_eq!(fixture.github.issue_labels(7), REVIEW);

    clone.write_nook_toml("");
    clone.commit("settings that can be read");
    fixture.round().await;
    assert_eq!(fixture.github.issue_labels(7), RUNNING);
}
