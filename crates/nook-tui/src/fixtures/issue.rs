//! Issues of GitHub.

use nook_protocol::issue::{Issue, OpenIssue, OpenIssues};

/// The open issues of the pictures in `docs/terminal-ui-design.md`.
pub(crate) fn issues() -> OpenIssues {
    let login = "An attacker can try passwords as fast as the server answers.\n\n\
                 Limit the attempts per email address. The spec in docs/spec/auth.md says 5 attempts.";
    let all = [
        (
            63,
            "CSV files show broken characters in Excel",
            "bug",
            "Accented letters are unreadable when an exported CSV is opened in Excel.\n\
          Add a BOM, or let the user choose the encoding.",
        ),
        (
            61,
            "Search ignores accents",
            "bug",
            "Both spellings should find both names.",
        ),
        (
            60,
            "Send a receipt after a payment",
            "feature",
            "Customers ask for a receipt by email.",
        ),
        (
            58,
            "The sidebar jumps when a message arrives",
            "bug",
            "The list scrolls to the top.",
        ),
        (
            57,
            "Support login with a passkey",
            "feature",
            "Offer it next to the password.",
        ),
        (
            55,
            "Crash when the config file is empty",
            "bug",
            "The program stops at the start.",
        ),
        (52, "Login has no rate limit", "security", login),
        (
            49,
            "Export the customer list as CSV",
            "feature",
            "Names can contain commas.",
        ),
        (
            47,
            "Delete accounts that were never confirmed",
            "privacy",
            "After 30 days.",
        ),
    ];
    let issues = all.map(|(number, title, label, body)| OpenIssue {
        issue: Issue {
            number,
            url: format!("https://github.com/yournook/app/issues/{number}"),
            title: title.to_owned(),
            body: body.to_owned(),
        },
        labels: vec![label.to_owned()],
    });
    OpenIssues {
        issues: issues.to_vec(),
        has_more: false,
    }
}

/// The issue with `number` of [`issues`].
pub(crate) fn issue(number: u64) -> Issue {
    let mut all = issues().issues.into_iter().map(|open| open.issue);
    all.find(|issue| issue.number == number).unwrap()
}
