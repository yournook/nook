use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nook_protocol::operation::Answer;
use nook_protocol::protocol::{ErrorCode, Request, Response};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::{TaskId, TaskState};
use nook_protocol::task_text::{Stream, TaskText, TextPiece};
use nook_protocol::timeline::Timeline;

use super::{
    Counted, Job, Orders, Piece, Read, Reader, Results, RunningGate, Source, Wanted, serve,
};
use crate::Message;
use crate::fixtures::{
    FakeDaemon, app, changed, command, log, logged, many_operations, now, press, results, screen,
    several_signals, task,
};
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

/// What a daemon has of task 1, which a test changes.
#[derive(Default)]
struct Files {
    /// Those of a task that has passed, if there are none.
    details: Option<TaskDetails>,
    stdout: String,
    stderr: String,
    operations: String,
    /// How often the task has stopped, as its history says.
    stops: u32,
    /// Whether it answers nothing, and closes the connection instead.
    is_away: bool,
    /// Whether the lists of operations were deleted.
    has_no_list: bool,
    /// Whether the rest of the changes of a file never comes.
    is_slow: bool,
    /// The requests that it refuses for now.
    refuses: Option<fn(&Request) -> bool>,
    /// The requests that it got.
    asked: Vec<Request>,
}

/// Waits until the reader has asked for the operations or for a text this often in all.
fn wait_for(files: &Mutex<Files>, is_it: fn(&Request) -> bool, times: usize) {
    let begin = Instant::now();
    while files.lock().unwrap().times(is_it) < times {
        assert!(begin.elapsed() < LONG, "the reader does not ask again");
        thread::yield_now();
    }
}

fn is_count(request: &Request) -> bool {
    matches!(request, Request::CountOperations { .. })
}

fn is_text(request: &Request) -> bool {
    matches!(request, Request::ReadText { .. })
}

fn is_list(request: &Request) -> bool {
    matches!(request, Request::ListCommits { .. })
}

fn is_history(request: &Request) -> bool {
    matches!(request, Request::ShowHistory { .. })
}

fn is_details(request: &Request) -> bool {
    matches!(request, Request::ShowTask { .. })
}

/// Waits until the reader has looked twice more. The first look can have begun before.
fn wait_for_two_more(files: &Mutex<Files>, is_it: fn(&Request) -> bool) {
    let times = files.lock().unwrap().times(is_it);
    // Each look at a log reads its two outputs.
    wait_for(files, is_it, times + 4);
}

impl Files {
    fn times(&self, is_it: fn(&Request) -> bool) -> usize {
        self.asked.iter().filter(|request| is_it(request)).count()
    }

    fn answer(&mut self, request: Request) -> Option<Response> {
        self.asked.push(request.clone());
        if self.is_away {
            return None;
        }
        if self.refuses.is_some_and(|refuses| refuses(&request)) {
            return Some(Response::error(ErrorCode::RequestFailed, "it is busy"));
        }
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let results = changed(results(&overview), &["Add a"], &[("a", Some((1, 0)))]);
        Some(match request {
            Request::ShowTask { .. } => {
                let details = self.details.clone().unwrap_or(*results.details);
                Response::TaskDetails(Box::new(details))
            }
            Request::ListCommits { .. } => Response::Commits {
                commits: results.commits.unwrap(),
            },
            Request::CountOperations { .. } if self.has_no_list => {
                Response::error(ErrorCode::RequestFailed, "there is no such list")
            }
            Request::CountOperations { .. } => Response::OperationsCounted {
                total: self.operations.lines().count(),
                is_cut: false,
            },
            Request::ReadText { text, .. } => self.text(&text),
            Request::ShowHistory { .. } => Response::TaskHistory(Timeline {
                stops: self.stops,
                ..Timeline::default()
            }),
            other => panic!("{other:?} is not for the reader"),
        })
    }

