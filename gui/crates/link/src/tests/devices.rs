use std::collections::BTreeSet;

use nook_protocol::protocol::samples::features;
use serde_json::Value;

use super::*;
use crate::words::{FromComputer, Rights};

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
        if matches!(name.as_str(), "hear_agent" | "restart_daemon") {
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
    assert!(fake.got.try_recv().is_err(), "the daemon was not asked");
}

/// An app from when each device had rights reads them from the code and from every answer.
#[test]
fn an_earlier_app_reads_that_it_may_do_everything() {
    let said = FromComputer::Opened {
        name: "My Mac".to_owned(),
        rights: Rights::Everything,
        hosts: Vec::new(),
    };
    let said = serde_json::to_value(said).unwrap();
    let expected = r#"{"opened":{"name":"My Mac","rights":"everything","hosts":[]}}"#;
    assert_eq!(said, serde_json::from_str::<Value>(expected).unwrap());

    let earlier = r#"{"paired":{"name":"My Mac","rights":"decide"}}"#;
    let heard = serde_json::from_str(earlier).unwrap();
    assert!(matches!(heard, FromComputer::Paired { name, .. } if name == "My Mac"));
}

#[test]
fn a_device_that_was_kept_with_rights_is_still_paired_and_they_are_dropped() {
    let fake = Fake::new();
    let host = fake.host();
    let (key, record) = paired(&host);
    drop(host);
    let file = fake.files().join("devices.json");
    let mut kept: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    kept["devices"][0]["rights"] = "look".into();
    fs::write(&file, kept.to_string()).unwrap();
    let mut record = serde_json::to_value(record).unwrap();
    record["rights"] = "look".into();

    let host = fake.open().unwrap();
    let record = serde_json::from_value(record).unwrap();
    let mut raw = Raw::new(&RemoteComputer::new(key, record, |_| {}));
    let start = r#"{"type":"start_project","project":"app"}"#;
    raw.send(start);

    assert_eq!(fake.line(), start);
    host.rename(host.devices()[0].id, "Pad").unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains("rights"));
}
