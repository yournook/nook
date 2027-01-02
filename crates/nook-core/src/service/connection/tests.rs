use std::future::pending;
use std::io::BufRead as _;
use std::os::fd::AsFd as _;
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io};

use nook_test_support::{TempHome, TestRepo};
use tokio::io::{
    AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf,
    WriteHalf, copy, duplex, sink, split,
};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{sleep, timeout};

use super::{Closed, Line, converse, read_line, serve};
use crate::records::store::EventStore;
use crate::records::store::fixture::created;
use crate::repository::project::ProjectName;
use crate::run::terminal::{TerminalSize, channel};
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{
    ErrorCode, MAX_LINE_BYTES, PROTOCOL_VERSION, Request, Response, SessionInput,
};
use crate::service::scheduler::Scheduler;
use crate::service::task_text::TaskText;
use crate::system::paths::NookDir;

async fn read_all(input: Vec<u8>) -> Vec<(Line, Vec<u8>)> {
    let mut reader = BufReader::new(input.as_slice());
    let mut buf = Vec::new();
    let mut lines = Vec::new();
    loop {
        let line = read_line(&mut reader, &mut buf).await.unwrap();
        lines.push((line, buf.clone()));
        if line == Line::Eof {
            return lines;
        }
    }
}

#[tokio::test]
async fn lines_are_split_at_newlines() {
    let lines = read_all(b"one\ntwo\n\nlast".to_vec()).await;

    assert_eq!(
        lines,
        [
            (Line::Complete, b"one".to_vec()),
            (Line::Complete, b"two".to_vec()),
            (Line::Complete, Vec::new()),
            (Line::Eof, b"last".to_vec()),
        ]
    );
}

#[tokio::test]
async fn a_line_of_exactly_the_limit_is_complete() {
    let mut input = vec![b'a'; MAX_LINE_BYTES];
    input.extend_from_slice(b"\nnext\n");

    let lines = read_all(input).await;

    assert_eq!(lines[0].0, Line::Complete);
    assert_eq!(lines[0].1.len(), MAX_LINE_BYTES);
    assert_eq!(lines[1], (Line::Complete, b"next".to_vec()));
}

#[tokio::test]
async fn a_line_over_the_limit_is_discarded_and_the_next_line_is_read() {
    let mut input = vec![b'a'; MAX_LINE_BYTES + 1];
    input.extend_from_slice(&vec![b'b'; 3 * MAX_LINE_BYTES]);
    input.extend_from_slice(b"\nnext\n");

    let lines = read_all(input).await;

    assert_eq!(lines[0].0, Line::TooLong);
    assert!(
        lines[0].1.len() <= MAX_LINE_BYTES + 1,
        "the reader must not buffer the whole line"
    );
    assert_eq!(lines[1], (Line::Complete, b"next".to_vec()));
    assert_eq!(lines[2].0, Line::Eof);
}

#[tokio::test]
async fn an_overlong_line_that_ends_the_input_ends_the_connection() {
    let lines = read_all(vec![b'a'; MAX_LINE_BYTES + 10]).await;

    assert_eq!(lines[0].0, Line::TooLong);
    assert_eq!(lines[1].0, Line::Eof);
}

/// It is as long as a message may be, and the client can have been cut off in it.
#[tokio::test]
async fn a_line_of_exactly_the_limit_that_has_no_end_is_dropped_like_a_shorter_one() {
    let lines = read_all(vec![b'a'; MAX_LINE_BYTES]).await;

    let read: Vec<Line> = lines.iter().map(|line| line.0).collect();
    assert_eq!(read, [Line::Eof]);
}

