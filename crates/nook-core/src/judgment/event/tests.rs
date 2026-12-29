use super::{
    ChangedRepository, MovedTest, Place, RefChange, Signal, SignalKind, SignalsFound, Subject,
};
use crate::store::fixture::{Fixture, created};

#[test]
fn signals_are_stored_with_stable_names() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let signal = |subject| Signal {
        kind: SignalKind::NothingChanged,
        subject,
        detail: "look".to_owned(),
    };
    let file = |line| Subject::File {
        path: "a.rs".to_owned(),
        line,
    };
    let place = |path: &str, line| Place {
        path: path.to_owned(),
        line,
    };
    let moved = MovedTest {
        name: "adds".to_owned(),
        from: place("a.rs", 7),
        to: place("b.rs", 2),
    };
    let found = SignalsFound {
        signals: vec![
            signal(None),
            signal(Some(file(None))),
            signal(Some(file(Some(7)))),
            signal(Some(Subject::MovedTests { tests: vec![moved] })),
            signal(Some(Subject::Check {
                name: "test".to_owned(),
            })),
            signal(Some(Subject::Ref {
                name: "refs/heads/main".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            })),
            signal(Some(Subject::Refs {
                refs: vec![RefChange {
                    name: "refs/tags/v1".to_owned(),
                    old: None,
                    new: Some("ba5e".to_owned()),
                }],
            })),
            signal(Some(Subject::Note { run: 2 })),
            signal(Some(Subject::Agent { run: 2 })),
            signal(Some(Subject::Repository(ChangedRepository {
                run: 2,
                project: "api-k3x9".parse().unwrap(),
                label: "api".to_owned(),
                changed: vec!["config a.b".to_owned()],
                more: 0,
                is_complete: false,
            }))),
        ],
    };
    store.record_signals(id, found).unwrap();
    let (kind, data): (String, String) = store
        .conn()
        .query_row("SELECT kind, data FROM events WHERE seq = 2", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    assert_eq!(kind, "signals_found");
    let signal = |subject: serde_json::Value| {
        serde_json::json!({
            "kind": "nothing_changed",
            "subject": subject,
            "detail": "look",
        })
    };
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&data).unwrap(),
        serde_json::json!({ "signals": [
            { "kind": "nothing_changed", "detail": "look" },
            signal(serde_json::json!({ "type": "file", "path": "a.rs" })),
            signal(serde_json::json!({ "type": "file", "path": "a.rs", "line": 7 })),
            signal(serde_json::json!({ "type": "moved_tests", "tests": [{
                "name": "adds",
                "from": { "path": "a.rs", "line": 7 },
                "to": { "path": "b.rs", "line": 2 },
            }] })),
            signal(serde_json::json!({ "type": "check", "name": "test" })),
            signal(serde_json::json!({
                "type": "ref", "name": "refs/heads/main", "old": "ba5e", "new": null,
            })),
            signal(serde_json::json!({ "type": "refs", "refs": [
                { "name": "refs/tags/v1", "old": null, "new": "ba5e" },
            ] })),
            signal(serde_json::json!({ "type": "note", "run": 2 })),
            signal(serde_json::json!({ "type": "agent", "run": 2 })),
            signal(serde_json::json!({
                "type": "repository", "run": 2, "project": "api-k3x9", "label": "api",
                "changed": ["config a.b"], "more": 0, "is_complete": false,
            })),
        ] })
    );
}
