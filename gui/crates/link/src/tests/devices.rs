use std::collections::BTreeSet;

use nook_protocol::protocol::samples::features;
use serde_json::Value;

use super::*;

/// Each on a connection of its own, because some take it over.
#[test]
fn a_paired_device_can_do_all_but_what_the_computer_itself_does_and_another_one_nothing() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host);
    let computer = RemoteComputer::new(key, record.clone(), |_| {});
    let samples = { features().into_iter() }.flat_map(|(_, samples)| samples.requests);
    let (mut passed, mut refused) = (BTreeSet::new(), BTreeSet::new());
    for request in samples {
        let sent = serde_json::to_value(&request).unwrap();
        let name = sent["type"].as_str().unwrap().to_owned();
        if name == "hello" {
            continue;
        }
        let mut raw = Raw::new(&computer);
        raw.send(&sent.to_string());
        if matches!(
            name.as_str(),
            "hear_agent" | "restart_daemon" | "close_terminals_of_devices"
        ) {
            let answer = raw.answer();
            let is_refusal = matches!(
                answer,
                Some(Response::Error {
                    code: ErrorCode::RequestFailed,
                    ..
                })
            );
            assert!(is_refusal, "{answer:?}");
            refused.insert(name);
        } else {
            let mut sent = sent.clone();
            if name == "open_terminal" {
                // Whatever the device says about itself.
                sent["device"] = host.devices()[0].id.to_string().into();
            }
            let got: Value = serde_json::from_str(&fake.line()).unwrap();
            assert_eq!(got, sent);
            passed.insert(name);
        }
        drop(raw);
        assert_eq!(fake.next(), Got::End, "{sent}");
    }
    let all: BTreeSet<_> = { Request::types().iter() }
        .map(|it| (*it).to_owned())
        .filter(|it| it != "hello")
        .collect();
    assert_eq!(&passed | &refused, all, "every request has an example");

    let stranger = PrivateKey::generate().unwrap();
    let stranger = RemoteComputer::new(stranger, record, |_| {});
    assert!(matches!(stranger.connect(), Err(Error::NotAccepted { .. })));
    host.revoke(host.devices()[0].id).unwrap();
    assert!(matches!(computer.connect(), Err(Error::NotAccepted { .. })));
    let asked = fake.got.try_iter().collect::<Vec<_>>();
    let greets = |it: &Got| matches!(it, Got::Line(line) if line.contains("hello"));
    assert!(asked.iter().all(greets), "{asked:?}");
}

#[test]
fn a_device_hears_each_time_what_the_person_has_chosen_by_then() {
    use nook_client::ui_settings::{InUse, Interface, Look};

    let fake = Fake::new();
    let host = fake.host();
    let computer = remote(&host);
    let heard = || {
        computer.connect().unwrap();
        computer.chosen()
    };
    assert_eq!(heard(), None);
    for motion in [true, false] {
        let look = Look::Text(format!("[screen]\nmotion = {motion}"));
        let chosen = Chosen::of(&InUse::begin(&look, Interface::App).0);
        host.tell(chosen.clone());
        assert_eq!(heard(), Some(chosen));
    }
}
