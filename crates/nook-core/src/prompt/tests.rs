use std::time::UNIX_EPOCH;

use super::{Expected, LONGEST_TEXT, NewPrompt, PromptEdit, ensure_fits, fits_in};
use crate::event::{Event, StateChanged};
use crate::limit_wait::samples::{begins_again, waits_for_limit};
use crate::next_start::event::samples::sample_start_failed;
use crate::pull_request::closing::samples::closed_and_again;
use crate::queue::{Priority, Reschedule};
use crate::requests::{AskedBy, AskedPart, Requests};
use crate::retry::auto::samples::will_be_retried;
use crate::store::EventStore;
use crate::store::fixture::{Fixture, created, recorded};
use crate::task::samples::task;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

fn new(text: &str, expects: Option<Expected>) -> NewPrompt {
    NewPrompt {
        text: text.to_owned(),
        expects,
    }
}

/// A queued task that is asked `prompt`.
fn queued(prompt: Option<&str>) -> Task {
    Task {
        prompt: prompt.map(str::to_owned),
        ..task(TaskState::Queued)
    }
}

/// A task that ended in an error and runs again because of `trigger`.
fn again(trigger: Trigger) -> Task {
    again_and_then(trigger, &[])
}

/// The same task after the `steps` that follow.
fn again_and_then(trigger: Trigger, steps: &[(TaskState, Trigger)]) -> Task {
    let first = [
        (TaskState::Preparing, Trigger::PreparationFailed),
        (TaskState::Error, trigger),
    ];
    let steps = first.iter().chain(steps).map(|&(from, trigger)| {
        Event::StateChanged(StateChanged::new(from, trigger, "test".to_owned()).unwrap())
    });
    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    events.extend(steps);
    let events = recorded(events);
    events.iter().fold(None, Task::after).unwrap()
}

#[test]
fn only_the_last_run_decides_whether_a_task_that_waits_is_an_automatic_retry() {
    let queued = Trigger::AutoRetryAtLimit;
    let waits = again_and_then(queued, &[(TaskState::Queued, Trigger::DependencyOpen)]);
    assert_eq!(waits.state, TaskState::Waiting);
    assert_eq!(waits.prompt_edit(), Some(PromptEdit::Add));

    let then_by_hand = [
        (TaskState::Preparing, Trigger::PreparationFailed),
        (TaskState::Error, Trigger::RetryAtLimit),
    ];
    let by_hand = again_and_then(Trigger::AutoRetry, &then_by_hand);
    assert_eq!(by_hand.state, TaskState::Queued);
    assert_eq!(by_hand.prompt_edit(), None);
}

#[test]
fn a_text_changes_a_task_that_has_not_started_and_adds_to_an_automatic_retry() {
    let runs_again = |state| Task {
        runs: 2,
        ..task(state)
    };
    let talks = Task {
        interactive: true,
        ..queued(None)
    };
    let waiting = Task {
        state: TaskState::Waiting,
        ..queued(Some("a"))
    };
    for (what, task, edit) in vec![
        ("queued", queued(Some("a")), Some(PromptEdit::Change)),
        ("waiting", waiting, Some(PromptEdit::Change)),
        ("a conversation", talks, Some(PromptEdit::Change)),
        ("the gates alone", queued(None), None),
        ("planned", will_be_retried(), Some(PromptEdit::Add)),
        (
            "waits for a slot",
            again(Trigger::AutoRetryAtLimit),
            Some(PromptEdit::Add),
        ),
        ("runs by itself", again(Trigger::AutoRetry), None),
        ("asked for", again(Trigger::RetryAtLimit), None),
        ("runs", runs_again(TaskState::Running), None),
        ("failed for good", task(TaskState::Failed), None),
        ("passed", task(TaskState::Passed), None),
    ] {
        assert_eq!(task.prompt_edit(), edit, "{what}");
    }
}

