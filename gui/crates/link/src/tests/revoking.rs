use std::io::Read as _;

use super::*;
use crate::noise::greet;
use crate::words::FromDevice;

const SUBSCRIBE: &str = r#"{"type":"subscribe","project":"app"}"#;

#[test]
fn a_revoked_device_is_cut_off_in_the_middle_of_a_subscription() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host);
    let mut raw = Raw::new(&computer);
    raw.send(SUBSCRIBE);
    assert_eq!(fake.line(), SUBSCRIBE);

    host.revoke(host.devices()[0].id).unwrap();

    assert_eq!(count(&host), 0);
    assert!(raw.answer().is_none());
    assert_eq!(fake.next(), Got::End);
    assert_eq!(host.devices(), []);
    let error = computer.connect().unwrap_err();
    assert!(matches!(error, Error::NotAccepted { .. }), "{error}");
}

#[test]
fn a_revoked_device_loses_the_terminals_that_it_opened() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, _) = paired(&host);
    host.revoke(key.public()).unwrap();
    assert_eq!(fake.closed.try_recv(), Ok(Some(key.public().to_string())));
}

#[test]
fn all_devices_lose_the_terminals_that_they_opened_when_devices_are_turned_off() {
    let fake = Fake::new();
    let host = fake.host();
    paired(&host);
    host.stop().unwrap();
    assert_eq!(fake.closed.try_recv(), Ok(None));
    host.start().unwrap();
    fake.refuses.store(true, Ordering::Relaxed);
    let error = host.stop().unwrap_err();
    assert!(matches!(error, Error::TerminalsStay { .. }), "{error}");
    assert_eq!(host.state(), State::Off);
}

#[test]
fn a_device_is_removed_also_if_its_terminals_stay() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, _) = paired(&host);
    fake.refuses.store(true, Ordering::Relaxed);
    let error = host.revoke(key.public()).unwrap_err();
    assert!(matches!(error, Error::TerminalsStay { .. }), "{error}");
    assert_eq!(host.devices(), []);
}

#[test]
fn a_revoked_device_is_cut_off_in_the_middle_of_the_handshake() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host);
    let mut stream = tcp(&host);
    let (mut sealer, _) = greet(&stream, &key, &record.key, None, soon()).unwrap();

    host.revoke(key.public()).unwrap();

    // It can fail already, because the other side has closed.
    let _ = sealer.say(&stream, &FromDevice::Open);
    assert!(matches!(stream.read(&mut [0]), Ok(0) | Err(_)));
    let asked = fake.got.try_iter().collect::<Vec<_>>();
    let greets = |it: &Got| matches!(it, Got::Line(line) if line.contains("hello"));
    assert!(asked.iter().all(greets), "{asked:?}");
}

#[test]
fn turning_devices_off_closes_everything_and_on_again_lets_them_in() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host);
    let mut raw = Raw::new(&computer);
    let code = invitation(&host);

    host.stop().unwrap();

    assert_eq!((host.state(), count(&host)), (State::Off, 0));
    assert!(raw.answer().is_none());
    assert!(matches!(host.make_code(), Err(Error::Off)));
    let error = computer.connect().unwrap_err();
    assert!(matches!(error, Error::Unreachable { .. }), "{error}");

    host.start().unwrap();
    Raw::new(&computer);
    assert!(pair(&code, &PrivateKey::generate().unwrap(), "x").is_err());
}