/// Otherwise one that pastes more than a busy program reads, and then goes, would count as somebody
/// who looks at the terminal.
#[tokio::test]
async fn a_client_that_leaves_is_gone_also_if_nobody_reads_what_it_typed_and_that_still_arrives() {
    let dir = TempHome::new();
    let (mut host, terminal) = channel();
    let (program, mut screen) = host.open_for_shell(&dir.path().join("recording")).unwrap();
    let line = SessionInput::Input {
        bytes: [vec![b'x'; 1000], vec![b'\n']].concat(),
    };
    let typed = [serde_json::to_vec(&line).unwrap(), vec![b'\n']].concat();
    let (client, ours) = duplex(64 * 1024);
    let (read, writer) = split(ours);
    let attachment = terminal.attach(TerminalSize::DEFAULT);
    let serving = async {
        let (mut reader, mut writer) = (BufReader::new(read), writer);
        converse(&mut reader, &mut writer, attachment, pending()).await
    };
    let pasting = async {
        let (read, mut write) = split(client);
        tokio::spawn(async move { copy(&mut { read }, &mut sink()).await });
        for _ in 0..100 {
            write.write_all(&typed).await.unwrap();
        }
        write.shutdown().await.unwrap();
    };
    let pasted = async { tokio::join!(serving, pasting).0 };
    let served = async {
        tokio::select! {
            served = pasted => served,
            never = screen.forever() => match never {},
        }
    };
    let served = timeout(Duration::from_secs(60), served).await;
    assert_eq!(served.expect("it is noticed").unwrap(), Closed::ByClient);
    assert_eq!(terminal.clients(), 0);
    assert!(terminal.is_typed());

    let program = fs::File::from(program.as_fd().try_clone_to_owned().unwrap());
    let reads = spawn_blocking(move || {
        let (mut lines, mut line) = (0, String::new());
        let mut program = std::io::BufReader::new(program);
        while lines < 100 {
            line.clear();
            lines += program.read_line(&mut line).unwrap().min(1);
        }
    });
    let arrives = async {
        tokio::select! {
            read = reads => read.unwrap(),
            never = screen.forever() => match never {},
        }
    };
    timeout(Duration::from_secs(60), arrives)
        .await
        .expect("all of it arrives");
    assert!(!terminal.is_typed());
}

async fn exchange(input: Vec<u8>) -> Vec<Response> {
    exchange_until_closed(input).await.0
}

async fn exchange_until_closed(input: Vec<u8>) -> (Vec<Response>, Closed) {
    let (client, server) = duplex(64 * 1024);
    let engine = Engine::idle();
    let serving = serve(server, Peer::own(), &engine);
    let talking = async {
        let (read, mut write) = tokio::io::split(client);
        let writing = async {
            write.write_all(&input).await.unwrap();
            write.shutdown().await.unwrap();
        };
        let reading = async {
            let mut out = String::new();
            BufReader::new(read).read_to_string(&mut out).await.unwrap();
            out
        };
        tokio::join!(writing, reading).1
    };
    let (result, out) = tokio::join!(serving, talking);
    let responses = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (responses, result.unwrap())
}

fn code(response: &Response) -> &ErrorCode {
    let Response::Error { code, .. } = response else {
        panic!("expected an error, got {response:?}");
    };
    code
}

#[tokio::test]
async fn every_line_gets_one_response_and_errors_keep_the_connection_open() {
    let mut input = Vec::new();
    input.extend_from_slice(b"not json\n");
    input.extend_from_slice(b"{\"type\":\"ping\"}\n");
    input.extend_from_slice(&vec![b'a'; MAX_LINE_BYTES + 1]);
    input.push(b'\n');
    input.extend_from_slice(
        format!("{{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n").as_bytes(),
    );
    input.extend_from_slice(b"{\"type\":\"ping\"}\n");

    let responses = exchange(input).await;

    assert_eq!(responses.len(), 5, "{responses:?}");
    assert_eq!(code(&responses[0]), &ErrorCode::InvalidJson);
    assert_eq!(code(&responses[1]), &ErrorCode::HandshakeRequired);
    assert_eq!(code(&responses[2]), &ErrorCode::LineTooLong);
    assert!(matches!(responses[3], Response::Welcome { .. }));
    assert_eq!(responses[4], Response::Pong);
}

#[tokio::test]
async fn the_connection_ends_right_after_a_mismatch_that_stops_the_daemon() {
    let mut input = Vec::new();
    input.extend_from_slice(
        format!(
            "{{\"type\":\"hello\",\"protocol\":{}}}\n",
            PROTOCOL_VERSION + 1
        )
        .as_bytes(),
    );
    input.extend_from_slice(b"{\"type\":\"ping\"}\n");

    let (responses, closed) = exchange_until_closed(input).await;

    assert_eq!(closed, Closed::ToStopDaemon);
    assert_eq!(responses.len(), 1, "{responses:?}");
    assert_eq!(
        code(&responses[0]),
        &ErrorCode::VersionMismatch {
            daemon_protocol: PROTOCOL_VERSION,
            client_protocol: PROTOCOL_VERSION + 1,
            active_tasks: 0,
        }
    );
}

