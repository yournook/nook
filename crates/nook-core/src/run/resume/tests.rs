use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use nook_agent::Kind;
use nook_protocol::event::{AccountUsed, AgentPrompted, AgentStarted, Event, Retry, StateChanged};
use nook_test_support::TempHome;

use super::{check, check_state, is_gone, opening, refuse};
use crate::records::config::Agent;
use crate::records::config::event::samples::sample_config;
use crate::records::conversation;
use crate::records::prompt::LONGEST_TEXT;
use crate::records::pull_request::event::samples::{sample_pull_request, sample_status};
use crate::records::status::describe;
use crate::records::store::fixture::{Fixture, created, recorded};
use crate::records::task::conversations::{Conversation, without_question};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};
use crate::records::transition::Trigger;
use crate::run::account::Accounts;
use crate::run::resume::in_the_way::stopped_by_account;
use crate::system::environment::Environment;
use crate::system::paths::NookDir;
use crate::system::spawn;

const SAID: &str = "{\"type\":\"summary\"}\n{\"type\":\"user\"}\n";

fn agent(kind: Option<&str>) -> Agent {
    Agent {
        kind: kind.map(|kind| kind.parse::<Kind>().unwrap()),
        ..sample_config().agents.remove(0)
    }
}

fn conversation(record: Option<&Path>) -> Conversation {
    Conversation {
        agent: "plain".to_owned(),
        kind: agent(Some("claude-code")).kind,
        session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
        transcript: record.map(Path::to_owned),
        account: None,
    }
}

#[test]
fn a_conversation_goes_on_only_if_its_record_has_something_that_was_said() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    let checked = || {
        let agent = agent(Some("claude-code"));
        check(Some(&conversation(Some(&record))), &agent, false)
    };
    let gone = format!(
        "the record of its last conversation is gone: {}",
        record.display()
    );

    let missing = checked().unwrap_err();
    assert!(missing.starts_with(&format!("{gone}: ")), "{missing}");
    for (text, expected) in [
        (SAID, Ok(())),
        ("{\"type\":\"summary\"}\n", Err(gone.clone())),
        ("", Err(gone.clone())),
    ] {
        fs::write(&record, text).unwrap();
        assert_eq!(checked(), expected, "{text}");
    }
    // The first message can be long.
    let long = format!(
        "{{\"type\":\"user\",\"text\":\"{}\"}}\n",
        "x".repeat(1 << 21)
    );
    fs::write(&record, long).unwrap();
    assert_eq!(checked(), Ok(()));

    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    assert_eq!(checked(), Err(gone.clone()));
    fs::remove_dir(&record).unwrap();
    let made = spawn::output(Command::new("mkfifo").arg(&record)).unwrap();
    assert!(made.status.success());
    assert_eq!(checked(), Err(gone));
}

#[tokio::test]
async fn a_record_that_cannot_be_read_now_is_not_gone() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    let agent = agent(Some("claude-code"));
    // A link to itself is an error for everyone, also for root.
    symlink(&record, &record).unwrap();
    let known = conversation(Some(&record));
    let error = check(Some(&known), &agent, false).unwrap_err();
    let says = "the record of its last conversation cannot be read: ";
    assert!(error.starts_with(says), "{error}");
    let accounts = accounts(&home);
    let here = Environment::default();
    let is_gone = async |it: &Conversation| is_gone(it, &agent, &accounts, &here, false).await;
    assert_eq!(is_gone(&known).await, None);

    fs::remove_file(&record).unwrap();
    let gone = is_gone(&known).await.unwrap();
    assert!(gone.contains("conversation is gone: "), "{gone}");
    fs::write(&record, SAID).unwrap();
    assert_eq!(is_gone(&known).await, None);
    let below = conversation(Some(&record.join("below")));
    let gone = is_gone(&below).await.unwrap();
    assert!(gone.contains("conversation is gone: "), "{gone}");
}

fn accounts(home: &TempHome) -> Accounts {
    Accounts::new(NookDir::new(home.nook_dir()), Environment::default())
}

