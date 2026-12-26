//! What is recorded when the file that a task comes from says something else about it.
//! `Scheduler::request_all` records it in one step with everything else that the file changes.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::FromFile;
use crate::issue::Issue;
use crate::pattern::PathPattern;
use crate::task::{Task, TaskTitle};

/// The data of [`Event::Replanned`](crate::event::Event::Replanned). The file says something
/// else about a task that has not started, or does not have it anymore. Everything is here as it
/// is from then on, also what stayed the same. The priority, what the task waits for, and its
/// agent are in the [`Rescheduled`](crate::event::Rescheduled) that is recorded too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replanned {
    /// `None` if the file does not have the task anymore. It is dropped then, and an entry that
    /// gets its name later is another task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_file: Option<Box<FromFile>>,
    /// All of it, with the text of the issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    /// The name of the branch, which does not exist yet.
    pub branch: String,
    /// The directory of the worktree, which does not exist either.
    pub worktree: PathBuf,
}

impl Replanned {
    /// `task` as it is, but with nothing that says that it is from a file.
    pub(crate) fn without_file(task: &Task) -> Self {
        Self {
            from_file: None,
            prompt: task.prompt.clone(),
            issue: task.issue.clone(),
            title: task.given_title.clone(),
            scope: task.scope.clone(),
            branch: task.branch.clone(),
            worktree: task.worktree.clone(),
        }
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::Replanned;
    use crate::event::Event;
    use crate::file_plan::FromFile;
    use crate::protocol::Response;
    use crate::protocol::samples::issue::sample_issue;
    use crate::protocol::samples::sample_recorded;
    use crate::scheduler::PlannedTask;

    pub(crate) fn sample_from_file() -> Box<FromFile> {
        Box::new(FromFile {
            path: "plans/app.toml".to_owned(),
            round: 2,
            entry: PlannedTask {
                name: Some("api".to_owned()),
                prompt: Some("Use the table".to_owned()),
                ..PlannedTask::default()
            },
        })
    }

    pub(crate) fn sample_replanned() -> Replanned {
        Replanned {
            from_file: Some(sample_from_file()),
            prompt: Some("Use the table".to_owned()),
            issue: Some(sample_issue()),
            title: Some("Fix \"it\"".parse().unwrap()),
            scope: vec!["src/**".parse().unwrap()],
            branch: "feature/x".to_owned(),
            worktree: "/n/worktrees/app/feature-x".into(),
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        let replanned = Box::new(sample_replanned());
        vec![sample_recorded(42, Event::Replanned(replanned))]
    }
}

#[cfg(test)]
mod tests {
    use super::Replanned;
    use crate::event::{Event, IssueChange, PromptChanged, TaskCreated};
    use crate::issue::Issue;
    use crate::prompt::{Expected, NewPrompt};
    use crate::protocol::samples::issue::sample_issue;
    use crate::reach::event::samples::sample_reach;
    use crate::requests::{AskedBy, AskedPart};
    use crate::store::fixture::{Fixture, created, recorded};
    use crate::task::history::History;
    use crate::task::{Task, TaskState};

    #[test]
    fn what_became_of_an_issue_is_forgotten_only_if_the_task_gets_another_one() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let init = |_| TaskCreated {
            state: TaskState::Queued,
            issue: Some(sample_issue()),
            ..created("nook/1")
        };
        let task = store.create_task(init).unwrap();
        let change = IssueChange {
            has_new_text: true,
            ..IssueChange::default()
        };
        let number = sample_issue().number;
        store
            .record_issue_change(task.id, number, change.clone())
            .unwrap();
        let mut known_after = |issue: Option<Issue>| {
            let replanned = Replanned {
                issue,
                ..Replanned::without_file(&task)
            };
            let mut attempt = store.attempt().unwrap();
            let event = Event::Replanned(Box::new(replanned));
            attempt.add(vec![(task.id, event)]).unwrap();
            attempt.tasks()[&task.id].issue_change.clone()
        };

        assert_eq!(known_after(Some(sample_issue())), change);
        let other = Issue {
            number: sample_issue().number + 1,
            ..sample_issue()
        };
        assert_eq!(known_after(Some(other)), IssueChange::default());
        assert_eq!(known_after(None), IssueChange::default());
    }

    #[test]
    fn what_a_round_learned_about_the_issue_before_is_not_recorded_for_another_one() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let before = sample_issue();
        let now = Issue {
            number: before.number + 1,
            ..sample_issue()
        };
        let init = |_| TaskCreated {
            state: TaskState::Queued,
            issue: Some(before.clone()),
            ..created("nook/1")
        };
        let task = store.create_task(init).unwrap();
        // It would let the label of the new issue make a second task.
        let lost = IssueChange {
            lost_label: true,
            ..IssueChange::default()
        };
        for (issue, number, expected) in [
            (Some(now.clone()), before.number, IssueChange::default()),
            (None, before.number, IssueChange::default()),
            (Some(now.clone()), now.number, lost.clone()),
        ] {
            let replanned = Replanned {
                issue,
                ..Replanned::without_file(&task)
            };
            let mut attempt = store.attempt().unwrap();
            let event = Event::Replanned(Box::new(replanned));
            attempt.add(vec![(task.id, event)]).unwrap();
            attempt.record().unwrap();

            // The round has read the task before that.
            store
                .record_issue_change(task.id, number, lost.clone())
                .unwrap();
            assert_eq!(store.task(task.id).unwrap().issue_change, expected);
        }
    }

