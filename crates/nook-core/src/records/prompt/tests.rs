use nook_protocol::event::{Event, StateChanged};
use nook_protocol::requests::{AskedBy, AskedPart, Requests};

use super::{Expected, LONGEST_TEXT, NewPrompt, ensure_fits};
use crate::records::queue::{Priority, Reschedule};
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created, recorded};
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;

fn new(text: &str, expects: Option<Expected>) -> NewPrompt {
    NewPrompt {
        text: text.to_owned(),
        expects,
    }
}

#[test]
fn a_text_fits_only_with_what_was_asked_before() {
    let full = "é".repeat(LONGEST_TEXT / 2);
    ensure_fits([], &full).unwrap();
    ensure_fits([&full[2..]], "é").unwrap();
    let alone = ensure_fits([], &format!("{full}a")).unwrap_err();
    assert_eq!(
        alone.to_string(),
        "the text is too long: it has 121 KiB, and an agent can get 120 KiB; put it in a file of \
         the repository and name that"
    );
    let with_others = ensure_fits(["a", &full], "b").unwrap_err();
    assert_eq!(
        with_others.to_string(),
        "the text is too long: it has 1 KiB, and what you asked for before has 121 KiB, and an \
         agent can get 120 KiB; put it in a file of the repository and name that"
    );
}

#[test]
fn many_texts_leave_room_for_their_headings() {
    // Without that, any number of short ones would fit.
    let last = |count: usize| {
        let texts = vec!["a"; count];
        [0, 1].map(|more| {
            let new = "b".repeat(LONGEST_TEXT - count - (count - 16) * 48 + more);
            ensure_fits(texts.iter().copied(), &new).is_ok()
        })
    };
    assert_eq!([16, 17, 1000].map(last), [[true, false]; 3]);
    let two = Requests::of(&[1, 2].map(|run| part("a", AskedBy::User, Some(run))));
    let headings = two.parts().into_iter();
    let longest = headings.map(|(heading, _)| format!("\n## {heading}\n\n\n").len());
    assert!((40..=48).contains(&longest.max().unwrap()));
}

#[test]
fn a_text_for_another_run_has_to_fit_with_everything_that_was_asked() {
    let half = |of: &str| of.repeat(LONGEST_TEXT / 2);
    let mut history = crate::records::task::history::History::default();
    history.asked = vec![
        part(&half("a"), AskedBy::User, Some(1)),
        part(&half("b"), AskedBy::User, Some(2)),
    ];
    // Every agent got the others. A later one in a new conversation gets them once more.
    let refused = history.ensure_fits("c").unwrap_err();
    assert!(refused.to_string().contains("too long"), "{refused}");
    // The first or the last again adds nothing.
    history.ensure_fits(&half("a")).unwrap();
    history.ensure_fits(&half("b")).unwrap();
}

fn part(text: &str, by: AskedBy, run: Option<u32>) -> AskedPart {
    AskedPart {
        text: text.to_owned(),
        by,
        run,
    }
}

/// Two queued tasks. The second is asked "a\nb".
fn store_with_two(fixture: &Fixture) -> (EventStore, TaskId) {
    let mut store = fixture.open();
    let queued = |branch: &str, prompt: &str| {
        let mut new = created(branch);
        (new.state, new.prompt) = (TaskState::Queued, Some(prompt.to_owned()));
        new
    };
    store.create_task(|_| queued("nook/1", "first")).unwrap();
    let second = store.create_task(|_| queued("nook/2", "a\nb")).unwrap().id;
    (store, second)
}

