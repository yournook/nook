use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::sync::mpsc::channel;
use std::time::Duration;

use nook_protocol::paths::NookDir;
use nook_protocol::protocol::PROTOCOL_VERSION;
use nook_test_support::TempHome;

use super::*;

/// Long enough for every machine. A test that passes does not wait for it.
const LONG: Duration = Duration::from_secs(60);

/// Takes one trial, and says that it is over once the client has stopped it.
fn serve(listener: &UnixListener) {
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(LONG)).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut answer = |response: &Response| {
        let line = serde_json::to_string(response).unwrap();
        writeln!(writer, "{line}").unwrap();
    };
    let mut requests = BufReader::new(stream).lines();
    requests.next().unwrap().unwrap();
    answer(&Response::Welcome {
        protocol: PROTOCOL_VERSION,
        version: "0.0.0".to_owned(),
    });
    requests.next().unwrap().unwrap();
    assert!(requests.next().is_none(), "the client stops it");
    let left = Vec::new();
    let is_stopped = true;
    answer(&Response::Trial(TrialProgress::Over { is_stopped, left }));
}

#[test]
fn a_trial_that_was_stopped_before_the_daemon_took_it_is_stopped_all_the_same() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    std::fs::create_dir_all(home.nook_dir()).unwrap();
    let listener = UnixListener::bind(nook.socket()).unwrap();
    let daemon = thread::spawn(move || serve(&listener));
    let (sender, updates) = channel();
    let mut trials = Trials::new(Access::new(nook), sender);

    trials.run(Command::Start {
        number: 7,
        folder: home.path().to_owned(),
    });
    trials.run(Command::Stop);
    let Message::TrialStarted(number, stopper) = updates.recv_timeout(LONG).unwrap() else {
        panic!("the trial did not start");
    };
    trials.started(number, stopper);

    let Message::Trial(7, Ok(progress)) = updates.recv_timeout(LONG).unwrap() else {
        panic!("the trial did not end");
    };
    assert!(matches!(progress, TrialProgress::Over { .. }));
    daemon.join().unwrap();
}