#[tokio::test]
async fn a_conversation_that_its_account_does_not_let_go_on_is_gone_for_that_reason() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    let agent = agent(Some("claude-code"));
    let known = Conversation {
        account: Some(AccountUsed {
            id: "0000000a".to_owned().try_into().unwrap(),
            name: "work".parse().unwrap(),
        }),
        ..conversation(Some(&record))
    };
    let accounts = accounts(&home);
    let here = Environment::default();
    let is_gone = async || is_gone(&known, &agent, &accounts, &here, false).await;

    // Also if the record is gone with it.
    let why = "its last conversation began in the account \"work\", which was removed; retry \
               the task in a new conversation?";
    assert_eq!(is_gone().await.as_deref(), Some(why));

    fs::write(&record, SAID).unwrap();
    let file = NookDir::new(home.nook_dir()).accounts_file();
    fs::create_dir_all(home.nook_dir()).unwrap();
    // Nobody knows now whether it is there, so the start of the agent says why.
    fs::write(&file, "account = 7").unwrap();
    assert_eq!(is_gone().await, None);
    let there = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
    fs::write(&file, there).unwrap();
    assert_eq!(is_gone().await, None);

    // The variable can have come while the task waited.
    let decided = Environment::from_iter([("ANTHROPIC_API_KEY", "key")]);
    let why = "it needs the account \"work\", but ANTHROPIC_API_KEY in its environment decides \
               about the login; the conversation is still there: remove the variable and \
               resume the task again, or retry it in a new conversation";
    for talks in [false, true] {
        let gone = super::is_gone(&known, &agent, &accounts, &decided, talks).await;
        assert_eq!(gone.as_deref(), Some(why), "{talks}");
        // The same for an agent that waited in vain for its account.
        let stopped = stopped_by_account(&known, &agent, &accounts, &decided, talks).await;
        assert_eq!(stopped, gone, "{talks}");
    }
    let reason = "it needs the account \"work\", but ANTHROPIC_API_KEY in its environment decides \
                  about the login; the conversation is still there";
    assert_eq!(without_question(why), reason);
    // To remove the variable would help nobody then.
    fs::remove_file(&record).unwrap();
    let gone = super::is_gone(&known, &agent, &accounts, &decided, false).await;
    let why = gone.as_deref().unwrap();
    assert!(why.starts_with("the record of its last conversation is gone: "));
    let reason = without_question(why);
    let asks = format!("{reason}; retry the task in a new conversation?");
    assert_eq!(asks, why);
    let stopped = stopped_by_account(&known, &agent, &accounts, &decided, false).await;
    assert_eq!(stopped, gone);
    assert_eq!(
        stopped_by_account(&known, &agent, &accounts, &here, false).await,
        None
    );
}

#[test]
fn the_user_of_an_interactive_task_can_say_it_on_the_terminal() {
    let mut change =
        StateChanged::new(TaskState::Failed, Trigger::Resume, "test".to_owned()).unwrap();
    let task = Fixture::new().open().create_task(|_| created("nook/1"));
    let (task, logs) = (task.unwrap(), TempHome::new());
    for (interactive, prompt, is_told) in [
        (true, None, false),
        (true, Some("a"), true),
        (false, None, true),
    ] {
        change.retry = Some(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "plain".to_owned(),
            interactive,
            fix: Vec::new(),
        });
        let events = vec![
            Event::TaskCreated(created("nook/1")),
            Event::StateChanged(change.clone()),
        ];
        let told = opening(&task, logs.path(), &recorded(events));
        assert_eq!(told.is_some(), is_told, "{interactive}, {prompt:?}");
    }
}

