use super::depends_on;

/// The issues as `#12` or `owner/name#12`.
fn found(body: &str) -> Vec<String> {
    let found = depends_on(body, "yournook/app").into_iter();
    found
        .map(|issue| format!("{}#{}", issue.repository.unwrap_or_default(), issue.number))
        .collect()
}

#[test]
fn every_way_to_name_an_issue_is_read() {
    for (body, expected) in [
        ("Depends on #12", &["#12"][..]),
        (
            "Fix it.\r\n\r\n**Depends on:** #12, #13\r\n",
            &["#12", "#13"],
        ),
        ("- __depends on__: #12.\nDEPENDS ON #13", &["#12", "#13"]),
        ("### Depends on\n#12", &[]),
        ("Depends on #12 and #12", &["#12"]),
        ("Depends on YourNook/App#12 (#13)", &["#12", "#13"]),
        ("Depends on yournook/other#12", &["yournook/other#12"]),
        (
            "Depends on https://github.com/yournook/app/issues/12#issuecomment-3",
            &["#12"],
        ),
        (
            "* Depends on [the login](https://github.com/yournook/other/issues/12)",
            &["yournook/other#12"],
        ),
    ] {
        assert_eq!(found(body), expected, "{body}");
    }
}

#[test]
fn what_only_looks_like_it_is_left_out() {
    for body in [
        "",
        "It depends on #12",
        "Needed by: #12",
        "Depends only #12",
        "Depends onto #12",
        "Depends on nothing",
        "Depends on #x, #, a#12, and #12a",
        "Depends on https://example.com/yournook/app/issues/12",
        "Depends on https://github.com/yournook/app/pull/12",
        "> Depends on #12",
        "Hängt von #12 ab",
    ] {
        assert_eq!(found(body), Vec::<String>::new(), "{body}");
    }
}
