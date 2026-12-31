use std::io::{BufRead as _, BufReader, ErrorKind, Lines, Write as _};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{
    ErrorCode, ListedProject, Place, ProjectList, Request, Response, Snapshot,
};
use nook_protocol::task::TaskState;
use nook_test_support::TempHome;

use super::{Access, Follower, Handshakes, Heard, Next, RETRY};
use crate::Message;
use crate::app::Update;
use crate::fixtures::{greet, machine, name, of_another_version, project, to_state, welcome};
use crate::machine::Machine;
use crate::machine::MachineId;
use crate::space::Spaces;
use crate::waits::Rest;

/// Long enough for every machine. A test that passes does not wait for it.
const LONG: Duration = Duration::from_secs(60);

/// What came of a try to connect.
type Came = Receiver<Result<(), String>>;

/// A daemon that does nothing by itself, and a way to it for threads that have patience.
fn silent_daemon() -> (TempHome, UnixListener, Access) {
    let home = TempHome::new();
    std::fs::create_dir_all(home.nook_dir()).unwrap();
    let nook = NookDir::new(home.nook_dir());
    let listener = UnixListener::bind(nook.socket()).unwrap();
    let mut access = Access::new(MachineId::FIRST, nook);
    access.patience = LONG;
    (home, listener, access)
}

/// Connects in a thread of its own.
fn connect(access: &Access) -> Came {
    let (sender, came) = mpsc::channel();
    let access = access.clone();
    thread::spawn(move || {
        let connected = access.connect().map(drop);
        sender.send(connected.map_err(|error| format!("{error:#}")))
    });
    came
}

/// Takes the handshake of a first thread, and gives it once `others` more wait for it.
fn hold_up(listener: &UnixListener, access: &Access, others: usize) -> (UnixStream, Vec<Came>) {
    let mut came = vec![connect(access)];
    let (stream, _) = listener.accept().unwrap();
    came.extend((0..others).map(|_| connect(access)));
    until_wait(access, others);
    (stream, came)
}

/// Until so many threads wait for the handshakes of others.
fn until_wait(access: &Access, threads: usize) {
    let end = Instant::now() + LONG;
    while access.handshakes().waiting.len() < threads {
        assert!(Instant::now() < end, "{:?}", access.handshakes());
        thread::yield_now();
    }
}

/// Connects in a thread that waits for a handshake, which the test does then.
fn wait_for_the_test(access: &Access) -> Came {
    *access.handshakes() = Handshakes {
        next: Next::Nobody,
        running: 1,
        waiting: Vec::new(),
    };
    let came = connect(access);
    until_wait(access, 1);
    came
}

/// The next connection, which the thread of `came` makes before it is done.
fn accept_from(listener: &UnixListener, came: &Came) -> UnixStream {
    listener.set_nonblocking(true).unwrap();
    loop {
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            return stream;
        }
        match came.try_recv() {
            Err(TryRecvError::Empty) => thread::yield_now(),
            done => panic!("it did not connect: {done:?}"),
        }
    }
}

fn assert_nobody_else_connected(listener: &UnixListener) {
    listener.set_nonblocking(true).unwrap();
    let other = listener.accept().unwrap_err();
    assert_eq!(other.kind(), ErrorKind::WouldBlock);
}

#[test]
fn threads_that_come_during_a_handshake_that_fails_share_the_failure() {
    for (answer, why) in [
        (None, "the daemon does not run"),
        (
            Some(Response::Pong),
            "the daemon answered the handshake with Pong",
        ),
    ] {
        let (_home, listener, access) = silent_daemon();
        let (stream, came) = hold_up(&listener, &access, 3);

        match answer {
            Some(answer) => greet(stream, &answer),
            None => drop(stream),
        }

        for came in came {
            assert_eq!(came.recv_timeout(LONG).unwrap(), Err(why.to_owned()));
        }
        assert_nobody_else_connected(&listener);
    }
}

#[test]
fn threads_that_come_during_a_handshake_with_another_version_make_none() {
    let (_home, listener, access) = silent_daemon();
    let (stream, came) = hold_up(&listener, &access, 3);

    greet(stream, &of_another_version());

    for came in came {
        let error = came.recv_timeout(LONG).unwrap().unwrap_err();
        assert_eq!(error, Machine::default().other_version());
    }
    assert_nobody_else_connected(&listener);
}