#[test]
fn the_answer_says_which_of_the_two_it_was() {
    use crate::status::TaskReport;

    let took = |task: Task| TaskReport::from(task).took_text();
    assert_eq!(took(queued(Some("a"))), PromptEdit::Change);
    assert_eq!(took(task(TaskState::Waiting)), PromptEdit::Change);
    // The run waits for a slot, or is still to come.
    assert_eq!(took(again(Trigger::AutoRetryAtLimit)), PromptEdit::Add);
    let resumed = begins_again(Trigger::ConditionMetAtLimit);
    assert_eq!(took(resumed), PromptEdit::Add);
    assert_eq!(took(will_be_retried()), PromptEdit::Add);
    assert_eq!(took(waits_for_limit(UNIX_EPOCH)), PromptEdit::Add);
}

#[test]
fn a_text_adds_to_a_resume_after_a_limit_until_that_starts() {
    let add = Some(PromptEdit::Add);
    assert_eq!(waits_for_limit(UNIX_EPOCH).prompt_edit(), add);
    let queued = begins_again(Trigger::ConditionMetAtLimit);
    assert_eq!(queued.prompt_edit(), add);
    assert!(queued.resumes_after_limit());
    let started = begins_again(Trigger::ConditionMet);
    assert_eq!(started.prompt_edit(), None);
    assert!(!started.resumes_after_limit());
    assert!(!will_be_retried().resumes_after_limit());
}

#[test]
fn a_report_says_why_nook_starts_the_task_by_itself() {
    use crate::next_start::StartReason::{AutoRetry, LimitOver};
    use crate::status::TaskReport;

    let failed_start = Task {
        start_failed: Some(sample_start_failed()),
        ..waits_for_limit(UNIX_EPOCH)
    };
    for (task, by) in [
        (will_be_retried(), Some(AutoRetry)),
        (waits_for_limit(UNIX_EPOCH), Some(LimitOver)),
        // It is tried again.
        (failed_start, Some(sample_start_failed().why)),
        (again(Trigger::AutoRetryAtLimit), Some(AutoRetry)),
        (begins_again(Trigger::ConditionMetAtLimit), Some(LimitOver)),
        (again(Trigger::RetryAtLimit), None),
        (task(TaskState::Failed), None),
    ] {
        let state = task.state;
        assert_eq!(TaskReport::from(task).started_by_nook(), by, "{state}");
    }
}

#[test]
fn a_text_for_a_run_that_a_comment_asked_for_is_refused_with_that_reason() {
    let refused = closed_and_again().take_prompt(&new("b", None)).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "task 1 has run before and is queued for a run that a comment on its pull request asked \
         for, so nothing was changed"
    );
}

#[test]
fn a_text_that_comes_too_late_is_refused_with_what_to_do() {
    let unstarted = || Some(Expected::Unstarted(Some("a".to_owned())));
    for (task, expects, why) in vec![
        (
            task(TaskState::Preparing),
            unstarted(),
            "task 1 has started already and is preparing, so nothing was changed",
        ),
        (
            again(Trigger::RetryAtLimit),
            None,
            "task 1 has run before and is queued for a run that you asked for, so nothing was \
             changed",
        ),
        (
            queued(None),
            None,
            "task 1 runs only the gates, so no agent gets a text",
        ),
        (
            task(TaskState::Merged),
            None,
            "task 1 is merged, so nothing was changed",
        ),
        (
            task(TaskState::Dropped),
            None,
            "task 1 is dropped, and Nook does not start it by itself; `nook task resume \
             --or-retry 1 PROMPT` starts its agent with your text",
        ),
        // It started and failed while the person wrote.
        (
            will_be_retried(),
            unstarted(),
            "task 1 is failed and waits for an automatic retry now, so nothing was changed; look \
             at it again",
        ),
        (
            waits_for_limit(UNIX_EPOCH),
            unstarted(),
            "task 1 is error and waits for a resume by Nook now, so nothing was changed; look at \
             it again",
        ),
        (
            begins_again(Trigger::ConditionMetAtLimit),
            unstarted(),
            "task 1 is queued and waits for a resume by Nook now, so nothing was changed; look at \
             it again",
        ),
        (
            queued(Some("a")),
            Some(Expected::AutoRetry),
            "task 1 is queued and has not started, so nothing was changed; look at it again",
        ),
        (
            queued(Some("b")),
            unstarted(),
            "what task 1 is asked was changed meanwhile, so nothing was changed now; look at it \
             again",
        ),
    ] {
        let refused = task.take_prompt(&new("new", expects)).unwrap_err();
        assert_eq!(refused.to_string(), why);
    }
}

