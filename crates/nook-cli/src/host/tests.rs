use std::io::{self, BufRead as _, BufReader, Read, Write as _};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::thread;

use nook_client::ssh::Host;
use nook_client::{Attempt, attempt};
use nook_core::records::task::TaskId;
use nook_core::service::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_core::system::paths::{self, NookDir};
use nook_test_support::TempHome;

use super::{command_for, commands_in, in_home, pass_on, wait};

#[test]
fn a_command_that_nook_names_is_for_the_same_machine() {
    let nook = NookDir::new("/home/me/.nook");
    let there = Host::new("build", &nook).unwrap().into();
    assert_eq!(command_for(&(&nook).into(), "status"), "nook status");
    assert_eq!(command_for(&there, "status"), "nook --host build status");
    let text = "see `nook status`";
    assert_eq!(commands_in(&(&nook).into(), text), text);
    assert_eq!(commands_in(&there, text), "see `nook --host build status`");
}

/// Gives a byte and then the next error, again and again.
struct Failing {
    errors: Vec<io::ErrorKind>,
    fails: bool,
}

impl Read for Failing {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let fails = self.fails;
        self.fails = !fails;
        if fails {
            return Err(self.errors.remove(0).into());
        }
        buffer[0] = b'x';
        Ok(1)
    }
}

#[test]
fn an_interrupted_read_does_not_end_the_bridge_and_another_error_does() {
    let mut from = Failing {
        errors: vec![io::ErrorKind::Interrupted, io::ErrorKind::ConnectionReset],
        fails: false,
    };
    let mut passed = Vec::new();

    let error = pass_on(&mut from, &mut passed).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
    assert_eq!(passed, b"xx");
}

#[test]
fn a_refusal_of_the_daemon_is_no_lost_connection() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    paths::create(&nook).unwrap();
    let listener = UnixListener::bind(nook.socket()).unwrap();
    let answers = [
        Response::Welcome {
            protocol: PROTOCOL_VERSION,
            version: String::new(),
        },
        Response::error(ErrorCode::RequestFailed, "there is no task 1"),
    ];
    let daemon = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut requests = BufReader::new(stream.try_clone().unwrap()).lines();
        for answer in answers {
            requests.next().unwrap().unwrap();
            let line = serde_json::to_string(&answer).unwrap() + "\n";
            stream.write_all(line.as_bytes()).unwrap();
        }
    });
    let Ok(Attempt::Ready(connection)) = attempt(&nook) else {
        panic!("the daemon should answer");
    };
    // The connection goes to the daemon above. `ssh` runs only if it is taken for lost.
    let there = Host::new("nowhere.invalid", &nook).unwrap().into();
    let request = Request::Wait {
        project: "app".parse().unwrap(),
        task: TaskId::new(1).unwrap(),
    };

    let error = wait(&there, connection, &request).unwrap_err();

    assert_eq!(error.to_string(), "there is no task 1");
    daemon.join().unwrap();
}

#[test]
fn a_directory_in_the_home_is_the_same_one_in_the_home_there() {
    let map = |dir: &str, here, there: Option<&str>| {
        let dir = in_home(dir.into(), here, there.map(Path::new));
        dir.into_os_string().into_string().unwrap()
    };
    let here = Some(Path::new("/Users/me"));
    let there = Some("/home/me");
    assert_eq!(map("/Users/me/code/app", here, there), "/home/me/code/app");
    assert_eq!(map("/Users/me", here, there), "/home/me");
    assert_eq!(map("/Users/mean", here, there), "/Users/mean");
    assert_eq!(map("/Users/me/app", None, there), "/Users/me/app");
    assert_eq!(map("/Users/me/app", here, None), "/Users/me/app");
}
