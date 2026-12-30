use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_shell::Rules;
use nook_test_support::{SilentFile, TempHome, TestRepo};

use super::{
    Answer, Asking, Guard, Hooks, Message, Operation, OperationEnd, RefWatch, SECRET, Said, guard,
    lock, log, new_uuid,
};
use crate::activity::Watch;
use crate::environment::Environment;
use crate::event::{Event, OperationRefused, SessionReported};
use crate::logging::logged;
use crate::store::Stores;
use crate::store::fixture::{Fixture, created};
use crate::task::{Task, TaskId};

fn command(command: &str) -> Operation {
    Operation::Command {
        command: command.to_owned(),
    }
}

/// Lets the agent of `task` ask in the conversation `session` before it runs each command.
/// What is forbidden by default is refused.
fn hear(fixture: &Fixture, task: &Task, asks: &[(&str, &str)]) -> (Vec<Answer>, PathBuf) {
    let messages = asks.iter().map(|&(session, text)| Message {
        session: Some(session.to_owned()),
        transcript: None,
        text: None,
        said: Said::Asks {
            call: None,
            operation: command(text),
        },
    });
    tell(fixture, task, &Watch::default(), messages)
}

/// Lets the agent of `task`, at which `watch` looks, say these `messages`.
fn tell(
    fixture: &Fixture,
    task: &Task,
    watch: &Watch,
    messages: impl IntoIterator<Item = Message>,
) -> (Vec<Answer>, PathBuf) {
    let (answers, file, _) = tell_in(None, fixture, task, watch, messages);
    (answers, file)
}

/// Like [`tell`], for an agent that starts in the conversation `known`. Also returns the file
/// in which the agent keeps its conversation at the end.
fn tell_in(
    known: Option<SessionReported>,
    fixture: &Fixture,
    task: &Task,
    watch: &Watch,
    messages: impl IntoIterator<Item = Message>,
) -> (Vec<Answer>, PathBuf, Option<PathBuf>) {
    let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
    let asking = begin(&hooks, fixture, task, watch);
    if let Some(known) = known {
        asking.starts_in(known);
    }
    let secret = &asking.variables()[SECRET];
    let answers = messages.into_iter();
    let answers = answers.map(|message| hooks.hear(secret, message).unwrap());
    let logs = fixture.nook.task_logs(&fixture.project, task.id);
    (answers.collect(), log::path(&logs), asking.transcript())
}

/// Lets the agent of `task` begin, at which `watch` looks.
fn begin<'a>(hooks: &'a Hooks, fixture: &Fixture, task: &Task, watch: &Watch) -> Asking<'a> {
    let logs = fixture.nook.task_logs(&fixture.project, task.id);
    let (home, rules) = (TempHome::new(), Rules::default());
    let repo = TestRepo::init(home.path().join("repo"));
    let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
    let guard = Guard::new(rules, hooks.dir(), repo.path(), &environment, false).unwrap();
    let (refs, watch) = (RefWatch::default(), watch.clone());
    { hooks.begin(&fixture.project, task, &logs, guard, refs, watch) }.unwrap()
}

#[test]
fn a_conversation_that_could_not_be_recorded_has_to_be_tried_again() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    // Nothing can be recorded about a task that is not in the store.
    let unknown = Task {
        id: TaskId::new(9).unwrap(),
        ..task.clone()
    };
    let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
    for (task, is_recorded) in [(task, true), (unknown, false)] {
        let asking = begin(&hooks, &fixture, &task, &Watch::default());
        let found = SessionReported {
            session: "a".to_owned(),
            transcript: Some("/a.jsonl".into()),
        };
        assert_eq!(asking.finds(found.clone()), is_recorded);
        // It is still news if the agent says it.
        let said = lock(&asking.run).take_conversation(Some(found.session), found.transcript);
        assert_eq!(said.is_none(), is_recorded);
    }
}