/// What the agent is told in a run that starts with `trigger` and `prompt`, after the user
/// wrote each of `lost` for a resume whose conversation was gone, or nothing if it is empty.
/// The task began with "First".
fn told(lost: &[&str], trigger: Trigger, prompt: Option<&str>) -> String {
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let begin = |trigger, prompt: Option<&str>| {
        let mut change = step(TaskState::Failed, trigger);
        change.retry = Some(Retry {
            prompt: prompt.map(str::to_owned),
            agent: "plain".to_owned(),
            interactive: trigger == Trigger::Talk,
            fix: Vec::new(),
        });
        Event::StateChanged(change)
    };
    let mut first = created("nook/1");
    first.prompt = Some("First".to_owned());
    let mut events = vec![
        Event::TaskCreated(first),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
        Event::AgentPrompted(AgentPrompted {
            agent: "plain".to_owned(),
            prompt: "First".to_owned(),
            anew_because: None,
        }),
        Event::AgentStarted(AgentStarted { pgid: 7 }),
        Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed)),
    ];
    for prompt in lost {
        events.push(begin(
            Trigger::Resume,
            Some(*prompt).filter(|it| !it.is_empty()),
        ));
        let gone = step(TaskState::Preparing, Trigger::ConversationGone);
        events.push(Event::StateChanged(gone));
    }
    events.push(begin(trigger, prompt));
    let task = Fixture::new().open().create_task(|_| created("nook/1"));
    let (task, logs) = (task.unwrap(), TempHome::new());
    let opening = match trigger {
        Trigger::Talk => conversation::opening,
        _ => opening,
    };
    opening(&task, logs.path(), &recorded(events)).unwrap()
}

#[test]
fn the_next_agent_gets_everything_that_the_user_wrote_and_no_agent_got() {
    let since = "\n## What the user asked for since you stopped\n\n";
    let now = "\n## What the user asks for now\n\n";
    let resumed = |lost: &[&str], prompt| told(lost, Trigger::Resume, prompt);
    let two = format!("{since}a\n{now}b");
    for (lost, prompt) in [(&["a"][..], "b"), (&["a", "b"], "b")] {
        let text = resumed(lost, Some(prompt));
        assert!(text.ends_with(&two), "{text}");
        assert_eq!(text.matches(since).count(), 1, "{text}");
    }
    let one = resumed(&["a"], Some("a"));
    assert!(one.ends_with(&format!("{now}a")), "{one}");
    // The agent remembers what it got.
    assert!(!one.contains(since) && !one.contains("First"), "{one}");

    let talk = told(&["a", "b", "c"], Trigger::Talk, Some("c"));
    let all = "\n## What the user asked for\n\nFirst\n\
               \n## What the user asked for that no agent got yet\n\na\n\
               \n## What the user asked for that no agent got yet\n\nb\n\
               \n## What the user asked for last\n\nc\n";
    assert!(talk.contains(all), "{talk}");
    // The last resume had no text.
    let talk = told(&["a", ""], Trigger::Talk, Some("a"));
    assert!(
        talk.contains("\n## What the user asked for last\n\na\n"),
        "{talk}"
    );
    let talk = told(&["First"], Trigger::Talk, Some("First"));
    assert_eq!(talk.matches("First").count(), 1, "{talk}");
}

/// What the agent is told in a run that starts with `trigger`, after the task stopped with
/// `stops`, each with its reason, and then its conversation could not go on `times` times.
fn stands(stops: &[(TaskState, Trigger, &str)], times: usize, trigger: Trigger) -> Option<String> {
    stands_and_asks(stops, times, trigger, "go on")
}

