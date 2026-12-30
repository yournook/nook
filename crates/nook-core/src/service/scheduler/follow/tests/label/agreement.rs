//! Tests of the issues that somebody else wrote, which wait until a person agrees.
//! They protect `docs/security-model.md#what-nook-protects`,
//! "The issue of somebody else needs your agreement, which covers one text."

use super::*;
use crate::records::issue::agreement::{Agreement, AgreementPlan};

const THEIRS: LabeledIssue = of_a_stranger(OLD);

/// [`THEIRS`] after its author changed the text.
const CHANGED: LabeledIssue = of_a_stranger(NEW);

const UNREAD: &str = "#7 mika, who wrote it, is no member of the repository; read it and agree \
                      to it with `nook issue agree 7`";
const OUTDATED: &str = "#7 its text is not the one that you agreed to; read it and agree to it \
                        with `nook issue agree 7`";

impl Fixture {
    async fn plan_to_agree(&self, number: u64) -> Result<AgreementPlan, crate::Error> {
        self.scheduler.plan_agreement(project(), number).await
    }

    /// A person has read `issue`, and agrees.
    async fn agree_to(&self, issue: &LabeledIssue) {
        let agreed = self.scheduler.agree_to_issue(project(), read(issue));
        agreed.await.unwrap();
    }
}

#[tokio::test]
async fn an_issue_of_somebody_else_starts_with_the_text_that_a_person_agreed_to() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[THEIRS]).await;
    assert_eq!(fixture.tasks(), Vec::<String>::new());
    assert_eq!(fixture.left_out(), [UNREAD]);
    assert!(fixture.sync().left_out[0].needs_agreement);

    let plan = fixture.plan_to_agree(7).await.unwrap();
    assert_eq!(plan.issue, read(&THEIRS));
    assert_eq!(plan.author, "mika");
    assert_eq!(plan.agreement, Agreement::Missing);
    assert_eq!(plan.agreed_before, None);
    fixture.agree_to(&THEIRS).await;
    let plan = fixture.plan_to_agree(7).await.unwrap();
    assert_eq!(plan.agreement, Agreement::Given);
    assert_eq!(plan.agreed_before, None);
    fixture.follow(&[THEIRS]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);
    assert_eq!(fixture.left_out(), Vec::<String>::new());

    // The text changes, and the task starts before Nook hears of it.
    fixture.github.set_labeled_issues(&[CHANGED]);
    let task = fixture.finish(2).await;
    assert_eq!(fixture.said(), "old\n");
    assert_eq!(task.issue, Some(read(&THEIRS)));

    let requests = fixture.github.requests();
    assert!(requests.iter().any(|request| request.contains("graphql")));
    let asks_for_comments = |request: &&String| request.contains("comments");
    assert_eq!(requests.iter().find(asks_for_comments), None);
}

#[tokio::test]
async fn a_text_that_changed_after_a_person_read_it_starts_nothing() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.agree_to(&THEIRS).await;
    let other_title = LabeledIssue {
        title: "true Something else",
        changed: 1,
        ..THEIRS
    };
    let other_body = LabeledIssue {
        changed: 2,
        ..CHANGED
    };
    for changed in [other_title, other_body] {
        fixture.follow(&[changed]).await;
        assert_eq!(fixture.tasks(), Vec::<String>::new());
        assert_eq!(fixture.left_out(), [OUTDATED]);
        let plan = fixture.plan_to_agree(7).await.unwrap();
        assert_eq!(plan.agreement, Agreement::Outdated);
        assert_eq!(plan.agreed_before, Some(read(&THEIRS)));
        assert_eq!(plan.issue, read(&changed));
    }

    // The person agreed to the text, so it may come back.
    let back = LabeledIssue {
        changed: 3,
        ..THEIRS
    };
    fixture.follow(&[back]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);
}

#[tokio::test]
async fn a_queued_task_whose_text_changes_is_dropped_and_waits_for_a_new_agreement() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.agree_to(&THEIRS).await;
    fixture.follow(&[THEIRS]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);

    let dropped = "2 dropped: the text of issue #7 changed, and nobody has agreed to the new one";
    fixture.follow(&[CHANGED]).await;
    assert_eq!(fixture.tasks(), [dropped]);
    assert_eq!(fixture.left_out(), [OUTDATED]);

    fixture.agree_to(&CHANGED).await;
    fixture.follow(&[CHANGED]).await;
    assert_eq!(fixture.tasks(), [dropped, "3 queued"]);
    fixture.finish(3).await;
    assert_eq!(fixture.said(), "new\n");
    fixture.follow(&[CHANGED]).await;
    assert_eq!(fixture.tasks().len(), 2);
}