#[test]
fn a_changed_task_keeps_its_place_and_what_it_was_asked_stays_in_the_events() {
    let fixture = Fixture::new();
    let (mut store, id) = store_with_two(&fixture);
    let before = store.task(id).unwrap();
    let text = "名前を変える\n\n- 二行目";

    let changed = store.edit_prompt(id, &new(text, None)).unwrap();

    assert_eq!(changed, store.task(id).unwrap());
    let expected = Task {
        prompt: Some(text.to_owned()),
        has_own_prompt: true,
        ..before
    };
    assert_eq!(changed, expected);
    assert_eq!(changed.title(), "名前を変える");
    let history = store.history(id).unwrap();
    assert_eq!(history.asked, [part(text, AskedBy::User, Some(1))]);
    assert_eq!(history.prompt().as_deref(), Some(text));
    assert_eq!(history.undelivered.prompts(), [text]);
    let events = store.events(id).unwrap();
    assert!(
        matches!(&events[0].event, Event::TaskCreated(it) if it.prompt.as_deref() == Some("a\nb"))
    );

    // The same text again is no change.
    store.edit_prompt(id, &new(text, None)).unwrap();
    assert_eq!(store.events(id).unwrap().len(), events.len());
    let long = "x".repeat(LONGEST_TEXT + 1);
    let refused = store.edit_prompt(id, &new(&long, None)).unwrap_err();
    assert!(refused.to_string().contains("too long"), "{refused}");
    assert_eq!(store.events(id).unwrap().len(), events.len());

    // It waits for the first one then, and still has the text.
    let after = Reschedule {
        after: vec![TaskId::new(1).unwrap()],
        priority: Some(Priority::Low),
        ..Reschedule::default()
    };
    assert_eq!(
        store.reschedule(id, &after).unwrap().prompt.as_deref(),
        Some(text)
    );
}

#[test]
fn a_text_after_the_start_changes_nothing() {
    let fixture = Fixture::new();
    let (mut store, id) = store_with_two(&fixture);
    let started = StateChanged::new(TaskState::Queued, Trigger::SlotFreed, "test".to_owned());
    store.change_state(id, started.unwrap()).unwrap();
    let events = store.events(id).unwrap();
    let seen = Some(Expected::Unstarted(Some("a\nb".to_owned())));

    let refused = store.edit_prompt(id, &new("late", seen)).unwrap_err();

    assert!(
        refused.to_string().contains("has started already"),
        "{refused}"
    );
    assert_eq!(store.events(id).unwrap(), events);
}

/// What the task was asked after `events`, which follow a first run that failed.
fn asked_after(events: Vec<Event>) -> Vec<AskedPart> {
    let mut first = created("nook/1");
    first.prompt = Some("a".to_owned());
    let failed = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationFailed,
        "test".to_owned(),
    );
    let mut all = vec![
        Event::TaskCreated(first),
        Event::StateChanged(failed.unwrap()),
    ];
    all.extend(events);
    crate::records::task::history::History::read(recorded(all)).asked
}

#[test]
fn a_daemon_that_ends_before_the_agent_of_a_retry_got_the_text_leaves_it_for_the_next_run() {
    use nook_protocol::event::{PromptAdded, Retry};
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let retry = step(TaskState::Error, Trigger::AutoRetry).with_retry(Retry {
        prompt: None,
        agent: "fake".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });
    let mut first = created("nook/1");
    first.prompt = Some("a".to_owned());
    let events = recorded(vec![
        Event::TaskCreated(first),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed)),
        Event::PromptAdded(PromptAdded {
            prompt: "b".to_owned(),
        }),
        Event::StateChanged(retry),
        Event::StateChanged(step(TaskState::Preparing, Trigger::DaemonCrashed)),
    ]);
    let history = crate::records::task::history::History::read(events);
    assert_eq!(history.undelivered.prompts(), ["a", "b"]);
    let expected = [
        part("a", AskedBy::User, Some(1)),
        part("b", AskedBy::User, Some(2)),
    ];
    assert_eq!(history.asked, expected);
}