/// The same if the user asks for `prompt` in each of these runs.
fn stands_and_asks(
    stops: &[(TaskState, Trigger, &str)],
    times: usize,
    trigger: Trigger,
    prompt: &str,
) -> Option<String> {
    let step =
        |from, trigger, reason: &str| StateChanged::new(from, trigger, reason.to_owned()).unwrap();
    let begin = |from, trigger| {
        let mut change = step(from, trigger, "the user wants it");
        change.retry = Some(Retry {
            prompt: Some(prompt.to_owned()),
            agent: "plain".to_owned(),
            interactive: trigger == Trigger::Talk,
            fix: Vec::new(),
        });
        Event::StateChanged(change)
    };
    let mut events = vec![
        Event::TaskCreated(created("nook/1")),
        Event::PullRequestRecorded(sample_pull_request()),
        Event::PullRequestObserved(Box::new(sample_status())),
    ];
    let mut state = TaskState::Preparing;
    for (from, trigger, reason) in stops {
        let change = step(*from, *trigger, reason);
        state = change.to;
        events.push(Event::StateChanged(change));
    }
    for _ in 0..times {
        events.push(begin(state, Trigger::Resume));
        let why = "remove the variable and resume the task again";
        let gone = step(TaskState::Preparing, Trigger::ConversationGone, why);
        state = gone.to;
        events.push(Event::StateChanged(gone));
    }
    events.push(begin(state, trigger));
    let (events, logs) = (recorded(events), TempHome::new());
    let task = events.iter().fold(None, Task::after).unwrap();
    let opening = match trigger {
        Trigger::Talk => conversation::opening,
        _ => opening,
    };
    opening(&task, logs.path(), &events)
}

/// Linux gives a program at most 128 KiB in one argument.
#[test]
fn a_long_reason_leaves_room_for_the_longest_text_of_the_user() {
    let long = "/a/file/in/the/clone/of/another/project, ".repeat(4096);
    let stops = [
        (TaskState::Preparing, Trigger::PreparationSucceeded, "ready"),
        (TaskState::Running, Trigger::AgentFailed, &long),
    ];
    let asked = "a".repeat(LONGEST_TEXT);
    for trigger in [Trigger::Talk, Trigger::Resume] {
        // A resume that could not go on had the text, so either gets it now.
        let text = stands_and_asks(&stops, 1, trigger, &asked).unwrap();
        assert!(text.len() < 127 * 1024, "{trigger:?}: {}", text.len());
        assert!(text.contains(&asked), "{trigger:?}");
        assert!(text.contains("error: /a/file/in/the/clone"), "{trigger:?}");
        assert!(text.contains("no room here for the rest"), "{trigger:?}");
        // It is whole if it can be.
        let short = [
            stops[0],
            (TaskState::Running, Trigger::AgentFailed, &long[..100_000]),
        ];
        let text = stands_and_asks(&short, 1, trigger, "go on").unwrap();
        assert!(text.contains(&long[..100_000]), "{trigger:?}");
    }
}

/// The task is not closed anymore, so its pull request matters again.
#[test]
fn an_agent_is_told_what_is_wrong_with_the_pull_request_of_a_task_that_was_dropped() {
    use Trigger::{AgentSucceeded, ChecksPassed, Drop, PreparationSucceeded, Talk};
    let passed = [
        (TaskState::Preparing, PreparationSucceeded, "ready"),
        (TaskState::Running, AgentSucceeded, "done"),
        (TaskState::Verifying, ChecksPassed, "fine"),
    ];
    let dropped = [&passed[..], &[(TaskState::Passed, Drop, "not now")]].concat();
    for times in [1, 2] {
        for (stops, says) in [
            (&passed[..], "passed: fine"),
            (&dropped, "dropped: not now"),
        ] {
            let told = stands(stops, times, Talk).unwrap();
            for part in [
                &format!("\n## Where the task stands\n\n{says}\n"),
                "run `git merge ba5e2`",
                "Changes were requested by mika.",
                "These checks on GitHub failed:\n\n- test",
            ] {
                assert!(told.contains(part), "{part}: {told}");
            }
        }
    }
    // An agent that is resumed right after the drop is told of that.
    let told = stands(&dropped, 0, Trigger::Resume).unwrap();
    assert!(told.contains("\n\ndropped: not now\n"), "{told}");
}