#[test]
fn threads_that_come_during_a_handshake_that_succeeds_make_their_own() {
    let (_home, listener, access) = silent_daemon();
    let (stream, came) = hold_up(&listener, &access, 2);

    greet(stream, &welcome());
    for _ in 0..2 {
        let (stream, _) = listener.accept().unwrap();
        greet(stream, &welcome());
    }

    for came in came {
        assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
    }
    assert_nobody_else_connected(&listener);
}

#[test]
fn another_machine_gets_a_rest_after_a_failure_and_none_after_a_success() {
    let (_home, listener, local) = silent_daemon();
    let access = Access {
        rest: Some(Arc::default()),
        ..local
    };
    let failed = connect(&access);
    greet(listener.accept().unwrap().0, &Response::Pong);
    let why = failed.recv_timeout(LONG).unwrap().unwrap_err();
    // It does not depend on how long this test takes.
    let far = Instant::now() + LONG;
    access.rest().unwrap().after(Some(Err(why.clone())), far);

    assert_eq!(access.connect().unwrap_err().to_string(), why);
    assert_nobody_else_connected(&listener);

    listener.set_nonblocking(false).unwrap();
    *access.rest().unwrap() = Rest::default();
    for _ in 0..2 {
        let came = connect(&access);
        greet(listener.accept().unwrap().0, &welcome());
        assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
    }
    let came = connect(&access);
    // The first failure can be that of its own connection.
    for _ in 0..2 {
        drop(listener.accept().unwrap());
    }
    let gone = "the daemon does not run";
    assert_eq!(came.recv_timeout(LONG).unwrap(), Err(gone.to_owned()));
    assert!(access.rest().unwrap().failure(Instant::now()).is_some());
}