#[test]
fn an_agent_starts_anew_only_if_the_user_said_so_and_does_not_talk_to_it() {
    use nook_protocol::event::Retry;
    let if_gone = |or_anew, interactive, prompt: Option<&str>| {
        let mut first = created("nook/1");
        (first.prompt, first.agent) = (Some("a".to_owned()), Some("fake".to_owned()));
        let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        let resume = step(TaskState::Error, Trigger::Resume).with_retry(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "fake".to_owned(),
            interactive,
            fix: Vec::new(),
        });
        let events = recorded(vec![
            Event::TaskCreated(first),
            Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed)),
            Event::StateChanged(resume.resuming(true, or_anew)),
        ]);
        crate::records::task::history::History::read(events).prompt_if_gone()
    };
    assert_eq!(if_gone(true, false, None).as_deref(), Some("a"));
    let told = if_gone(true, false, Some("b")).unwrap();
    assert!(
        told.contains("\n\na\n") && told.ends_with("\n\nb"),
        "{told}"
    );
    assert_eq!(if_gone(false, false, Some("b")), None);
    assert_eq!(if_gone(true, true, Some("b")), None);
}

#[test]
fn a_new_conversation_instead_of_one_that_is_gone_has_everything_that_was_asked() {
    use crate::records::task::history::History;
    use nook_protocol::event::{AgentPrompted, AgentStarted, Retry};
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let again = |trigger, prompt: Option<&str>| {
        step(TaskState::Error, trigger).with_retry(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        })
    };
    let stops = || Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed));
    // The task was asked "a" and then "b". The last run gets `prompt`, and ends if `is_over`.
    let history = |trigger, prompt, is_over| {
        let mut first = created("nook/1");
        (first.prompt, first.agent) = (Some("a".to_owned()), Some("fake".to_owned()));
        let last = again(trigger, prompt).resuming(trigger == Trigger::Resume, true);
        let mut events = vec![
            Event::TaskCreated(first),
            stops(),
            Event::StateChanged(again(Trigger::Retry, Some("b"))),
            stops(),
            Event::StateChanged(last),
        ];
        if is_over {
            let ready = step(TaskState::Preparing, Trigger::PreparationSucceeded);
            events.extend([
                Event::StateChanged(ready),
                Event::AgentPrompted(AgentPrompted {
                    agent: "fake".to_owned(),
                    prompt: "a text".to_owned(),
                    anew_because: None,
                }),
                Event::AgentStarted(AgentStarted { pgid: 7 }),
                Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed)),
            ]);
        }
        History::read(recorded(events))
    };

    // Gone only when the agent starts, and nothing new was asked.
    let told = history(Trigger::Resume, None, false).prompt_if_gone();
    let told = told.unwrap();
    assert!(
        told.contains("\n\na\n") && told.ends_with("\n\nb"),
        "{told}"
    );
    // Gone before, and the user asks for the first text again.
    let told = history(Trigger::Retry, Some("a"), false).prompt().unwrap();
    assert!(
        told.contains("\n\nb\n") && told.ends_with("\n\na"),
        "{told}"
    );

    let left = |prompt| {
        let history = history(Trigger::Retry, prompt, true);
        history.undelivered.prompts().to_vec()
    };
    assert_eq!(left(Some("a")), [""; 0]);
    // An agent on a terminal can start without a text.
    assert_eq!(left(None), ["a", "b"]);
}

