//! A conversation of a device with an agent.

use std::sync::Arc;

use nook_app_model::open::Carrier as _;
use nook_app_model::talk::{Talk, Whom};
use nook_app_model::{Follow, Machine, MachineId, TaskKey};
use nook_protocol::protocol::SessionInput;
use nook_protocol::task::TaskId;
use nook_protocol::terminal::TerminalSize;

use super::*;
use crate::carried::Carried;

/// The app on a device, which looks whenever something has changed.
struct App {
    talk: Talk,
    _machine: Arc<Machine>,
    changed: Receiver<()>,
}

impl App {
    fn new(computer: RemoteComputer) -> Self {
        let id = MachineId("studio".to_owned());
        let (tell, changed) = mpsc::channel();
        let hears = move || {
            // Nobody listens at the end of a test.
            let _ = tell.send(());
        };
        let follow = Follow::default();
        let way = Arc::new(computer);
        let machine = Machine::follow(id.clone(), "Studio", way, follow, hears.clone());
        let machine = Arc::new(machine);
        let key = TaskKey {
            machine: id,
            project: "app".parse().unwrap(),
            task: TaskId::new(1).unwrap(),
        };
        let talk = Talk::open(Arc::clone(&machine), Whom::Task(key), hears);
        talk.set_room(TerminalSize::DEFAULT);
        Self {
            talk,
            _machine: machine,
            changed,
        }
    }

    fn until(&self, is_so: impl Fn(&nook_app_model::talk::Stand) -> bool) {
        let deadline = soon();
        while !is_so(&self.talk.stand()) {
            let left = deadline.saturating_duration_since(Instant::now());
            self.changed.recv_timeout(left).expect("it changes in time");
        }
    }
}

/// What was typed, up to an enter.
fn typed(fake: &Fake) -> String {
    let (mut all, deadline) = (String::new(), soon());
    while !all.ends_with('\r') {
        assert!(Instant::now() < deadline, "no enter after {all:?}");
        if let Got::Line(line) = fake.next()
            && let Ok(SessionInput::Input { bytes }) = serde_json::from_str(&line)
        {
            all.push_str(&String::from_utf8(bytes).unwrap());
        }
    }
    all
}

#[test]
fn what_was_typed_arrives_once_also_if_the_network_is_gone_and_back() {
    let fake = Fake::new();
    let host = fake.host();
    let app = App::new(remote(&host));
    app.until(|stand| stand.can_type);
    assert!(app.talk.send_text("one"));
    assert_eq!(typed(&fake), "one\r");

    host.stop().unwrap();
    app.until(|stand| stand.why.is_some());
    assert!(!app.talk.send_text("two"));
    host.start().unwrap();
    app.until(|stand| stand.can_type);

    assert!(app.talk.send_text("three"));
    assert_eq!(typed(&fake), "three\r");
}

#[test]
fn a_removed_device_has_its_conversation_ended_at_once() {
    let fake = Fake::new();
    let host = fake.host();
    let app = App::new(remote(&host));
    app.until(|stand| stand.can_type);

    host.revoke(host.devices()[0].id).unwrap();

    assert_eq!(count(&host), 0);
    app.until(|stand| !stand.can_type && stand.why.is_some());
    assert!(!app.talk.send_text("rm"));
    while fake.next() != Got::End {}
}

/// Connected with a side that reads only when the test does.
fn carried() -> (Carried, UnixStream, TcpStream) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let computer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let other = listener.accept().unwrap().0;
    let (ours, app) = UnixStream::pair().unwrap();
    let carried = Carried {
        ends: Arc::new((ours, computer)),
        in_hand: Arc::default(),
    };
    (carried, app, other)
}

#[test]
fn what_waits_on_the_device_has_not_arrived() {
    let (carried, mut app, _other) = carried();
    assert!(carried.has_all());
    app.write_all(b"ls").unwrap();
    assert!(!carried.has_all());
    std::io::Read::read_exact(&mut &carried.ends.0, &mut [0; 2]).unwrap();
    let in_hand = carried.in_hand.lock().unwrap();
    assert!(!carried.has_all());
    drop(in_hand);
    assert!(carried.has_all());
}

#[cfg(target_vendor = "apple")]
#[test]
fn what_the_network_has_not_delivered_has_not_arrived() {
    let (carried, _app, other) = carried();
    let mut computer = &carried.ends.1;
    // More than what the other side takes without reading.
    computer.set_nonblocking(true).unwrap();
    while computer.write(&[0; 8 * 1024]).is_ok() {}
    assert!(!carried.has_all());

    // What is left is thrown away, and not delivered.
    drop(other);
    let deadline = soon();
    while computer.peer_addr().is_ok() {
        let _ = computer.write(&[0]);
        assert!(Instant::now() < deadline);
    }
    assert!(!carried.has_all());
}