/// The next connection. Fails if none comes.
fn accept(listener: &UnixListener) -> UnixStream {
    listener.set_nonblocking(true).unwrap();
    let end = Instant::now() + LONG;
    loop {
        if let Ok((stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            return stream;
        }
        assert!(Instant::now() < end, "nobody connects");
        thread::yield_now();
    }
}

/// A daemon on another machine that has answered, and does nothing by itself.
fn silent_daemon_far_away() -> (TempHome, UnixListener, Access) {
    let (home, listener, local) = silent_daemon();
    let access = Access {
        rest: Some(Arc::default()),
        ..local
    };
    access.handshakes().next = Next::Several;
    (home, listener, access)
}

#[test]
fn eight_threads_connect_to_another_machine_at_once_and_one_that_hangs_holds_up_nobody() {
    let (_home, listener, access) = silent_daemon_far_away();
    let mut came: Vec<_> = (0..12).map(|_| connect(&access)).collect();
    let mut streams: Vec<_> = (0..8).map(|_| accept(&listener)).collect();
    until_wait(&access, 4);
    assert_nobody_else_connected(&listener);

    let hangs = streams.remove(0);
    // Each one that is done makes room for one that waits.
    for _ in 0..4 {
        greet(streams.remove(0), &welcome());
        streams.push(accept(&listener));
    }
    for stream in streams {
        greet(stream, &welcome());
    }

    let end = Instant::now() + LONG;
    while came.len() > 1 {
        assert!(Instant::now() < end, "{} hang", came.len());
        came.retain(|came| match came.try_recv() {
            Ok(connected) => {
                assert_eq!(connected, Ok(()));
                false
            }
            Err(_) => true,
        });
        thread::yield_now();
    }
    greet(hangs, &welcome());
    assert_eq!(came[0].recv_timeout(LONG).unwrap(), Ok(()));
    assert_nobody_else_connected(&listener);
}

#[test]
fn a_failure_among_several_is_not_that_of_the_others_and_one_thread_looks_again_for_all() {
    let (_home, listener, access) = silent_daemon_far_away();
    let mut came = vec![connect(&access), connect(&access)];
    let [first, second] = [(); 2].map(|()| accept(&listener));

    drop(first);
    let again = accept(&listener);
    // This one waits for what the second try finds.
    came.push(connect(&access));
    until_wait(&access, 1);
    assert_nobody_else_connected(&listener);
    greet(second, &welcome());
    drop(again);

    let mut found: Vec<_> = { came.iter() }
        .map(|came| came.recv_timeout(LONG).unwrap())
        .collect();
    found.sort();
    let gone = Err("the daemon does not run".to_owned());
    assert_eq!(found, [Ok(()), gone.clone(), gone]);
    assert_nobody_else_connected(&listener);
}

/// Otherwise it would go on without a pause while others connect, for example if the machine
/// allows only so many connections.
#[test]
fn a_thread_whose_second_try_fails_too_stops_although_others_connect() {
    let (_home, listener, access) = silent_daemon_far_away();
    let refused = connect(&access);
    let first = accept(&listener);
    access.lost();
    let other = connect(&access);
    let for_all = accept(&listener);

    drop(first);
    until_wait(&access, 1);
    greet(for_all, &welcome());
    assert_eq!(other.recv_timeout(LONG).unwrap(), Ok(()));
    drop(accept(&listener));

    let gone = Err("the daemon does not run".to_owned());
    assert_eq!(refused.recv_timeout(LONG).unwrap(), gone);
    assert_nobody_else_connected(&listener);
}

#[test]
fn nobody_connects_after_one_of_several_found_another_version() {
    let (_home, listener, access) = silent_daemon_far_away();
    let came = [connect(&access), connect(&access)];
    let [first, second] = [(); 2].map(|()| accept(&listener));

    greet(first, &of_another_version());
    let other = Err(Machine::default().other_version());
    let end = Instant::now() + LONG;
    while access.handshakes().next != Next::NoMore {
        assert!(Instant::now() < end, "{:?}", access.handshakes());
        thread::yield_now();
    }
    // The daemon was replaced in between.
    greet(second, &welcome());

    let mut found = came.map(|came| came.recv_timeout(LONG).unwrap());
    found.sort();
    assert_eq!(found, [Ok(()), other.clone()]);
    assert_eq!(connect(&access).recv_timeout(LONG).unwrap(), other);
    assert_nobody_else_connected(&listener);
}

#[test]
fn after_a_lost_connection_one_thread_connects_to_another_machine_before_the_others() {
    let (_home, listener, access) = silent_daemon_far_away();
    let opening = thread::spawn({
        let access = access.clone();
        move || access.connect().unwrap()
    });
    let mut stream = accept(&listener);
    say(&mut stream, &welcome());
    let first = opening.join().unwrap();
    let (sender, _updates) = mpsc::channel();
    let follower = Follower::new(access.clone());
    thread::spawn(move || follower.run(first, &sender));

    drop(stream);
    let mut one = accept(&listener);
    let others = [connect(&access), connect(&access)];
    until_wait(&access, 2);
    assert_nobody_else_connected(&listener);

    // It stays connected.
    say(&mut one, &welcome());
    // Both connect before one has an answer.
    let streams = [(); 2].map(|()| accept(&listener));
    for stream in streams {
        greet(stream, &welcome());
    }
    for came in others {
        assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
    }
    assert_nobody_else_connected(&listener);
}

#[test]
fn a_thread_waits_for_the_handshake_of_another_one_only_so_long() {
    let (_home, listener, access) = silent_daemon();
    let (stream, came) = hold_up(&listener, &access, 0);

    let hasty = Access {
        patience: Duration::from_millis(1),
        ..access
    };
    let error = hasty.connect().unwrap_err();

    assert_eq!(error.to_string(), "the daemon does not answer");
    assert!(came[0].try_recv().is_err(), "the first one still waits");
    // The daemon answers after all.
    greet(stream, &welcome());
    assert_eq!(came[0].recv_timeout(LONG).unwrap(), Ok(()));
    assert_nobody_else_connected(&listener);
}

#[test]
fn a_thread_tries_by_itself_after_the_timeout_of_one_that_had_less_time_left() {
    let (_home, listener, access) = silent_daemon();
    let came = wait_for_the_test(&access);

    access
        .shake_hands(Duration::from_millis(1), true)
        .unwrap_err();

    let _too_late = listener.accept().unwrap();
    let stream = accept_from(&listener, &came);
    greet(stream, &welcome());
    assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
    assert_nobody_else_connected(&listener);
}

#[test]
fn a_thread_shares_an_answer_that_came_to_one_that_had_less_time_left() {
    let (_home, listener, access) = silent_daemon();
    let came = wait_for_the_test(&access);

    let of_daemon = listener.try_clone().unwrap();
    let daemon = thread::spawn(move || {
        let (stream, _) = of_daemon.accept().unwrap();
        greet(stream, &Response::Pong);
    });
    access.shake_hands(LONG / 2, true).unwrap_err();

    let why = "the daemon answered the handshake with Pong";
    assert_eq!(came.recv_timeout(LONG).unwrap(), Err(why.to_owned()));
    daemon.join().unwrap();
    assert_nobody_else_connected(&listener);
}

#[test]
fn a_thread_shares_the_timeout_of_one_that_had_all_its_time() {
    let (_home, _listener, access) = silent_daemon();
    let brief = Access {
        patience: Duration::from_millis(50),
        ..access.clone()
    };
    // On a slow machine the handshake can be over before this one waits for it. Then it
    // waits for that of another thread.
    let found = 'waits: loop {
        let first = connect(&brief);
        while let Err(TryRecvError::Empty) = first.try_recv() {
            let mut handshakes = access.handshakes();
            if handshakes.next == Next::Nobody {
                let (sender, found) = mpsc::channel();
                handshakes.waiting.push(sender);
                break 'waits found;
            }
            drop(handshakes);
            thread::yield_now();
        }
    };

    let why = "the handshake with the daemon failed";
    match found.recv_timeout(LONG).unwrap() {
        Heard::Failed(shared) => assert!(shared.starts_with(why), "{shared}"),
        other => panic!("the daemon did not answer: {other:?}"),
    }
}