#[tokio::test]
async fn a_queued_task_gets_the_new_text_that_a_person_agreed_to_already() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.agree_to(&THEIRS).await;
    fixture.follow(&[THEIRS]).await;
    fixture.agree_to(&CHANGED).await;
    fixture.follow(&[CHANGED]).await;

    assert_eq!(fixture.tasks(), ["2 queued"]);
    fixture.finish(2).await;
    assert_eq!(fixture.said(), "new\n");
}

#[tokio::test]
async fn a_new_text_changes_nothing_for_a_task_that_a_person_dropped() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.agree_to(&THEIRS).await;
    fixture.follow(&[THEIRS]).await;
    let reason = Some("not now".to_owned());
    let dropped = fixture.scheduler.drop_task(project(), id(2), reason);
    dropped.await.unwrap();

    fixture.follow(&[CHANGED]).await;
    assert_eq!(fixture.left_out(), Vec::<String>::new());
    fixture.agree_to(&CHANGED).await;
    fixture.follow(&[CHANGED]).await;
    assert_eq!(fixture.tasks(), ["2 dropped: not now"]);
}

#[tokio::test]
async fn a_task_that_runs_goes_on_with_the_text_that_a_person_agreed_to() {
    let mut fixture = Fixture::holding(SYNC);
    fixture.agree_to(&THEIRS).await;
    fixture.follow(&[THEIRS]).await;
    fixture.follow(&[CHANGED]).await;

    assert_eq!(fixture.left_out(), Vec::<String>::new());
    assert_eq!(fixture.tasks().len(), 1);
    fixture.finish(1).await;
    assert_eq!(fixture.said(), "old\n");
}

#[tokio::test]
async fn an_agreement_stays_while_the_issues_are_not_followed() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.agree_to(&THEIRS).await;
    fixture.set("");
    fixture.follow(&[THEIRS]).await;
    assert_eq!(fixture.tasks(), Vec::<String>::new());

    fixture.set(SYNC);
    fixture.follow(&[THEIRS]).await;
    assert_eq!(fixture.tasks(), ["2 queued"]);
}

#[tokio::test]
async fn only_an_open_issue_of_a_project_can_be_agreed_to() {
    let fixture = Fixture::new();
    let closed = LabeledIssue {
        number: 8,
        is_open: false,
        ..THEIRS
    };
    fixture.github.set_labeled_issues(&[OLD, closed]);

    let of_a_member = fixture.plan_to_agree(7).await.unwrap();
    assert_eq!(of_a_member.agreement, Agreement::NotNeeded);
    for number in [8, 9] {
        let error = fixture.plan_to_agree(number).await.unwrap_err();
        let says = format!("GitHub shows no open issue #{number} in yournook/app");
        assert_eq!(error.to_string(), says);
    }
    let unknown: ProjectName = "other".parse().unwrap();
    let agreed = fixture.scheduler.agree_to_issue(unknown, read(&THEIRS));
    agreed.await.unwrap_err();
}

#[tokio::test]
async fn the_task_is_made_as_soon_as_a_person_agrees() {
    let mut fixture = Fixture::with_a_full_queue(SYNC).await;
    fixture.follow(&[THEIRS]).await;
    let other = LabeledIssue {
        number: 8,
        ..THEIRS
    };
    fixture.github.set_labeled_issues(&[THEIRS, other]);
    let mut following = JoinSet::new();
    let never_again = Duration::from_hours(24);
    following.spawn(fixture.scheduler.clone().follow_pull_requests(never_again));
    // The first round is over once the database has the other issue.
    let store = fixture.store();
    let first = spawn_blocking(move || {
        wait_until(LONG, || match store.issues().unwrap().len() {
            2 => Ok(()),
            known => Err(known),
        });
    });
    first.await.unwrap();
    assert_eq!(fixture.tasks(), Vec::<String>::new());

    fixture.agree_to(&THEIRS).await;
    let store = fixture.store();
    let made = spawn_blocking(move || {
        wait_until(LONG, || {
            store.task(id(2)).map_err(|error| error.to_string())
        })
    });
    assert_eq!(made.await.unwrap().issue, Some(read(&THEIRS)));
}