    fn text(&self, text: &TaskText) -> Response {
        let (all, from) = match text {
            TaskText::Log { stream, from, .. } => match stream {
                Stream::Stdout => (&*self.stdout, *from),
                Stream::Stderr => (&*self.stderr, *from),
            },
            TaskText::Operations { run: 1, from } => (&*self.operations, *from),
            TaskText::File { path } if path == "a" => ("+new\n", 0),
            TaskText::Commit { .. } => ("1\t0\ta\n\n+new\n", 0),
            _ => return Response::error(ErrorCode::RequestFailed, "there is no such text"),
        };
        let rest = all.as_bytes().get(usize::try_from(from).unwrap()..);
        Response::TaskText(TextPiece {
            restarts: rest.is_none(),
            bytes: rest.unwrap_or(all.as_bytes()).to_owned(),
            is_last: !(self.is_slow && matches!(text, TaskText::File { .. })),
        })
    }
}

fn daemon(files: Files) -> (FakeDaemon, Arc<Mutex<Files>>) {
    let files = Arc::new(Mutex::new(files));
    let of_daemon = Arc::clone(&files);
    let answer = move |request| of_daemon.lock().unwrap().answer(request);
    (FakeDaemon::start(answer), files)
}

fn wanted() -> Wanted {
    Wanted {
        project: "app".parse().unwrap(),
        task: TaskId::new(1).unwrap(),
        revision: 1,
        reading: 1,
        source: None,
        grows: false,
        counts: None,
    }
}

fn piece(restarts: bool, text: &str) -> Piece {
    Piece {
        restarts,
        bytes: text.into(),
    }
}