#[test]
fn that_a_conversation_could_not_go_on_is_not_where_the_task_stands() {
    use Trigger::{
        AgentFailed, AgentSucceeded, ChecksPassed, PreparationSucceeded, Reject, Resume,
        SignalsFound, Talk,
    };
    let begins = (TaskState::Preparing, PreparationSucceeded, "ready");
    let works = (TaskState::Running, AgentSucceeded, "done");
    let looked_at = (TaskState::Verifying, SignalsFound, "look");
    let failed = [begins, (TaskState::Running, AgentFailed, "exit code 3")];
    let passed = [begins, works, (TaskState::Verifying, ChecksPassed, "fine")];
    let review = [begins, works, looked_at];
    let rejected = (TaskState::NeedsReview, Reject, "Too long.");
    let rejected = [begins, works, looked_at, rejected];
    for (stops, says) in [
        (&failed[..], "error: exit code 3"),
        (&passed, "passed: fine"),
        (&review, "needs review: look"),
        (&rejected, "failed: Too long."),
    ] {
        for times in 0..3 {
            for trigger in [Resume, Talk] {
                let told = stands(stops, times, trigger).unwrap();
                let stands = format!("\n## Where the task stands\n\n{says}\n");
                assert!(told.contains(&stands), "{times}, {trigger}: {told}");
                assert!(!told.contains("variable"), "{times}, {trigger}: {told}");
            }
        }
    }
}

#[test]
fn an_agent_that_cannot_go_on_says_why() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    fs::write(&record, SAID).unwrap();
    let (known, claude) = (conversation(Some(&record)), Some("claude-code"));
    let of_another_kind = Conversation {
        kind: agent(Some("codex")).kind,
        ..known.clone()
    };
    let says = |conversation, kind| check(conversation, &agent(kind), false).unwrap_err();
    for (conversation, kind, why) in [
        (Some(&known), None, "the agent plain has no `kind`"),
        (
            Some(&known),
            Some("opencode"),
            "Nook cannot resume a conversation of OpenCode yet",
        ),
        (None, claude, "the ID of its last conversation is not known"),
        (Some(&of_another_kind), claude, "has another `kind`"),
        (
            Some(&conversation(None)),
            claude,
            "its agent never said where it keeps",
        ),
    ] {
        let said = says(conversation, kind);
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn the_arguments_of_the_way_in_which_the_agent_runs_count() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    fs::write(&record, SAID).unwrap();
    let known = conversation(Some(&record));
    let continues = Some(vec!["--continue".to_owned()]);
    for (interactive_args, why) in [(continues, "--continue"), (None, "interactive_args")] {
        let agent = Agent {
            interactive_args,
            ..agent(Some("claude-code"))
        };
        assert_eq!(check(Some(&known), &agent, false), Ok(()));
        let error = check(Some(&known), &agent, true).unwrap_err();
        assert!(error.contains(why), "{error}");
    }
}

#[test]
fn a_refusal_offers_what_the_state_of_the_task_allows() {
    let task = Fixture::new().open().create_task(|_| created("nook/1"));
    let task = task.unwrap();
    for (state, offer) in [
        (TaskState::Failed, Some("; `nook task retry 1` runs")),
        (TaskState::Error, Some("; `nook task retry 1` runs")),
        (TaskState::Dropped, Some("; `nook task retry 1` runs")),
        (TaskState::NeedsReview, Some("reject it and then use")),
        (TaskState::Passed, Some("talk about it in the terminal UI")),
        (TaskState::Waiting, None),
        (TaskState::Queued, None),
        (TaskState::Preparing, None),
        (TaskState::Running, None),
        (TaskState::Verifying, None),
        (TaskState::Cleaned, None),
        (TaskState::Merged, None),
    ] {
        assert_eq!(check_state(state).is_ok(), offer.is_some(), "{state}");
        let task = Task {
            state,
            ..task.clone()
        };
        let error = refuse(&task, "why").to_string();
        assert!(error.starts_with("task 1 cannot be resumed: why"));
        match offer {
            Some(offer) => assert!(error.contains(offer), "{error}"),
            None => assert!(error.ends_with("why"), "{error}"),
        }

        // The terminal UI says the same before the user tries.
        let mut details = describe(task, Path::new("/logs"), History::default());
        assert_eq!(details.refusal_to_resume(), None);
        details.cannot_resume = Some("why".to_owned());
        assert_eq!(details.refusal_to_resume(), Some(error));
    }
}