#[tokio::test]
async fn a_subscription_before_the_handshake_is_refused_and_the_connection_goes_on() {
    let input = format!(
        "{{\"type\":\"subscribe\",\"project\":\"app\"}}\n\
         {{\"type\":\"hello\",\"protocol\":{PROTOCOL_VERSION}}}\n\
         {{\"type\":\"ping\"}}\n"
    );

    let (responses, closed) = exchange_until_closed(input.into_bytes()).await;

    assert_eq!(closed, Closed::ByClient);
    assert_eq!(responses.len(), 3, "{responses:?}");
    assert_eq!(code(&responses[0]), &ErrorCode::HandshakeRequired);
    assert!(matches!(responses[1], Response::Welcome { .. }));
    assert_eq!(responses[2], Response::Pong);
}

struct Client {
    home: TempHome,
    scheduler: Scheduler,
    engine: Arc<Engine>,
    requests: WriteHalf<DuplexStream>,
    messages: Lines<BufReader<ReadHalf<DuplexStream>>>,
    serving: JoinHandle<io::Result<Closed>>,
}

impl Client {
    async fn connect(projects: &[&str]) -> Self {
        let home = TempHome::new();
        for name in projects {
            let repo = TestRepo::init(home.path().join(name));
            home.register_project(name, repo.path());
        }
        let nook = NookDir::new(home.nook_dir());
        let environment = std::iter::empty::<(&str, &str)>().collect();
        let scheduler = Scheduler::new(nook, Arc::default(), environment);
        let engine = Arc::new(Engine::new(scheduler.clone()));
        let (client, server) = duplex(1024);
        let serving = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { serve(server, Peer::own(), &engine).await }
        });
        let (messages, requests) = split(client);
        let messages = BufReader::new(messages).lines();
        let mut client = Self {
            home,
            scheduler,
            engine,
            requests,
            messages,
            serving,
        };
        let protocol = PROTOCOL_VERSION;
        client.send(Request::Hello { protocol }).await;
        assert!(client.messages.next_line().await.unwrap().is_some());
        client
    }

    async fn send(&mut self, request: Request) {
        let line = serde_json::to_string(&request).unwrap() + "\n";
        self.requests.write_all(line.as_bytes()).await.unwrap();
    }

    async fn subscribe(&mut self, project: &str, after: Option<u64>) {
        let project = project.parse().unwrap();
        self.send(Request::Subscribe { project, after }).await;
    }

    async fn stop(&self, project: &str) {
        let project = project.parse().unwrap();
        let stopped = self.scheduler.stop_project(project, None, false).await;
        stopped.unwrap();
    }

    /// The messages until the daemon has nothing more to say. While the clock is paused, that is
    /// certain and takes no time.
    async fn told(&mut self) -> Vec<String> {
        let mut told = Vec::new();
        while let Ok(line) = timeout(Duration::from_secs(1), self.messages.next_line()).await {
            let message = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
            let Response::Followed { project, news } = message else {
                panic!("it is about no project: {message:?}");
            };
            let news = serde_json::to_value(news).unwrap();
            told.push(format!("{project} {}", news["type"].as_str().unwrap()));
        }
        told
    }
}

fn all_of(project: &str) -> [String; 9] {
    [
        "snapshot",
        "slots",
        "project_stop",
        "issue_sync",
        "project_base",
        "no_room",
        "open_terminals",
        "tasks_not_closed",
        "tasks_not_merged",
    ]
    .map(|news| format!("{project} {news}"))
}

