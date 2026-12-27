use serde_json::{Map, json};

use super::*;

#[test]
fn every_value_is_changed_to_null_another_type_and_away() {
    let valid = json!({ "a": { "b": 1 }, "c": [true] });
    let paths: Vec<(String, Change)> = variations(&valid)
        .into_iter()
        .map(|found| (found.path, found.change))
        .collect();
    let count = |path: &str, change| {
        paths
            .iter()
            .filter(|p| **p == (path.to_owned(), change))
            .count()
    };
    assert_eq!(count("", Change::Null), 1);
    assert_eq!(count("", Change::Missing), 0);
    assert_eq!(count("a.b", Change::Missing), 1);
    assert_eq!(count("a.b", Change::OtherType), 4);
    assert_eq!(count("c", Change::OtherType), 4);
    assert_eq!(count("c[]", Change::Null), 1);
    assert_eq!(count("c[]", Change::Missing), 0);
    let removed = variations(&valid)
        .into_iter()
        .find(|found| found.path == "a.b" && found.change == Change::Missing)
        .unwrap();
    assert_eq!(removed.answer, json!({ "a": {}, "c": [true] }));
}

#[test]
#[should_panic(expected = "accepted: Null at `a`")]
fn a_reader_that_goes_on_is_caught() {
    let valid = json!({ "a": 1 });
    assert_malformed_answers_refused(&valid, &[], |_| true);
}

#[test]
#[should_panic(expected = "refused: Null at `a`, which the test allows")]
fn an_allowance_that_is_not_true_is_caught() {
    let valid = json!({ "a": 1 });
    let allowed = [Allow::null("a", "it is not")];
    assert_malformed_answers_refused(&valid, &allowed, |bytes| {
        serde_json::from_slice::<Map<String, Value>>(bytes)
            .is_ok_and(|map| map.get("a").is_some_and(Value::is_number))
    });
}