/// A network disk can stop answering while an agent works, and the user can still stop the task.
#[test]
fn a_run_ends_while_an_edit_of_its_agent_waits_for_a_disk_and_keeps_nothing_of_it() {
    let limit = Duration::from_secs(60);
    let (fixture, home) = (Fixture::new(), TempHome::new());
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let hooks = Hooks::new(&fixture.nook, Stores::new(fixture.nook.clone()));
    let asking = begin(&hooks, &fixture, &task, &Watch::default());
    let secret = asking.variables()[SECRET].clone();
    let (disk, silent) = (home.path().join("disk"), home.path().join("silent"));
    // It is refused once the disk answers.
    symlink(hooks.dir(), &disk).unwrap();
    let answers = SilentFile::new(silent.clone());

    thread::scope(|scope| {
        // Dropped first if something below fails, so that nothing waits any longer.
        let answers = answers;
        let ((asks, asked), (says, said)) = (channel(), channel());
        let (hooks, dir) = (&hooks, disk.clone());
        scope.spawn(move || {
            guard::disk::watch(move |path| {
                if path == dir {
                    asks.send(()).unwrap();
                    let _ = fs::read(&silent);
                }
            });
            let paths = vec![disk.join("nook.toml").display().to_string()];
            let edit = Message {
                session: Some("a".to_owned()),
                transcript: None,
                text: None,
                said: Said::Asks {
                    call: None,
                    operation: Operation::Edit { paths },
                },
            };
            says.send(hooks.hear(&secret, edit)).unwrap();
        });
        asked.recv_timeout(limit).expect("the disk is asked");

        // As at the end of an agent.
        let (ends, ended) = channel();
        scope.spawn(move || {
            let is_heard = asking.is_heard();
            drop(asking);
            ends.send(is_heard).unwrap();
        });
        let is_heard = ended.recv_timeout(limit);
        assert_eq!(is_heard, Ok(true), "the run can end");

        drop(answers);
        let answer = said.recv_timeout(limit).expect("the disk answers");
        answer.expect_err("the run is over");
    });

    let events = store.events(task.id).unwrap().into_iter().skip(1);
    let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
    assert!(
        matches!(&events[..], [Event::SessionReported(_)]),
        "{events:?}"
    );
    let logs = fixture.nook.task_logs(&fixture.project, task.id);
    assert_eq!(fs::read_to_string(log::path(&logs)).unwrap(), "");
}

#[test]
fn an_operation_that_starts_or_ends_is_a_sign_of_the_agent_and_its_own_start_is_none() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let logs = fixture.nook.task_logs(&fixture.project, task.id);
    let asks = |text| Said::Asks {
        call: None,
        operation: command(text),
    };
    let ended = Said::Ended {
        call: "a".to_owned(),
        end: OperationEnd::Failed,
        leaves_running: false,
    };
    for (said, is_sign) in [
        (Said::Started, false),
        (asks("ls"), true),
        (asks("git push"), true),
        (ended, true),
    ] {
        let watch = Watch::default();
        watch.follow(logs.clone());
        let message = Message {
            session: None,
            transcript: None,
            text: None,
            said: said.clone(),
        };
        let (_, file) = tell(&fixture, &task, &watch, [message]);
        fs::write(logs.join("agent.stdout"), "").unwrap();

        // The same time as in the list, which has whole milliseconds.
        let millis = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_millis();
        let heard = watch.activity().unwrap().last_operation.map(millis);
        let listed = fs::read_to_string(file).unwrap();
        let listed = listed.lines().next().map(|line| {
            let line: serde_json::Value = serde_json::from_str(line).unwrap();
            u128::from(line["at_ms"].as_u64().unwrap())
        });
        assert_eq!(heard, listed, "{said:?}");
        assert_eq!(heard.is_some(), is_sign, "{said:?}");
    }
}

/// #644: what Nook refuses does not begin, so nothing goes on after it. A command in the background can
/// go on to the end of the run.
#[test]
fn an_agent_does_something_from_an_allowed_operation_until_its_end() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let asks_as = |call: &str, text| Said::Asks {
        call: Some(call.to_owned()),
        operation: command(text),
    };
    let asks = |text| asks_as("a", text);
    let ended = |call: &str, leaves_running| Said::Ended {
        call: call.to_owned(),
        end: OperationEnd::Failed,
        leaves_running,
    };
    let after_another = vec![
        asks("ls"),
        ended("a", true),
        asks_as("b", "ls"),
        ended("b", false),
    ];
    for (said, rests) in [
        (vec![asks("ls")], false),
        (vec![asks("ls"), ended("a", false)], true),
        (vec![asks("ls"), ended("a", true)], false),
        (after_another, false),
        (vec![asks("git push")], true),
    ] {
        let watch = Watch::default();
        let messages = said.into_iter().map(|said| Message {
            session: None,
            transcript: None,
            text: None,
            said,
        });
        tell(&fixture, &task, &watch, messages);
        assert_eq!(watch.rests_since().is_some(), rests);
    }
}

#[test]
fn a_refused_operation_and_each_new_id_of_the_conversation_are_events() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();

    let asks = [("a", "ls"), ("a", "git push"), ("b", "pwd")];
    let (answers, file) = hear(&fixture, &task, &asks);

    let [Answer::Allow, Answer::Refuse(refusal), Answer::Allow] = &answers[..] else {
        panic!("{answers:?}");
    };
    let events = store.events(task.id).unwrap().into_iter().skip(1);
    let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
    let reported = |session: &str| {
        Event::SessionReported(SessionReported {
            session: session.to_owned(),
            transcript: None,
        })
    };
    let refused = Event::OperationRefused(OperationRefused {
        operation: command("git push"),
        refusal: refusal.clone(),
    });
    assert_eq!(events, [reported("a"), refused, reported("b")]);
    let logged = log::read(fs::File::open(&file).unwrap())
        .unwrap()
        .operations
        .into_iter();
    let logged: Vec<_> = logged.map(|line| (line.operation, line.answer)).collect();
    let asked = asks.map(|(_, text)| command(text));
    assert_eq!(logged, asked.into_iter().zip(answers).collect::<Vec<_>>());
}