#[tokio::test(start_paused = true)]
async fn following_one_project_more_or_less_changes_nothing_for_the_others() {
    let mut client = Client::connect(&["app", "web"]).await;
    client.subscribe("app", None).await;
    assert_eq!(client.told().await, all_of("app"));
    client.engine.all_answered().await;

    client.subscribe("web", None).await;
    assert_eq!(client.told().await, all_of("web"));
    client.stop("app").await;
    assert_eq!(client.told().await, ["app project_stop"]);

    let project = "web".parse().unwrap();
    client.send(Request::Unsubscribe { project }).await;
    client.stop("web").await;
    assert_eq!(client.told().await, Vec::<String>::new());
    client.subscribe("web", Some(0)).await;
    assert_eq!(client.told().await, all_of("web")[1..]);
    client.subscribe("app", None).await;
    assert_eq!(client.told().await, all_of("app"), "it begins again");

    client.send(Request::Ping).await;
    let ended = client.serving.await.unwrap();
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[tokio::test(start_paused = true)]
async fn a_project_that_is_refused_or_cannot_be_read_ends_only_itself() {
    let mut client = Client::connect(&["app", "broken"]).await;
    let nook = NookDir::new(client.home.nook_dir());
    let broken = "broken".parse().unwrap();
    drop(EventStore::create(&nook, &broken).unwrap());
    let database = rusqlite::Connection::open(nook.database(&broken)).unwrap();
    let event = "INSERT INTO events (task_id, kind, data, recorded_at) \
                 VALUES (1, 'from_the_future', '{}', 0)";
    database.execute(event, []).unwrap();

    client.subscribe("nobody", None).await;
    assert_eq!(client.told().await, ["nobody error"]);
    client.subscribe("app", Some(1)).await;
    assert_eq!(client.told().await, ["app error"], "there is no event 1");
    client.subscribe("app", None).await;
    assert_eq!(client.told().await, all_of("app"));
    for _ in 0..2 {
        client.subscribe("broken", Some(0)).await;
        assert_eq!(client.told().await, ["broken error"]);
    }
    client.stop("app").await;
    assert_eq!(client.told().await, ["app project_stop"]);

    client.requests.shutdown().await.unwrap();
    assert_eq!(client.serving.await.unwrap().unwrap(), Closed::ByClient);
}

#[tokio::test(start_paused = true)]
async fn a_project_with_many_events_takes_turns_with_the_others_while_the_client_is_slow() {
    let mut client = Client::connect(&["app", "web"]).await;
    let nook = NookDir::new(client.home.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    for number in 0..500 {
        let branch = format!("nook/{number}");
        store.create_task(|_| created(&branch)).unwrap();
    }
    client.subscribe("web", None).await;
    client.told().await;

    client.subscribe("app", Some(0)).await;
    sleep(Duration::from_secs(1)).await;
    client.stop("web").await;
    sleep(Duration::from_secs(1)).await;
    let told = client.told().await;

    // The daemon had read one batch that it writes and two that wait, and no more.
    let events = |told: &[String]| told.iter().filter(|it| *it == "app event").count();
    let other = told.iter().position(|it| it == "web project_stop").unwrap();
    assert_eq!((events(&told[..other]), events(&told)), (300, 500));
    let last = told.iter().rposition(|it| it == "app event");
    let slots = told.iter().position(|it| it == "app slots");
    assert!(last < slots, "the client knows everything with the slots");
}

#[tokio::test]
async fn a_text_comes_in_pieces_as_they_are_taken_and_the_connection_goes_on() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let nook = NookDir::new(home.nook_dir());
    let project: ProjectName = "app".parse().unwrap();
    home.register_project("app", repo.path());
    let mut store = EventStore::create(&nook, &project).unwrap();
    let task = store.create_task(|_| created("nook/1")).unwrap().id;
    let diff = nook.task_diff(&project, task);
    fs::create_dir_all(diff.parent().unwrap()).unwrap();
    fs::write(&diff, vec![b'x'; 3 * 256 * 1024]).unwrap();
    let environment = std::iter::empty::<(&str, &str)>().collect();
    let engine = Engine::new(Scheduler::new(nook, Arc::default(), environment));
    // Smaller than a piece, so the daemon cannot write one that the client has not taken.
    let (client, server) = duplex(1024);
    let talking = async {
        let (read, mut write) = tokio::io::split(client);
        let mut lines = BufReader::new(read).lines();
        let mut send = async |request: Request| {
            let line = serde_json::to_string(&request).unwrap() + "\n";
            write.write_all(line.as_bytes()).await.unwrap();
        };
        let mut next = async || {
            let line = lines.next_line().await.unwrap().unwrap();
            serde_json::from_str::<Response>(&line).unwrap()
        };
        let read = |text| Request::ReadText {
            project: project.clone(),
            task,
            text,
        };
        send(Request::Hello {
            protocol: PROTOCOL_VERSION,
        })
        .await;
        next().await;

        send(read(TaskText::Diff)).await;
        let mut lengths = Vec::new();
        loop {
            let Response::TaskText(piece) = next().await else {
                panic!("it is no piece of a text");
            };
            lengths.push(piece.bytes.len());
            if lengths.len() == 1 {
                engine.all_answered().await;
            }
            if piece.is_last {
                break;
            }
        }
        assert_eq!(lengths, [256 * 1024, 256 * 1024, 256 * 1024, 0]);

        let path = "a.txt".to_owned();
        send(read(TaskText::File { path })).await;
        assert_eq!(code(&next().await), &ErrorCode::RequestFailed);
        send(Request::Ping).await;
        assert_eq!(next().await, Response::Pong);
    };

    timeout(Duration::from_secs(30), async {
        tokio::select! {
            closed = serve(server, Peer::own(), &engine) => panic!("it ended: {closed:?}"),
            () = talking => {}
        }
    })
    .await
    .expect("the daemon should answer");
}