#[test]
fn an_empty_text_is_refused_unless_the_user_talks_to_the_agent() {
    let prompt_of = |event| match event {
        Some(Event::PromptChanged(changed)) => Some(changed.prompt),
        Some(event) => panic!("{event:?}"),
        None => None,
    };
    for empty in ["", " \n"] {
        for task in [queued(Some("a")), will_be_retried()] {
            let refused = task.take_prompt(&new(empty, None)).unwrap_err();
            assert_eq!(refused.to_string(), "the prompt is empty");
        }
        let talks = |prompt| Task {
            interactive: true,
            ..queued(prompt)
        };
        let without = talks(Some("a")).take_prompt(&new(empty, None)).unwrap();
        assert_eq!(prompt_of(without), Some(None));
        // It had none before.
        let same = talks(None).take_prompt(&new(empty, None)).unwrap();
        assert_eq!(prompt_of(same), None);
    }
    let same = queued(Some("a")).take_prompt(&new("a", None)).unwrap();
    assert_eq!(same, None);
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
fn each_argument_with_the_prompt_has_to_be_short_enough_for_linux() {
    let args = |args: &[&str]| args.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
    let most = "x".repeat(128 * 1024 - 1);
    assert!(fits_in(&args(&["--", "{prompt}"]), &most));
    assert!(!fits_in(&args(&["{prompt}", "--"]), &format!("{most}x")));
    assert!(!fits_in(&args(&["{prompt}", "Do: {prompt}"]), &most));
    // Another place that has it twice needs the room twice.
    assert!(!fits_in(
        &args(&["{prompt}{prompt}"]),
        &most[most.len() / 2..]
    ));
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
    let mut history = crate::task::history::History::default();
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
    crate::task::history::History::read(recorded(all)).asked
}

#[test]
fn a_daemon_that_ends_before_the_agent_of_a_retry_got_the_text_leaves_it_for_the_next_run() {
    use crate::event::{PromptAdded, Retry};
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
    let history = crate::task::history::History::read(events);
    assert_eq!(history.undelivered.prompts(), ["a", "b"]);
    let expected = [
        part("a", AskedBy::User, Some(1)),
        part("b", AskedBy::User, Some(2)),
    ];
    assert_eq!(history.asked, expected);
}

#[test]
fn an_agent_starts_anew_only_if_the_user_said_so_and_does_not_talk_to_it() {
    use crate::event::Retry;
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
        crate::task::history::History::read(events).prompt_if_gone()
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
    use crate::event::{AgentPrompted, AgentStarted, Retry};
    use crate::task::history::History;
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
    use crate::event::{AgentPrompted, AgentStarted, ConversationLeft, ProcessGroupStarted, Retry};
    use crate::task::history::History;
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
            beside: None,
            leader_started: None,
            beside_started: None,
            mark: None,
            beside_mark: None,
        })
    };
    let runs = || Event::AgentStarted(AgentStarted { pgid: 7 });
    let ready = || Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded));
    let fails = || Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed));
    let added = Event::PromptAdded(crate::event::PromptAdded {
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
    use crate::event::{PromptAdded, Retry};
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