#[test]
fn each_new_file_of_a_conversation_is_an_event_and_does_not_count_for_another_one() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    let says = [
        (None, Some("/x")),
        (Some("a"), None),
        (Some("a"), Some("/a")),
        (Some("a"), Some("/a")),
        (Some("a"), None),
        (None, None),
        (None, Some("/a2")),
        (Some("b"), None),
        (Some("c"), Some("/c")),
    ];

    let messages = says.map(|(session, transcript)| Message {
        session: session.map(str::to_owned),
        transcript: transcript.map(PathBuf::from),
        text: None,
        said: Said::Started,
    });
    tell(&fixture, &task, &Watch::default(), messages);

    let events = store.events(task.id).unwrap().into_iter().skip(1);
    let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
    let expected = [
        ("a", None),
        ("a", Some("/a")),
        ("a", Some("/a2")),
        ("b", None),
        ("c", Some("/c")),
    ];
    let expected = expected.map(|(session, transcript)| {
        Event::SessionReported(SessionReported {
            session: session.to_owned(),
            transcript: transcript.map(PathBuf::from),
        })
    });
    assert_eq!(events, expected);
}

#[test]
fn an_agent_that_starts_in_a_known_conversation_reports_only_what_is_new() {
    let reported = |session: &str, transcript: &str| SessionReported {
        session: session.to_owned(),
        transcript: Some(transcript.into()),
    };
    let known = reported("a", "/a");
    for (says, expected) in [
        (vec![], None),
        (vec![known.clone()], None),
        (vec![reported("a", "/a2")], Some(reported("a", "/a2"))),
        (vec![reported("b", "/b")], Some(reported("b", "/b"))),
    ] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let messages = says.into_iter().map(|says| Message {
            session: Some(says.session),
            transcript: says.transcript,
            text: None,
            said: Said::Started,
        });

        let watch = Watch::default();
        let start = Some(known.clone());
        let (_, _, transcript) = tell_in(start, &fixture, &task, &watch, messages);

        let events = store.events(task.id).unwrap().into_iter().skip(1);
        let events: Vec<Event> = events.map(|recorded| recorded.event).collect();
        let last = expected.clone().unwrap_or_else(|| known.clone());
        assert_eq!(transcript, last.transcript);
        let expected: Vec<Event> = expected.into_iter().map(Event::SessionReported).collect();
        assert_eq!(events, expected);
    }
}

#[test]
fn only_what_looks_like_an_id_is_recorded_as_one() {
    let long = "a".repeat(128);
    let too_long = "a".repeat(129);
    for (session, is_id) in [
        ("ses_0a-B9", true),
        ("_", true),
        (&*long, true),
        (&*too_long, false),
        ("", false),
        ("--last", false),
        ("a b", false),
        ("a\u{1b}[2J", false),
        ("é", false),
    ] {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let message = Message {
            session: Some(session.to_owned()),
            transcript: Some("/a".into()),
            text: None,
            said: Said::Started,
        };

        let watch = Watch::default();
        let (_, _, transcript) = tell_in(None, &fixture, &task, &watch, [message]);

        assert_eq!(transcript.is_some(), is_id, "{session}");
        let recorded = store.events(task.id).unwrap().len() - 1;
        assert_eq!(recorded, usize::from(is_id), "{session}");
    }
}

#[test]
fn a_new_id_of_a_conversation_is_a_random_uuid() {
    let ids = [new_uuid().unwrap(), new_uuid().unwrap()];
    for id in &ids {
        let groups: Vec<&str> = id.split('-').collect();
        let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
        assert_eq!(lengths, [8, 4, 4, 4, 12], "{id}");
        let digits = groups.concat();
        assert!(digits.bytes().all(|it| it.is_ascii_hexdigit()), "{id}");
        assert!(groups[2].starts_with('4') && groups[3].starts_with('8'));
    }
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn an_agent_goes_on_if_what_it_says_cannot_be_recorded_and_the_log_tells() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let task = store.create_task(|_| created("nook/1")).unwrap();
    // Nothing can be recorded about a task that is not in the store.
    let unknown = Task {
        id: TaskId::new(9).unwrap(),
        ..task
    };

    let ((answers, file), text) = logged(|| hear(&fixture, &unknown, &[("a", "ls")]));

    assert_eq!(answers, [Answer::Allow]);
    assert_eq!(
        log::read(fs::File::open(&file).unwrap())
            .unwrap()
            .operations
            .len(),
        1
    );
    assert!(text.contains("could not keep what an agent said"), "{text}");
}