/// Whether the text came with the resume, or was added for an automatic retry.
#[test]
fn a_text_for_a_lost_conversation_is_asked_once_and_is_for_the_next_agent_of_the_run() {
    use crate::records::task::history::History;
    use nook_protocol::event::{
        AgentPrompted, AgentStarted, ConversationLeft, ProcessGroupStarted, Retry,
    };
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let begin = |trigger, prompt: Option<&str>| {
        step(TaskState::Error, trigger).with_retry(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        })
    };
    let prompted = || {
        Event::AgentPrompted(AgentPrompted {
            agent: "fake".to_owned(),
            prompt: "a text".to_owned(),
            anew_because: None,
        })
    };
    let group = || {
        Event::ProcessGroupStarted(ProcessGroupStarted {
            pgid: 7,
            boot_id: "b007".to_owned(),
            leader_started: None,
            mark: None,
        })
    };
    let runs = || Event::AgentStarted(AgentStarted { pgid: 7 });
    let ready = || Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded));
    let fails = || Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed));
    let added = Event::PromptAdded(nook_protocol::event::PromptAdded {
        prompt: "b".to_owned(),
    });
    let resumed = begin(Trigger::Resume, Some("b")).resuming(true, true);
    let mut retried = begin(Trigger::AutoRetry, None).resuming(true, false);
    retried.auto_retry = true;
    let asked = [
        part("a", AskedBy::User, Some(1)),
        part("b", AskedBy::User, Some(2)),
    ];
    for starts in [
        vec![Event::StateChanged(resumed)],
        vec![added, Event::StateChanged(retried)],
    ] {
        for (next, left) in [
            (vec![], vec!["b"]),
            (vec![prompted()], vec!["b"]),
            (vec![prompted(), group()], vec!["b"]),
            (vec![prompted(), group(), runs()], vec![]),
        ] {
            let mut first = created("nook/1");
            (first.prompt, first.agent) = (Some("a".to_owned()), Some("fake".to_owned()));
            let gone = Event::ConversationLeft(ConversationLeft {
                reason: "it is gone".to_owned(),
            });
            let ran = vec![
                Event::TaskCreated(first),
                ready(),
                prompted(),
                group(),
                runs(),
            ];
            let lost = vec![ready(), prompted(), group(), runs(), gone];
            let mut events = [ran, vec![fails()], starts.clone(), lost, next].concat();
            events.push(fails());
            let history = History::read(recorded(events.clone()));
            assert_eq!(history.undelivered.prompts(), left);
            assert_eq!(history.asked, asked);

            // The next run has what is left, and that is no new part.
            let again = begin(Trigger::Resume, left.first().copied()).resuming(true, true);
            events.extend([
                Event::StateChanged(again),
                ready(),
                prompted(),
                group(),
                runs(),
                fails(),
            ]);
            let history = History::read(recorded(events));
            assert_eq!(history.undelivered.prompts(), [""; 0]);
            assert_eq!(history.asked, asked);
        }
    }
}

#[test]
fn each_part_names_the_run_that_it_was_written_for() {
    use nook_protocol::event::{PromptAdded, Retry};
    let add = |text: &str| {
        Event::PromptAdded(PromptAdded {
            prompt: text.to_owned(),
        })
    };
    let begin = |trigger, prompt: Option<&str>| {
        let change = StateChanged::new(TaskState::Error, trigger, "test".to_owned()).unwrap();
        Event::StateChanged(change.with_retry(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        }))
    };
    let user = |text, run| part(text, AskedBy::User, run);
    let first = || user("a", Some(1));

    assert_eq!(asked_after(vec![add("b")]), [first(), user("b", None)]);
    let waits = vec![add("b"), begin(Trigger::AutoRetryAtLimit, None), add("c")];
    let expected = [first(), user("b", Some(2)), user("c", Some(2))];
    assert_eq!(asked_after(waits), expected);
    let by_hand = vec![add("b"), begin(Trigger::Retry, Some("c"))];
    assert_eq!(asked_after(by_hand), expected);
    // The default of a retry is what no agent got, and it is one part.
    let default = vec![add("b"), begin(Trigger::Retry, Some("b"))];
    assert_eq!(asked_after(default), [first(), user("b", Some(2))]);
    // With the first prompt again, the agent is told only that, so the text is still to come.
    let first_again = vec![add("b"), begin(Trigger::Retry, Some("a"))];
    assert_eq!(asked_after(first_again), [first(), user("b", None)]);
    // A conversation has the last prompt of a run again, which is no new part.
    let talks = vec![add("b"), begin(Trigger::Talk, Some("a"))];
    assert_eq!(asked_after(talks), [first(), user("b", Some(2))]);

    assert_eq!(user("b", Some(2)).origin(), "the user, for run 2");
    assert_eq!(
        part("b", AskedBy::Issue, None).origin(),
        "the issue, for the next run"
    );
}