    /// A task from an issue that has not started. Its text is what `by_hand` wrote, or else that
    /// of the issue.
    fn asked(by_hand: Option<&str>) -> Vec<Event> {
        let issue = sample_issue();
        let created = TaskCreated {
            state: TaskState::Queued,
            prompt: Some(issue.text()),
            issue: Some(issue),
            ..created("nook/1")
        };
        let mut events = vec![Event::TaskCreated(created)];
        events.extend(by_hand.map(|text| {
            Event::PromptChanged(PromptChanged {
                prompt: Some(text.to_owned()),
            })
        }));
        events
    }

    /// What is known of the task after `events`, and after the file has given it the `prompt` and
    /// the `issue`.
    fn replanned(events: Vec<Event>, prompt: &str, issue: Issue) -> (Task, History) {
        let task = |events: &[Event]| {
            let recorded = recorded(events.to_vec());
            recorded.iter().fold(None, Task::after).unwrap()
        };
        let replanned = Replanned {
            prompt: Some(prompt.to_owned()),
            issue: Some(issue),
            title: Some("Another title".parse().unwrap()),
            ..Replanned::without_file(&task(&events))
        };
        let mut events = events;
        events.push(Event::Replanned(Box::new(replanned)));
        (task(&events), History::read(recorded(events)))
    }

    #[test]
    fn a_file_does_not_change_what_a_task_can_read() {
        let created = TaskCreated {
            reach: Some(sample_reach()),
            ..created("nook/1")
        };
        let (task, _) = replanned(vec![Event::TaskCreated(created)], "Other", sample_issue());
        assert_eq!(task.prompt.as_deref(), Some("Other"));
        assert_eq!(task.reach, Some(sample_reach()));
    }

    #[test]
    fn a_text_that_the_file_leaves_as_it_is_is_still_of_whom_it_was() {
        let issue = sample_issue();
        for (by_hand, by) in [
            (None, AskedBy::Issue),
            (Some("Mine".to_owned()), AskedBy::User),
            // Somebody wrote just what the issue says.
            (Some(issue.text()), AskedBy::User),
        ] {
            let text = by_hand.clone().unwrap_or_else(|| issue.text());
            let (task, history) = replanned(asked(by_hand.as_deref()), &text, issue.clone());
            assert_eq!(task.has_own_prompt, by_hand.is_some());
            assert_eq!(history.asked.len(), 1);
            assert_eq!((&history.asked[0].text, history.asked[0].by), (&text, by));
            assert_eq!(history.undelivered.prompts(), [text]);
        }
    }

    #[test]
    fn another_text_of_the_file_takes_the_place_of_every_one_before() {
        let other = Issue {
            number: sample_issue().number + 1,
            title: "Other".to_owned(),
            ..sample_issue()
        };
        let with_more = format!("{}\n\nAnd more", other.text());
        for by_hand in [None, Some("Mine")] {
            for (text, by) in [
                (other.text(), AskedBy::Issue),
                (with_more.clone(), AskedBy::User),
            ] {
                let (task, history) = replanned(asked(by_hand), &text, other.clone());
                assert!(!task.has_own_prompt);
                assert_eq!(history.asked.len(), 1);
                let AskedPart {
                    text: asked,
                    by: who,
                    run,
                } = &history.asked[0];
                assert_eq!((asked, *who, *run), (&text, by, Some(1)));
                assert_eq!(history.first_prompt(), Some(text.as_str()));
                assert_eq!(history.last_asked(), Some(text.as_str()));
                assert_eq!(history.prompt().as_ref(), Some(&text));
                assert_eq!(history.undelivered.prompts(), [text]);
            }
        }
    }

    #[test]
    fn who_wrote_a_text_before_the_file_said_another_one_is_told_and_changes_nothing() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let init = |_| TaskCreated {
            state: TaskState::Queued,
            prompt: Some("Old".to_owned()),
            ..created("nook/1")
        };
        let task = store.create_task(init).unwrap();
        let replanned = Replanned {
            prompt: Some("Of the file".to_owned()),
            ..Replanned::without_file(&task)
        };
        let mut attempt = store.attempt().unwrap();
        let event = Event::Replanned(Box::new(replanned));
        attempt.add(vec![(task.id, event)]).unwrap();
        attempt.record().unwrap();

        let mine = |seen: &str| NewPrompt {
            text: "Mine".to_owned(),
            expects: Some(Expected::Unstarted(Some(seen.to_owned()))),
        };
        let refused = store.edit_prompt(task.id, &mine("Old")).unwrap_err();
        assert!(
            refused.to_string().contains("was changed meanwhile"),
            "{refused}"
        );
        let now = store.task(task.id).unwrap();
        assert_eq!(now.prompt.as_deref(), Some("Of the file"));
        let changed = store.edit_prompt(task.id, &mine("Of the file")).unwrap();
        assert_eq!(changed.prompt.as_deref(), Some("Mine"));
    }
}