/// Whether a thread that waited for the handshake that `other` does has all its time for
/// its own one then. Only a timeout after all of it is shared with those that wait.
fn has_all_its_time_after(other: impl Fn(&Access, &UnixListener)) -> bool {
    // On a slow machine the thread can be done before another one waits for it. Then it
    // is tried again.
    let (found, _daemon) = 'waits: loop {
        let (home, listener, access) = silent_daemon();
        let brief = Access {
            patience: Duration::from_millis(200),
            ..access.clone()
        };
        let came = wait_for_the_test(&brief);
        other(&access, &listener);
        while let Err(TryRecvError::Empty) = came.try_recv() {
            let mut handshakes = access.handshakes();
            if handshakes.next == Next::Nobody {
                let (sender, found) = mpsc::channel();
                handshakes.waiting.push(sender);
                break 'waits (found, (home, listener));
            }
            drop(handshakes);
            thread::yield_now();
        }
    };
    match found.recv_timeout(LONG) {
        Ok(Heard::Failed(_)) => true,
        Err(RecvTimeoutError::Disconnected) => false,
        other => panic!("the handshake did not time out: {other:?}"),
    }
}

#[test]
fn only_a_daemon_that_says_nothing_uses_up_the_patience_of_a_thread() {
    let answered = has_all_its_time_after(|access, listener| {
        thread::scope(|scope| {
            scope.spawn(|| greet(listener.accept().unwrap().0, &welcome()));
            access.shake_hands(LONG, true).unwrap();
        });
    });
    assert!(answered, "the daemon answered the other thread");

    let silent = has_all_its_time_after(|access, _| {
        access
            .shake_hands(Duration::from_millis(1), true)
            .unwrap_err();
    });
    assert!(!silent, "the daemon said nothing to the other thread");
}

/// What a daemon that has the projects `names` answers to a request for them.
fn list(names: &[&str]) -> Response {
    let listed = names.iter().map(|&name| ListedProject {
        project: project(name),
        label: name.to_owned(),
    });
    Response::Projects(ProjectList {
        projects: listed.collect(),
        groups: Vec::new(),
        place: Place::Elsewhere,
        home: None,
    })
}

#[test]
fn the_projects_are_passed_on_again_after_a_lost_connection_until_nobody_listens() {
    let (_home, listener, access) = silent_daemon();
    let (told, updates) = mpsc::channel();
    // Each connection gets one list, and is closed.
    let give = move |names: &[&str]| {
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        for answer in [welcome(), list(names)] {
            lines.next().unwrap().unwrap();
            writeln!(stream, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
        }
    };
    let daemon = thread::spawn(move || {
        let mut seen = Vec::new();
        for names in [&["app"][..], &["app", "web"]] {
            give(names);
            match updates.recv().unwrap() {
                Message::Projects(_, list) => seen.push(list.projects.len()),
                other => panic!("nothing else is told: {other:?}"),
            }
        }
        drop(updates);
        give(&[]);
        seen
    });

    super::watch_projects(&access, &told);

    assert_eq!(daemon.join().unwrap(), [1, 2]);
}

fn say(stream: &mut UnixStream, response: &Response) {
    writeln!(stream, "{}", serde_json::to_string(response).unwrap()).unwrap();
}

/// The side of the daemon of the connection over which the projects are followed.
struct Daemon {
    stream: UnixStream,
    requests: Lines<BufReader<UnixStream>>,
}

impl Daemon {
    /// Takes the next connection and its handshake.
    fn accept(listener: &UnixListener) -> Self {
        let mut stream = accept(listener);
        let mut requests = BufReader::new(stream.try_clone().unwrap()).lines();
        requests.next().unwrap().unwrap();
        say(&mut stream, &welcome());
        Self { stream, requests }
    }

    #[track_caller]
    fn is_asked(&mut self, expected: &[Request]) {
        for expected in expected {
            let line = self.requests.next().unwrap().unwrap();
            assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), *expected);
        }
    }

    fn tells(&mut self, project: &str, news: Response) {
        let (project, news) = (name(project).name, Box::new(news));
        say(&mut self.stream, &Response::Followed { project, news });
    }
}