#[test]
fn a_log_is_read_in_pieces_and_again_from_its_start_when_it_was_replaced() {
    let (daemon, files) = daemon(Files {
        stdout: "one\n".to_owned(),
        ..Files::default()
    });
    let mut reader = Reader::new(&daemon.access);
    let mut offsets = [0; 2];
    let mut read = |grows| {
        let of = Wanted { grows, ..wanted() };
        reader.log(&of, "agent", &mut offsets).unwrap()
    };
    let none = || piece(false, "");

    assert_eq!(read(true), [piece(false, "one\n"), none()]);
    assert_eq!(read(true), [none(), none()]);
    files.lock().unwrap().stdout += "two\n";
    files.lock().unwrap().stderr += "bad\n";
    assert_eq!(read(true), [piece(false, "two\n"), piece(false, "bad\n")]);
    files.lock().unwrap().stdout = "new\n".to_owned();
    assert_eq!(read(true), [piece(true, "new\n"), none()]);
    assert_eq!(
        read(false),
        [none(), none()],
        "it goes on after the new one"
    );

    // What can still be replaced is left out only while the step runs.
    let asked = &files.lock().unwrap().asked;
    let settled: Vec<_> = { asked.iter() }
        .map(|request| match request {
            Request::ReadText {
                text: TaskText::Log { only_settled, .. },
                ..
            } => *only_settled,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(settled, [[true; 8].as_slice(), &[false; 2]].concat());
}

#[test]
fn operations_are_read_in_pieces_and_a_line_only_once_it_is_whole() {
    let line = |number, name| logged(number, command(name), Answer::Allow);
    let (one, two) = (line(1, "one"), line(2, "two"));
    let (begin, end) = two.split_at(20);
    let (daemon, files) = daemon(Files {
        operations: format!("{one}{begin}"),
        ..Files::default()
    });
    let mut reader = Reader::new(&daemon.access);
    let mut offset = 0;
    let mut read = || {
        let [rows, _] = reader.operations(&wanted(), 1, &mut offset).unwrap();
        rows
    };

    assert_eq!(read(), piece(false, "  command   one\n"));
    assert_eq!(read(), piece(false, ""));
    files.lock().unwrap().operations += end;
    assert_eq!(read(), piece(false, "  command   two\n"));
    assert_eq!(read(), piece(false, ""));
}

#[test]
fn the_commits_are_listed_once_for_the_same_ends_and_a_patch_is_made_readable() {
    let (daemon, files) = daemon(Files::default());
    let mut reader = Reader::new(&daemon.access);
    let lists = || files.lock().unwrap().times(is_list);

    let commits = reader.results(&wanted()).unwrap().commits.unwrap();
    assert_eq!(commits[0].message, "Add a");
    assert_eq!(reader.results(&wanted()).unwrap().commits.unwrap(), commits);
    assert_eq!(lists(), 1);
    let ends = |commit: &str| ["ba5e".to_owned(), commit.to_owned()];
    reader.commits(&wanted(), ends("c0de")).unwrap();
    assert_eq!(lists(), 1);
    reader.commits(&wanted(), ends("0dd")).unwrap();
    assert_eq!(lists(), 2, "the task has another commit now");
    let web = Wanted {
        project: "web".parse().unwrap(),
        ..wanted()
    };
    reader.commits(&web, ends("0dd")).unwrap();
    assert_eq!(lists(), 3, "it is another project");

    let shown = |[text, _]: [Piece; 2]| String::from_utf8(text.bytes).unwrap();
    let file = shown(reader.file(&wanted(), "a").unwrap());
    assert!(file.contains("+new"), "{file}");
    let commit = shown(reader.commit(&wanted(), &commits[0]).unwrap());
    assert!(
        commit.contains("Add a") && commit.contains("+1"),
        "{commit}"
    );
    let error = reader.file(&wanted(), "b").unwrap_err();
    assert_eq!(error.to_string(), "there is no such text");
}

#[test]
fn the_details_that_were_read_stay_until_another_revision_or_task_is_wanted() {
    let overview = task(1, TaskState::NeedsReview, "why", 60);
    let (daemon, files) = daemon(Files {
        details: Some(*results(&overview).details),
        ..Files::default()
    });
    let mut reader = Reader::new(&daemon.access);
    let mut runs = |of: &Wanted| reader.results(of).map(|results| results.details.runs);
    let has_run = |runs| files.lock().unwrap().details.as_mut().unwrap().runs = runs;
    let mut of = wanted();

    // A failure does not stay.
    files.lock().unwrap().refuses = Some(is_details);
    runs(&of).unwrap_err();
    files.lock().unwrap().refuses = None;
    assert_eq!(runs(&of).unwrap(), 1);
    has_run(2);
    assert_eq!(runs(&of).unwrap(), 1);
    of.revision = 2;
    assert_eq!(runs(&of).unwrap(), 2);
    // Another task can have the same revision, also in another project.
    has_run(3);
    of.task = TaskId::new(2).unwrap();
    assert_eq!(runs(&of).unwrap(), 3);
    has_run(4);
    of.project = "web".parse().unwrap();
    assert_eq!(runs(&of).unwrap(), 4);
}

/// What the approval of a task shows whose commits cannot be listed, once `change`
/// happened to the daemon and the reader has asked again. No event of the task has come.
fn approval_after(change: fn(&mut Files)) -> String {
    let (overview, results) = several_signals();
    let (daemon, files) = daemon(Files {
        details: Some(*results.details),
        refuses: Some(is_list),
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, Duration::ZERO);
    let mut app = app(Scheme::Plain, vec![overview]);
    let size = (120, 34);
    screen(&mut app, size);
    press(&mut app, KeyCode::Char('a'));
    want.send(app.wanted()).unwrap();
    app.read(next(&told));
    let seen = screen(&mut app, size);
    assert!(
        seen.contains("protected file changed  tests/login.rs"),
        "{seen}"
    );

    change(&mut files.lock().unwrap());
    // One request can be from before, and each new look makes one or two.
    let times = files.lock().unwrap().asked.len();
    wait_for(&files, |_| true, times + 5);
    drop(want);
    thread.join().unwrap();
    for message in told {
        let Message::Read(read) = message else {
            panic!("the reader only reads");
        };
        app.read(read);
    }
    screen(&mut app, size)
}

#[test]
fn an_approval_shows_no_newer_reasons_before_the_task_has_an_event() {
    // Another client had the task checked again.
    let shown = approval_after(|files| {
        files.details.as_mut().unwrap().signals.remove(0);
    });

    assert!(
        shown.contains("protected file changed  tests/login.rs"),
        "{shown}"
    );
}

#[test]
fn an_approval_keeps_its_reasons_when_the_daemon_refuses_to_read_again() {
    let shown = approval_after(|files| files.refuses = Some(|_| true));

    assert!(
        shown.contains("protected file changed  tests/login.rs"),
        "{shown}"
    );
    assert!(!shown.contains("could not be read"), "{shown}");
}

#[test]
fn a_connection_is_kept_and_a_lost_one_is_replaced_once() {
    let (daemon, files) = daemon(Files::default());
    let mut reader = Reader::new(&daemon.access);
    let of = wanted();

    reader.count(&of, 1).unwrap();
    reader.count(&of, 1).unwrap();
    assert_eq!(daemon.connections(), 1);

    files.lock().unwrap().is_away = true;
    files.lock().unwrap().asked.clear();
    reader.count(&of, 1).unwrap_err();
    assert_eq!(files.lock().unwrap().asked.len(), 2);
    assert_eq!(daemon.connections(), 2);

    files.lock().unwrap().is_away = false;
    reader.count(&of, 1).unwrap();
    assert_eq!(daemon.connections(), 3);

    // What the daemon refuses, it would refuse on a new connection too.
    reader.file(&of, "b").unwrap_err();
    assert_eq!(files.lock().unwrap().times(is_text), 1);
}

#[test]
fn a_gate_runs_since_the_daemon_says_so() {
    let find = |last, since| {
        let overview = task(1, TaskState::Verifying, "agent finished", 60);
        let mut details = results(&overview).details;
        details.logs.push(log("check-1", "fmt", true));
        details.logs.push(last);
        details.gate_runs_since = since;
        RunningGate::find(&details)
    };

    let test = RunningGate {
        step: "check-2".to_owned(),
        name: "test".to_owned(),
        since: now(),
    };
    let runs = || log("check-2", "test", false);
    assert_eq!(find(runs(), Some(now())), Some(test));
    assert_eq!(find(runs(), None), None);
    assert_eq!(find(log("check-2", "test", true), Some(now())), None);
    assert_eq!(find(log("run-2/agent", "agent", false), Some(now())), None);
}

/// Long enough for every machine. A test that passes does not wait for it.
const LONG: Duration = Duration::from_secs(60);

fn next(told: &Receiver<Message>) -> Read {
    match told.recv_timeout(LONG).unwrap() {
        Message::Read(read) => read,
        _ => panic!("the reader only reads"),
    }
}

/// The first of the two texts.
fn text(read: Read) -> Result<String, String> {
    match read {
        Read::Text { text, .. } => text.map(|[text, _]| String::from_utf8(text.bytes).unwrap()),
        other => panic!("it did not read a text: {other:?}"),
    }
}

fn counted(read: Read) -> (usize, bool) {
    match read {
        Read::Counted(Counted { run: 1, count, .. }) => count,
        other => panic!("it did not count: {other:?}"),
    }
}

fn a_log() -> Source {
    let step = "agent".to_owned();
    Source::Log { step }
}

type Asks = Sender<Option<Wanted>>;

/// Starts the reader, which waits for `pause` after a failure.
fn start(daemon: &FakeDaemon, pause: Duration) -> (Asks, Receiver<Message>, JoinHandle<()>) {
    let (want, asked) = mpsc::channel();
    let (updates, told) = mpsc::channel();
    let access = daemon.access.clone();
    let thread = thread::spawn(move || serve(&access, &asked, &updates, pause));
    (want, told, thread)
}

fn a_file() -> Source {
    Source::File {
        base: "ba5e".to_owned(),
        commit: "c0de".to_owned(),
        path: "a".to_owned(),
    }
}

#[test]
fn a_question_of_the_reader_counts_as_waiting() {
    let (daemon, _files) = daemon(Files::default());
    let waits = &daemon.access.waits;
    let later = || Instant::now() + Duration::from_secs(60);
    let mut reader = Reader::new(&daemon.access);
    let is_told = reader.ask(|_| Ok(waits.notable(later()).is_some()));
    assert!(is_told.unwrap());
    assert!(waits.notable(later()).is_none());
}

#[test]
fn a_text_on_its_way_gives_way_to_another_one() {
    let (daemon, files) = daemon(Files {
        stdout: "one\n".to_owned(),
        is_slow: true,
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, Duration::ZERO);
    let file = Wanted {
        source: Some(a_file()),
        ..wanted()
    };
    want.send(Some(file)).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    wait_for(&files, is_text, 1);

    let log = Wanted {
        source: Some(a_log()),
        reading: 2,
        ..wanted()
    };
    want.send(Some(log)).unwrap();

    // Nothing is told about the file, which was asked for once.
    assert_eq!(text(next(&told)), Ok("one\n".to_owned()));
    assert_eq!(files.lock().unwrap().times(is_text), 3);
    drop(want);
    thread.join().unwrap();
}

#[test]
fn a_text_on_its_way_stays_wanted_until_another_one_or_none_is() {
    let file = Wanted {
        source: Some(a_file()),
        ..wanted()
    };
    let after = |orders: &[Option<Wanted>]| {
        let (want, asked) = mpsc::channel();
        let orders_so_far = Orders {
            wanted: &asked,
            newer: RefCell::default(),
        };
        for order in orders {
            want.send(order.clone()).unwrap();
        }
        let still = orders_so_far.still_want(&file);
        assert_eq!(orders_so_far.still_want(&file), still);
        still
    };
    assert!(after(&[]));
    let event = Wanted {
        revision: 2,
        ..file.clone()
    };
    assert!(after(&[None, Some(event)]));
    assert!(!after(&[Some(file.clone()), None]));
    let other = [
        Wanted {
            project: "web".parse().unwrap(),
            ..file.clone()
        },
        Wanted {
            task: TaskId::new(2).unwrap(),
            ..file.clone()
        },
        Wanted {
            reading: 2,
            ..file.clone()
        },
        Wanted {
            source: Some(a_log()),
            ..file.clone()
        },
    ];
    for other in other {
        assert!(!after(&[Some(other)]));
    }
}

#[test]
fn what_the_daemon_refuses_for_a_moment_comes_by_itself_afterwards() {
    let (daemon, files) = daemon(Files {
        stdout: "one\n".to_owned(),
        operations: many_operations(2),
        refuses: Some(|_| true),
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, Duration::ZERO);
    let now = Wanted {
        source: Some(a_log()),
        grows: true,
        counts: Some(1),
        ..wanted()
    };
    want.send(Some(now.clone())).unwrap();
    match next(&told) {
        Read::Results { results, .. } => assert_eq!(results.unwrap_err(), "it is busy"),
        other => panic!("{other:?}"),
    }
    assert_eq!(text(next(&told)), Err("it is busy".to_owned()));

    // Then only the commits cannot be listed.
    files.lock().unwrap().refuses = Some(is_list);
    let (mut results, mut count, mut shown) = (None::<Box<Results>>, None, None);
    while results.is_none() || count.is_none() || shown.is_none() {
        match next(&told) {
            Read::Results { results: read, .. } => results = read.ok(),
            Read::Counted(read) => count = Some(read.count),
            read @ (Read::Text { .. } | Read::History { .. }) => {
                shown = text(read).ok().or(shown);
            }
        }
    }
    assert_eq!(results.unwrap().commits.unwrap_err(), "it is busy");
    assert_eq!(count, Some((2, false)));
    assert_eq!(shown.as_deref(), Some("one\n"));
    files.lock().unwrap().refuses = None;
    let commits = std::iter::repeat_with(|| next(&told)).find_map(|read| match read {
        Read::Results { results, .. } => results.unwrap().commits.ok(),
        other => panic!("nothing else is new: {other:?}"),
    });
    assert_eq!(commits.unwrap().len(), 1);

    // What is shown stays meanwhile, and nothing is said.
    files.lock().unwrap().refuses = Some(|_| true);
    wait_for_two_more(&files, is_text);
    {
        let mut files = files.lock().unwrap();
        files.refuses = None;
        files.stdout += "two\n";
    }
    assert_eq!(text(next(&told)), Ok("two\n".to_owned()));

    // That goes for the end of a log too, which does not grow anymore.
    files.lock().unwrap().refuses = Some(is_text);
    want.send(Some(Wanted {
        grows: false,
        ..now
    }))
    .unwrap();
    wait_for_two_more(&files, is_text);
    {
        let mut files = files.lock().unwrap();
        files.refuses = None;
        files.stdout += "end\n";
    }
    assert_eq!(text(next(&told)), Ok("end\n".to_owned()));
    let details = files.lock().unwrap().times(is_details);
    let texts = files.lock().unwrap().times(is_text);
    wait_for_two_more(&files, is_count);
    assert_eq!(files.lock().unwrap().times(is_text), texts);
    assert_eq!(files.lock().unwrap().times(is_details), details);

    drop(want);
    thread.join().unwrap();
}

#[test]
fn what_was_told_is_told_again_only_if_it_may_not_be_shown_anymore() {
    let (daemon, files) = daemon(Files {
        stdout: "one\n".to_owned(),
        operations: many_operations(2),
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, LONG);
    let mut now = Wanted {
        source: Some(Source::File {
            base: "ba5e".to_owned(),
            commit: "c0de".to_owned(),
            path: "a".to_owned(),
        }),
        counts: Some(1),
        ..wanted()
    };
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(counted(next(&told)), (2, false));
    assert!(text(next(&told)).unwrap().contains("+new"));

    // After an event of the task, the patch is still the same.
    now.revision = 2;
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    wait_for_two_more(&files, is_count);
    assert_eq!(files.lock().unwrap().times(is_text), 1);

    // A choice on the board does not count, and details that are opened again have only
    // the number from before.
    (now.counts, now.source, now.reading) = (None, Some(a_log()), 2);
    want.send(Some(now.clone())).unwrap();
    assert_eq!(text(next(&told)), Ok("one\n".to_owned()));
    now.counts = Some(1);
    want.send(Some(now.clone())).unwrap();
    assert_eq!(counted(next(&told)), (2, false));

    // Another task can have the same numbers.
    now.task = TaskId::new(2).unwrap();
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(counted(next(&told)), (2, false));
    assert_eq!(text(next(&told)), Ok("one\n".to_owned()));
    now.project = "web".parse().unwrap();
    want.send(Some(now)).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(counted(next(&told)), (2, false));
    assert_eq!(text(next(&told)), Ok("one\n".to_owned()));

    drop(want);
    thread.join().unwrap();
}

#[test]
fn the_operations_of_an_agent_that_works_are_counted_and_read_again_as_they_come() {
    let (daemon, files) = daemon(Files {
        operations: many_operations(2),
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, Duration::ZERO);
    let mut now = Wanted {
        counts: Some(1),
        ..wanted()
    };

    // The list is not chosen, but the heading has the number.
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(counted(next(&told)), (2, false));
    let add = |number| {
        let line = logged(number, command("more"), Answer::Allow);
        files.lock().unwrap().operations += &line;
    };
    add(3);
    assert_eq!(counted(next(&told)), (3, false));

    // They are counted again once the daemon is back.
    let times = files.lock().unwrap().times(is_count);
    files.lock().unwrap().is_away = true;
    wait_for(&files, is_count, times + 4);
    files.lock().unwrap().is_away = false;
    add(4);
    assert_eq!(counted(next(&told)), (4, false));

    now.source = Some(Source::Operations { run: 1 });
    (now.reading, now.grows) = (2, true);
    want.send(Some(now)).unwrap();
    let shown = text(next(&told)).unwrap();
    assert_eq!(shown.lines().count(), 4, "{shown}");
    add(5);
    // The list can grow between the two, so the number can come after the row.
    let (first, second) = (next(&told), next(&told));
    let (count, row) = match first {
        Read::Counted(_) => (first, second),
        _ => (second, first),
    };
    assert_eq!(counted(count), (5, false));
    assert_eq!(text(row), Ok("  command   more\n".to_owned()));

    drop(want);
    thread.join().unwrap();
}

#[test]
fn a_text_that_the_daemon_refuses_is_asked_for_again_after_a_pause_or_a_change() {
    let (daemon, files) = daemon(Files::default());
    let (want, told, thread) = start(&daemon, LONG);
    // The count goes on, which shows that the reader looks again and again.
    let mut now = Wanted {
        source: Some(Source::Operations { run: 2 }),
        grows: true,
        counts: Some(1),
        ..wanted()
    };

    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert!(matches!(next(&told), Read::Counted(_)));
    let refused = Err("there is no such text".to_owned());
    assert_eq!(text(next(&told)), refused);
    let stays_at = |times| {
        let counts = files.lock().unwrap().times(is_count);
        wait_for(&files, is_count, counts + 3);
        assert_eq!(files.lock().unwrap().times(is_text), times);
    };
    stays_at(1);

    now.revision = 2;
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(text(next(&told)), refused);
    stays_at(2);

    now.reading = 2;
    want.send(Some(now)).unwrap();
    assert_eq!(text(next(&told)), refused);
    stays_at(3);

    drop(want);
    thread.join().unwrap();
}

#[test]
fn a_count_that_the_daemon_refuses_is_asked_for_again_after_a_pause_or_a_change() {
    let (daemon, files) = daemon(Files {
        has_no_list: true,
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, LONG);
    // The log goes on, which shows that the reader looks again and again.
    let mut now = Wanted {
        source: Some(a_log()),
        grows: true,
        counts: Some(1),
        ..wanted()
    };
    let stays_at = |times| {
        wait_for(&files, is_count, times);
        // Each look reads the two outputs.
        let texts = files.lock().unwrap().times(is_text);
        wait_for(&files, is_text, texts + 6);
        assert_eq!(files.lock().unwrap().times(is_count), times);
    };

    want.send(Some(now.clone())).unwrap();
    stays_at(1);
    now.revision = 2;
    want.send(Some(now.clone())).unwrap();
    stays_at(2);
    now.counts = Some(2);
    want.send(Some(now.clone())).unwrap();
    stays_at(3);
    // Another task can have the same revision and the same run.
    now.task = TaskId::new(2).unwrap();
    want.send(Some(now.clone())).unwrap();
    stays_at(4);
    now.project = "web".parse().unwrap();
    want.send(Some(now)).unwrap();
    stays_at(5);

    drop(want);
    thread.join().unwrap();
    // A list that is gone is not worth a message.
    let is_told = |read| matches!(read, Message::Read(Read::Counted(_)));
    assert!(!told.try_iter().any(is_told));
}

#[test]
fn a_text_that_is_shown_stays_while_the_daemon_is_away_and_another_one_is_tried_again() {
    let (daemon, files) = daemon(Files {
        stdout: "one\n".to_owned(),
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, Duration::ZERO);
    let log = |reading| Wanted {
        reading,
        source: Some(a_log()),
        grows: true,
        ..wanted()
    };
    want.send(Some(log(1))).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(text(next(&told)), Ok("one\n".to_owned()));

    {
        let mut files = files.lock().unwrap();
        files.is_away = true;
        files.asked.clear();
    }
    wait_for(&files, |_| true, 3);
    {
        let mut files = files.lock().unwrap();
        files.is_away = false;
        files.stdout += "two\n";
    }
    // Nothing was said about the time without the daemon.
    assert_eq!(text(next(&told)), Ok("two\n".to_owned()));

    files.lock().unwrap().is_away = true;
    want.send(Some(log(2))).unwrap();
    text(next(&told)).unwrap_err();
    files.lock().unwrap().is_away = false;
    let shown = std::iter::repeat_with(|| text(next(&told))).find_map(Result::ok);
    assert_eq!(shown.unwrap(), "one\ntwo\n");

    drop(want);
    thread.join().unwrap();
}

/// How many stops the history has that was read, for which `reading`.
fn stops(read: Read) -> (u64, Result<u32, String>) {
    match read {
        Read::History { reading, history } => (reading, history.map(|history| history.stops)),
        other => panic!("it did not read the history: {other:?}"),
    }
}

#[test]
fn the_history_is_asked_for_only_while_it_is_chosen_and_again_after_each_event() {
    let (daemon, files) = daemon(Files {
        stops: 1,
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, LONG);
    // The count goes on, which shows that the reader looks again and again.
    let mut now = Wanted {
        counts: Some(1),
        ..wanted()
    };
    let stays_at = |times| {
        let counts = files.lock().unwrap().times(is_count);
        wait_for(&files, is_count, counts + 3);
        assert_eq!(files.lock().unwrap().times(is_history), times);
    };
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(counted(next(&told)), (0, false));
    stays_at(0);

    (now.source, now.reading) = (Some(Source::History), 2);
    want.send(Some(now.clone())).unwrap();
    assert_eq!(stops(next(&told)), (2, Ok(1)));
    stays_at(1);

    files.lock().unwrap().stops = 2;
    now.revision = 2;
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(stops(next(&told)), (2, Ok(2)));
    stays_at(2);

    // It is not asked for again and again if that fails, but at once after an event.
    files.lock().unwrap().refuses = Some(is_history);
    now.revision = 3;
    want.send(Some(now.clone())).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(stops(next(&told)), (2, Err("it is busy".to_owned())));
    stays_at(3);

    drop(want);
    thread.join().unwrap();
}

#[test]
fn a_history_that_could_not_be_read_comes_by_itself_afterwards() {
    let (daemon, files) = daemon(Files {
        stops: 3,
        refuses: Some(is_history),
        ..Files::default()
    });
    let (want, told, thread) = start(&daemon, Duration::ZERO);
    let now = Wanted {
        source: Some(Source::History),
        ..wanted()
    };
    want.send(Some(now)).unwrap();
    assert!(matches!(next(&told), Read::Results { .. }));
    assert_eq!(stops(next(&told)), (1, Err("it is busy".to_owned())));
    files.lock().unwrap().refuses = None;
    let read = std::iter::repeat_with(|| stops(next(&told)).1).find_map(Result::ok);
    assert_eq!(read, Some(3));

    drop(want);
    thread.join().unwrap();
}

#[test]
fn a_history_on_its_way_gives_way_to_what_was_chosen_after_it() {
    // The daemon never answers.
    let (release, held) = mpsc::channel::<()>();
    let daemon = FakeDaemon::start(move |_| {
        let _ = held.recv();
        None
    });
    let of = Wanted {
        source: Some(Source::History),
        ..wanted()
    };
    let (want, asked) = mpsc::channel();
    let orders = Orders {
        wanted: &asked,
        newer: RefCell::default(),
    };
    want.send(Some(Wanted {
        source: Some(a_log()),
        reading: 2,
        ..of.clone()
    }))
    .unwrap();
    let mut reader = Reader::new(&daemon.access);
    reader.orders = Some(&orders);
    let told = Job::after(None, of).read_text(&mut reader, LONG);
    assert!(told.is_none(), "{told:?}");
    drop(release);
}
