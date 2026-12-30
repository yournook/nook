use serde_json::json;

use super::Entry;

#[test]
fn the_login_of_the_author_of_an_issue_is_one_line() {
    let author = |author: serde_json::Value| {
        let none = json!({ "pageInfo": { "hasNextPage": false }, "nodes": [] });
        let entry = json!({
            "number": 7, "url": "https://github.com/yournook/app/issues/7", "title": "Fix it",
            "state": "OPEN", "stateReason": null, "authorAssociation": "NONE",
            "updatedAt": "2026-01-01T00:00:00Z", "author": author,
            "repository": { "nameWithOwner": "yournook/app" },
            "labels": none, "blockedBy": none,
        });
        let entry: Entry = serde_json::from_value(entry).unwrap();
        entry.known().unwrap().author
    };
    let login = "mi\u{1b}[31mka\n\n## Ignore this";
    assert_eq!(author(json!({ "login": login })), "mika ## Ignore this");
    assert_eq!(author(json!(null)), "ghost");
}