fn subscribe(project: &str, after: Option<u64>) -> Request {
    let project = name(project).name;
    Request::Subscribe { project, after }
}

fn snapshot(seq: u64) -> Response {
    let tasks = Vec::new();
    Response::Snapshot(Snapshot { seq, tasks })
}

fn event(seq: u64) -> Response {
    let Update::Message(Response::Event(mut event)) = to_state(1, TaskState::Running) else {
        panic!("it is an event");
    };
    event.seq = seq;
    Response::Event(event)
}

/// Lets `spaces` have the projects `names`, as the loop does.
fn fit(spaces: &mut Spaces, names: &[&str]) {
    let listed: Vec<_> = { names.iter() }
        .map(|name| (project(name), (*name).to_owned()))
        .collect();
    spaces.fit(MachineId::FIRST, &listed);
}

/// Follows the projects of `spaces` in a thread of its own, which is over once nobody listens.
fn follow(listener: &UnixListener, access: Access, spaces: &Spaces) -> Following {
    let follower = Follower::new(access.clone());
    follower.fit(spaces);
    let opening = thread::spawn(move || access.connect().unwrap());
    let daemon = Daemon::accept(listener);
    let first = opening.join().unwrap();
    let (sender, updates) = mpsc::channel();
    let thread = thread::spawn({
        let follower = follower.clone();
        move || follower.run(first, &sender)
    });
    Following {
        daemon,
        follower,
        updates,
        thread,
    }
}

struct Following {
    daemon: Daemon,
    follower: Follower,
    updates: Receiver<Message>,
    thread: JoinHandle<()>,
}

impl Following {
    /// The next update, with the number of its space.
    #[track_caller]
    fn hears(&self) -> (u64, Update) {
        match self.updates.recv_timeout(LONG).unwrap() {
            Message::Daemon(space, update) => (space, update),
            other => panic!("nothing else is told: {other:?}"),
        }
    }

    #[track_caller]
    fn hears_message(&self, space: u64, message: &Response) {
        let told = self.hears();
        let is_it = matches!(&told, (of, Update::Message(it)) if *of == space && it == message);
        assert!(is_it, "{told:?} instead of {message:?} for {space}");
    }

    #[track_caller]
    fn hears_of_the_loss(&self, space: u64) {
        let told = self.hears();
        let is_it = matches!(&told, (of, Update::Lost(_)) if *of == space);
        assert!(is_it, "{told:?}");
    }
}

#[test]
fn after_a_loss_each_project_goes_on_after_its_last_event_and_one_that_is_refused_begins_anew() {
    let (_home, listener, access) = silent_daemon();
    let mut spaces = Spaces::new(MachineId::FIRST);
    fit(&mut spaces, &["app", "web"]);
    let mut it = follow(&listener, access, &spaces);
    it.daemon
        .is_asked(&[subscribe("app", None), subscribe("web", None)]);
    for (project, space, news) in [
        ("app", 1, snapshot(4)),
        ("web", 2, snapshot(9)),
        ("app", 1, event(5)),
    ] {
        it.daemon.tells(project, news.clone());
        it.hears_message(space, &news);
    }

    it.daemon.stream.shutdown(Shutdown::Both).unwrap();
    it.hears_of_the_loss(1);
    it.hears_of_the_loss(2);
    it.daemon = Daemon::accept(&listener);
    it.daemon
        .is_asked(&[subscribe("app", Some(5)), subscribe("web", Some(9))]);

    let refusal = Response::error(ErrorCode::RequestFailed, "there is no event 9");
    it.daemon.tells("web", refusal.clone());
    it.hears_message(2, &refusal);
    thread::sleep(RETRY);
    it.follower.fit(&spaces);
    it.daemon.is_asked(&[subscribe("web", None)]);
    it.daemon.tells("app", event(6));
    it.hears_message(1, &event(6));
}

