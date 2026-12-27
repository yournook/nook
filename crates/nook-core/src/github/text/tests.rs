use serde_json::{Value, json};

use super::*;

#[derive(Deserialize)]
struct Read {
    #[serde(deserialize_with = "name")]
    name: String,
    #[serde(deserialize_with = "exact")]
    exact: String,
    #[serde(deserialize_with = "address")]
    address: Option<String>,
}

#[derive(Deserialize)]
struct Nullable {
    #[serde(deserialize_with = "some_name")]
    name: Option<String>,
    #[serde(deserialize_with = "some_exact")]
    exact: Option<String>,
    #[serde(deserialize_with = "some_files")]
    files: Option<Vec<String>>,
}

fn read(name: &str, exact: &str, address: &Value) -> Read {
    let value = json!({ "name": name, "exact": exact, "address": address });
    serde_json::from_value(value).unwrap()
}

#[test]
fn a_name_is_one_line_and_not_too_long_and_a_branch_or_file_keeps_the_rest() {
    let raw = format!(" a  b\n\t\u{1b}[31mc\u{2029}{}", "d".repeat(300));
    let found = read(&raw, &raw, &Value::Null);
    assert_eq!(found.name, format!("a b c {}", "d".repeat(194)));
    assert_eq!(found.exact, format!(" a  b \tc {}", "d".repeat(300)));
    // Also what is read back from the events, and it changes nothing that it gave before.
    let again = read(&found.name, &found.exact, &Value::Null);
    assert_eq!((again.name, again.exact), (found.name, found.exact));
    // The cut leaves no blank at the end, which the next reading would take away.
    let cut_at_a_blank = format!("{} b", "a".repeat(199));
    let found = read(&cut_at_a_blank, "a", &Value::Null);
    assert_eq!(found.name, "a".repeat(199));
}

#[test]
fn a_field_that_can_be_null_is_read_the_same_way() {
    let read = |value: Value| serde_json::from_value::<Nullable>(value).unwrap();
    let raw = "a\n\n\u{1b}[31mb";
    let found = read(json!({ "name": raw, "exact": raw, "files": [raw, "\n"] }));
    assert_eq!(found.name.as_deref(), Some("a b"));
    assert_eq!(found.exact.as_deref(), Some("a  b"));
    assert_eq!(found.files.unwrap(), ["a  b", "(no name)"]);
    let found = read(json!({ "name": null, "exact": null, "files": null }));
    assert_eq!((found.name, found.exact, found.files), (None, None, None));
}

#[test]
fn what_shows_nothing_has_no_name() {
    for raw in [
        "",
        " ",
        "\n\t",
        "\u{1b}[31m",
        "\u{200b}\u{feff}",
        "\u{3164} ",
    ] {
        let found = read(raw, raw, &Value::Null);
        assert_eq!(found.name, "(no name)", "{raw:?}");
        assert_eq!(found.exact, "(no name)", "{raw:?}");
    }
    // One character that shows is enough.
    let found = read("\u{200b}a", "\u{200b}a", &Value::Null);
    assert_eq!(found.name, "\u{200b}a");
    assert_eq!(found.exact, "\u{200b}a");
}

#[test]
fn an_address_has_no_blanks() {
    let address = |raw: &str| read("a", "a", &json!(raw)).address;
    assert_eq!(
        address("https://ci.example/a b\n\u{1b}[2Jc").as_deref(),
        Some("https://ci.example/abc")
    );
    assert_eq!(address(""), None);
    assert_eq!(address(" \n"), None);
    assert_eq!(read("a", "a", &Value::Null).address, None);
}

#[test]
fn a_field_that_is_missing_is_refused() {
    let missing = json!({ "name": "a", "exact": "a" });
    let error = serde_json::from_value::<Read>(missing).err().unwrap();
    assert!(error.to_string().contains("address"), "{error}");
}
