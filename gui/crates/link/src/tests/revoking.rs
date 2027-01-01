use std::io::Read as _;

use super::*;
use crate::noise::greet;
use crate::words::FromDevice;

const SUBSCRIBE: &str = r#"{"type":"subscribe","project":"app"}"#;

#[test]
fn a_revoked_device_is_cut_off_in_the_middle_of_a_subscription() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host, Rights::Everything);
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
fn a_revoked_device_is_cut_off_in_the_middle_of_the_handshake() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host, Rights::Everything);
    let mut stream = tcp(&host);
    let (mut sealer, _) = greet(&stream, &key, &record.key, None, soon()).unwrap();

    host.revoke(key.public()).unwrap();

    // It can fail already, because the other side has closed.
    let _ = sealer.say(&stream, &FromDevice::Open);
    assert!(matches!(stream.read(&mut [0]), Ok(0) | Err(_)));
    assert!(fake.got.try_recv().is_err(), "the daemon was not asked");
}

#[test]
fn other_rights_hold_at_once_and_the_device_learns_them() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host, Rights::Everything);
    let (tell, told) = mpsc::channel();
    let computer = RemoteComputer::new(key, record, move |now| tell.send(now.clone()).unwrap());
    let mut raw = Raw::new(&computer);
    let start = r#"{"type":"start_project","project":"app"}"#;
    raw.send(start);
    assert_eq!(fake.line(), start);

    host.set_rights(host.devices()[0].id, Rights::Look).unwrap();

    assert!(raw.answer().is_none());
    assert_eq!(fake.next(), Got::End);
    let mut raw = Raw::new(&computer);
    assert_eq!(told.recv().unwrap().rights, Rights::Look);
    assert_eq!(computer.rights(), Rights::Look);
    raw.send(start);
    assert!(is_refused(raw.answer()));
    raw.send(r#"{"type":"ping"}"#);
    assert_eq!(raw.answer(), Some(Response::Pong));
    assert_eq!(fake.line(), r#"{"type":"ping"}"#);
}

#[test]
fn turning_devices_off_closes_everything_and_on_again_lets_them_in() {
    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host, Rights::Look);
    let mut raw = Raw::new(&computer);
    let code = invitation(&host, Rights::Look);

    host.stop().unwrap();

    assert_eq!((host.state(), count(&host)), (State::Off, 0));
    assert!(raw.answer().is_none());
    assert!(matches!(host.make_code(Rights::Look), Err(Error::Off)));
    let error = computer.connect().unwrap_err();
    assert!(matches!(error, Error::Unreachable { .. }), "{error}");

    host.start().unwrap();
    Raw::new(&computer);
    assert!(pair(&code, &PrivateKey::generate().unwrap(), "x").is_err());
}
