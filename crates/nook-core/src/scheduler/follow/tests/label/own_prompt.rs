//! Tests of a task from an issue whose text a person changed before it started.

use std::collections::HashMap;

use super::*;
use crate::prompt::NewPrompt;
use crate::requests::AskedBy;
use crate::scheduler::follow::Round;

const MINE: &str = r#"echo mine > code
cp code "$home/said.$$" && mv "$home/said.$$" "$home/said""#;

/// [`OLD`] after a stranger changed the text, to which nobody has agreed.
const THEIRS: LabeledIssue = of_a_stranger(NEW);

impl Fixture {
    /// Task 2, which is queued and made from [`OLD`].
    async fn from_an_issue() -> Self {
        let mut fixture = Self::with_a_full_queue(SYNC).await;
        fixture.follow(&[OLD]).await;
        assert_eq!(fixture.tasks(), ["2 queued"]);
        fixture
    }

    async fn write_mine(&self) {
        let new = NewPrompt {
            text: MINE.to_owned(),
            expects: None,
        };
        let written = self.scheduler.edit_prompt(project(), id(2), new);
        written.await.unwrap();
    }

    fn mine(&self) -> Task {
        self.store().task(id(2)).unwrap()
    }
}

#[tokio::test]
async fn a_changed_issue_leaves_what_a_person_wrote_and_says_so() {
    for changed in [NEW, THEIRS] {
        let mut fixture = Fixture::from_an_issue().await;
        fixture.write_mine().await;
        let task = fixture.mine();
        assert_eq!(task.issue, Some(read(&OLD)), "only the task has the text");

        fixture.follow(&[changed]).await;

        let expected = IssueChange {
            has_new_text: true,
            ..IssueChange::default()
        };
        assert_eq!(fixture.mine().issue_change, expected);
        assert_eq!(fixture.tasks(), ["2 queued"]);
        let events = fixture.store().events(id(2)).unwrap().len();
        fixture.follow(&[changed]).await;
        assert_eq!(fixture.store().events(id(2)).unwrap().len(), events);
        fixture.finish(2).await;
        assert_eq!(fixture.said(), "mine\n");
    }
}

#[tokio::test]
async fn an_issue_that_is_done_still_drops_a_task_with_a_text_of_a_person() {
    let mut fixture = Fixture::from_an_issue().await;
    fixture.write_mine().await;
    fixture.follow(&[UNLABELED]).await;
    let dropped = "2 dropped: issue #7 lost the label \"nook\"";
    assert_eq!(fixture.tasks(), [dropped]);
}

#[tokio::test]
async fn what_a_person_writes_while_nook_looks_at_the_issue_stays() {
    let fixture = Fixture::from_an_issue().await;
    let before = fixture.mine();
    let asked = |fixture: &Fixture| fixture.store().history(id(2)).unwrap().asked;
    assert_eq!(asked(&fixture)[0].by, AskedBy::Issue);
    fixture.write_mine().await;
    let now = fixture.mine();

    let mut store = fixture.store();
    store.update_issue(id(2), read(&NEW)).unwrap();
    assert_eq!(fixture.mine(), now);
    let project = project();
    let mut round = Round {
        scheduler: &fixture.scheduler,
        project: &project,
        repo: fixture.repo.path(),
        store,
        log_tries: &mut HashMap::new(),
        to_follow: Vec::new(),
    };
    let drop = |round: &mut Round<'_>, seen: &Task| {
        let dropped = round.drop_unstarted(seen, IssueChange::default(), "changed".to_owned());
        dropped.unwrap();
    };
    drop(&mut round, &before);
    assert_eq!(fixture.mine(), now);
    assert_eq!(asked(&fixture)[0].by, AskedBy::User);
    drop(&mut round, &now);
    assert_eq!(fixture.tasks(), ["2 dropped: changed"]);
}
