//! What a person changed about a task by hand, and a file that says something else since. Also a
//! task whose events this Nook cannot read, which a newer one may have recorded.

use nook_protocol::requests::AskedBy;

use super::*;
use crate::records::issue::Issue;
use crate::records::prompt::NewPrompt;
use crate::service::file_plan::Key;

impl Fixture {
    async fn write(&self, number: u64, text: &str) {
        let App {
            scheduler, project, ..
        } = &self.app;
        let new = NewPrompt {
            text: text.to_owned(),
            expects: None,
        };
        let written = scheduler.edit_prompt(project.clone(), id(number), new);
        written.await.unwrap();
    }

    /// What is different now, after the user agreed to what they had `seen`. Nothing is changed.
    async fn asks_again(&self, text: &str, seen: Vec<Step>) -> Vec<Step> {
        let before = self.last_seq();
        let response = self.give(text, Some(seen)).await;
        let Response::FileDiffers { difference, .. } = response else {
            panic!("{response:?}");
        };
        assert_eq!(self.last_seq(), before);
        difference
    }
}

fn field(key: Key, from: Option<&str>, to: Option<&str>) -> FieldChange {
    FieldChange {
        key,
        from: from.map(str::to_owned),
        to: to.map(str::to_owned),
    }
}

#[tokio::test]
async fn a_text_that_a_person_wrote_stays_unless_the_file_says_another_prompt() {
    let fixture = Fixture::with_plan().await;
    fixture.write(3, "Mine").await;
    assert_eq!(fixture.differs(PLAN).await, []);
    let asked = || {
        let history = fixture.app.open_store().history(id(3)).unwrap();
        assert_eq!(history.asked.len(), 1);
        assert_eq!(history.undelivered.prompts(), [&*history.asked[0].text]);
        history.asked[0].text.clone()
    };

    let urgent = PLAN.replace("after = [", "priority = \"urgent\"\nafter = [");
    assert_eq!(fixture.apply(&urgent).await, (vec![], vec![3]));
    let task = fixture.task(3);
    assert_eq!(task.priority, Priority::Urgent);
    assert_eq!(task.prompt.as_deref(), Some("Mine"));
    assert!(task.has_own_prompt);
    assert_eq!(asked(), "Mine");

    let other = urgent.replace("Use the table", "Use both");
    let lost = field(Key::Prompt, Some("Mine"), Some("Use both"));
    assert_eq!(fixture.differs(&other).await[0].fields, [lost]);
    assert_eq!(fixture.apply(&other).await, (vec![], vec![3]));
    let task = fixture.task(3);
    assert_eq!(task.prompt.as_deref(), Some("Use both"));
    assert!(!task.has_own_prompt);
    assert_eq!(asked(), "Use both");
}

#[tokio::test]
async fn what_a_person_changes_after_the_question_is_shown_before_it_gets_lost() {
    let fixture = Fixture::with_plan().await;
    let changed = PLAN.replace("Use the table\"", "Use both\"\nagent = \"other\"");
    let mut seen = fixture.differs(&changed).await;
    for text in ["Mine", "Mine too"] {
        fixture.write(3, text).await;
        seen = fixture.asks_again(&changed, seen).await;
        let expected = [
            field(Key::Prompt, Some(text), Some("Use both")),
            field(Key::Agent, Some("fake"), Some("other")),
        ];
        assert_eq!(seen[0].fields, expected);
        assert_eq!(fixture.task(3).prompt.as_deref(), Some(text));
    }
    let by_hand = Reschedule {
        agent: Some("other".to_owned()),
        ..Reschedule::default()
    };
    fixture.reschedule(3, by_hand).await;
    seen = fixture.asks_again(&changed, seen).await;
    let agent = field(Key::Agent, Some("other"), Some("other"));
    assert_eq!(seen[0].fields[1], agent);

    let response = fixture.give(&changed, Some(seen)).await;
    assert!(matches!(response, Response::FileApplied { .. }));
    assert_eq!(fixture.task(3).prompt.as_deref(), Some("Use both"));
}

#[tokio::test]
async fn a_text_that_a_person_wrote_is_shown_and_lost_with_another_issue() {
    let with_issue = "[[task]]\nname = \"login\"\nprompt = \"Now.\"\nissue = 7\n";
    let without = with_issue.replace("issue = 7\n", "");
    for by_hand in [None, Some("Mine")] {
        let fixture = Fixture::new();
        let issue = Issue {
            number: 7,
            url: "https://github.com/yournook/app/issues/7".to_owned(),
            title: "Slow login".to_owned(),
            body: String::new(),
        };
        let entry = TaskFile::parse(with_issue).tasks.remove(0);
        let new = nook_protocol::event::TaskCreated {
            state: Queued,
            prompt: Some(issue.text_with(Some("Now."))),
            issue: Some(issue),
            from_file: Some(Box::new(crate::service::file_plan::FromFile {
                path: "plan.toml".to_owned(),
                round: 1,
                entry,
            })),
            ..created("nook/2")
        };
        fixture.app.open_store().create_task(|_| new).unwrap();
        let mut expected = vec![field(Key::Issue, Some("#7"), None)];
        if let Some(text) = by_hand {
            fixture.write(2, text).await;
            expected.insert(0, field(Key::Prompt, Some(text), Some("Now.")));
        }

        assert_eq!(fixture.differs(&without).await[0].fields, expected);
        assert_eq!(fixture.apply(&without).await, (vec![], vec![2]));
        let task = fixture.task(2);
        assert_eq!((task.prompt.as_deref(), task.issue), (Some("Now."), None));
        let history = fixture.app.open_store().history(id(2)).unwrap();
        assert_eq!(history.asked[0].text, "Now.");
        assert_eq!(history.asked[0].by, AskedBy::User);
    }
}

#[tokio::test]
async fn an_event_that_cannot_be_read_does_not_make_the_file_useless() {
    let fixture = Fixture::with_plan().await;
    let sql = "INSERT INTO events (task_id, kind, data, recorded_at) \
               VALUES (?1, 'future_thing', '{}', 0)";
    for number in [2, 3] {
        let store = fixture.app.open_store();
        store.conn().execute(sql, [number]).unwrap();
        assert!(store.history(id(number)).is_err());
    }

    assert_eq!(fixture.differs(PLAN).await, []);
    let changed = PLAN.replace("Use the table\"", "Use it\"\nagent = \"other\"");
    let agent = field(Key::Agent, Some("fake"), Some("other"));
    assert_eq!(fixture.differs(&changed).await[0].fields[1], agent);
    assert_eq!(fixture.apply(&changed).await, (vec![], vec![3]));
    let again = GivenFile {
        path: "plan.toml".to_owned(),
        again: true,
        is_unclear: false,
        seen: None,
    };
    let created = fixture.request(&changed, false, Some(again)).await;
    assert_eq!(numbers(created), [4, 5]);
}