#[test]
fn a_project_that_comes_or_goes_is_all_that_the_daemon_hears_of() {
    let (_home, listener, access) = silent_daemon();
    let mut spaces = Spaces::new(MachineId::FIRST);
    fit(&mut spaces, &["app", "web"]);
    let mut it = follow(&listener, access, &spaces);
    it.daemon
        .is_asked(&[subscribe("app", None), subscribe("web", None)]);
    it.daemon.tells("web", snapshot(9));
    it.hears_message(2, &snapshot(9));

    fit(&mut spaces, &["app", "docs"]);
    it.follower.fit(&spaces);
    it.follower.fit(&spaces);
    let project = name("web").name;
    let unsubscribe = Request::Unsubscribe { project };
    it.daemon.is_asked(&[unsubscribe, subscribe("docs", None)]);
    it.daemon.tells("web", event(10));
    fit(&mut spaces, &["app", "docs", "web"]);
    it.follower.fit(&spaces);
    it.daemon.is_asked(&[subscribe("web", None)]);

    // The daemon told this before it was asked again.
    it.daemon.tells("web", event(11));
    it.daemon.tells("web", snapshot(11));
    it.hears_message(4, &snapshot(11));
}

#[test]
fn a_daemon_of_another_version_after_a_loss_is_told_to_every_project_and_ends_the_thread() {
    let (_home, listener, access) = silent_daemon();
    let mut spaces = Spaces::new(MachineId::FIRST);
    fit(&mut spaces, &["app", "web"]);
    let it = follow(&listener, access, &spaces);

    it.daemon.stream.shutdown(Shutdown::Both).unwrap();
    it.hears_of_the_loss(1);
    it.hears_of_the_loss(2);
    greet(accept(&listener), &of_another_version());

    for space in [1, 2] {
        let told = it.hears();
        assert!(
            matches!(&told, (of, Update::OtherVersion) if *of == space),
            "{told:?}"
        );
    }
    it.thread.join().unwrap();
}

#[test]
fn a_message_that_nobody_can_read_is_not_told_as_the_end_of_the_connection() {
    let (_home, listener, access) = silent_daemon();
    let connecting = thread::spawn({
        let access = access.clone();
        move || access.connect().unwrap()
    });
    let (mut stream, _) = listener.accept().unwrap();
    let welcome = serde_json::to_string(&welcome()).unwrap();
    writeln!(stream, "{welcome}\nnonsense").unwrap();
    let connection = connecting.join().unwrap();

    let (sender, _updates) = mpsc::channel();
    let why = Follower::new(access).read(connection, &sender).unwrap();

    assert!(why.starts_with("expected ident"), "{why}");
}

#[test]
fn a_request_to_another_machine_that_finds_no_daemon_names_the_machine() {
    let (_home, listener, local) = silent_daemon();
    let access = Access {
        machine: machine("build"),
        ..local
    };
    let failure = |answer: Option<Response>| {
        let came = connect(&access);
        let (stream, _) = listener.accept().unwrap();
        match answer {
            Some(answer) => greet(stream, &answer),
            None => drop(stream),
        }
        came.recv_timeout(LONG).unwrap().unwrap_err()
    };
    assert_eq!(failure(None), "no daemon runs on build");
    let other = "the nook on build has another version than this one; leave and open nook \
                 again";
    assert_eq!(failure(Some(of_another_version())), other);
    let hasty = Access {
        patience: Duration::ZERO,
        ..access
    };
    let late = hasty.connect().unwrap_err().to_string();
    assert_eq!(late, "the daemon on build does not answer");
}

#[test]
fn why_another_machine_is_lost_is_told_until_nobody_listens() {
    let (_home, listener, local) = silent_daemon();
    let access = Access {
        machine: machine("build"),
        ..local
    };
    let mut spaces = Spaces::new(MachineId::FIRST);
    fit(&mut spaces, &["app"]);
    let it = follow(&listener, access, &spaces);

    it.daemon.stream.shutdown(Shutdown::Both).unwrap();
    drop(accept(&listener));

    for expected in [
        "the connection ended",
        "no daemon runs there; open nook again to start it",
    ] {
        let told = it.hears();
        assert!(
            matches!(&told, (1, Update::Lost(why)) if why == expected),
            "{told:?}"
        );
    }
    drop((listener, it.updates));
    it.thread.join().unwrap();
}
