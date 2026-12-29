//! The open issues as a lead reads them, and who may write to the repository.

use std::fs;

use serde_json::{Value, json};

use super::FakeGitHub;

/// How many issues GitHub gives a lead on a page.
const PAGE: usize = 50;

/// An issue for [`FakeGitHub::set_counted_issues`]. What happened to it has the second of that.
#[derive(Debug, Clone, Copy)]
pub struct CountedIssue {
    /// Its number.
    pub number: u64,
    /// `owner/name` of its repository, which is another one if it was moved.
    pub repository: &'static str,
    /// Its title.
    pub title: &'static str,
    /// Its text.
    pub body: &'static str,
    /// Whether it is open.
    pub is_open: bool,
    /// Who wrote it and what they are to the repository. `None` is somebody whose account was
    /// deleted.
    pub author: Option<(&'static str, &'static str)>,
    /// When its text was changed last.
    pub edited: Option<u8>,
    /// When its title was changed last.
    pub renamed: Option<u8>,
    /// The labels that it has.
    pub labels: &'static [&'static str],
    /// The labels that were put on it, by whom, and when.
    pub labeled: &'static [(&'static str, Option<&'static str>, u8)],
    /// The issues of the same repository that block it, and whether they are open.
    pub blocked_by: &'static [(u64, bool)],
}

impl CountedIssue {
    /// The open issue `number` of `yournook/app`, which the member `noor` wrote.
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self {
            number,
            repository: "yournook/app",
            title: "Fix it",
            body: "It is broken.",
            is_open: true,
            author: Some(("noor", "MEMBER")),
            edited: None,
            renamed: None,
            labels: &[],
            labeled: &[],
            blocked_by: &[],
        }
    }

    /// The JSON that GitHub sends for it.
    #[must_use]
    pub fn json(&self) -> Value {
        let at = |second: u8| format!("2026-01-01T00:00:{second:02}Z");
        let state = |is_open| if is_open { "OPEN" } else { "CLOSED" };
        let repository = json!({ "nameWithOwner": self.repository });
        let labels = self.labels.iter().map(|name| json!({ "name": name }));
        let labeled = self.labeled.iter().map(|(name, by, second)| {
            let actor = by.map(|login| json!({ "login": login }));
            json!({
                "__typename": "LabeledEvent",
                "createdAt": at(*second),
                "label": { "name": name },
                "actor": actor,
            })
        });
        let renamed = self
            .renamed
            .map(|second| json!({ "__typename": "RenamedTitleEvent", "createdAt": at(second) }));
        let blockers = self.blocked_by.iter().map(|(number, is_open)| {
            json!({ "number": number, "state": state(*is_open), "repository": repository })
        });
        json!({
            "number": self.number,
            "url": format!("https://github.com/{}/issues/{}", self.repository, self.number),
            "title": self.title,
            "body": self.body,
            "state": state(self.is_open),
            "authorAssociation": self.author.map_or("NONE", |(_, role)| role),
            "lastEditedAt": self.edited.map(at),
            "author": self.author.map(|(login, _)| json!({ "login": login })),
            "repository": repository,
            "labels": { "nodes": labels.collect::<Vec<_>>() },
            "blockedBy": {
                // As many as Nook asks for.
                "pageInfo": { "hasNextPage": self.blocked_by.len() > 50 },
                "nodes": blockers.take(50).collect::<Vec<_>>(),
            },
            "timelineItems": { "nodes": labeled.chain(renamed).collect::<Vec<_>>() },
        })
    }
}

impl FakeGitHub {
    /// Replaces the issues that a lead can read, in this order, and those of
    /// [`set_issues`](Self::set_issues) with the same ones.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn set_counted_issues(&self, issues: &[CountedIssue]) {
        let listed: Vec<_> = { issues.iter() }
            .map(|it| (it.number, it.title, it.body, it.labels))
            .collect();
        self.set_issues(&listed);
        let dir = self.dir.join("counted");
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("the old issues should be removed");
        }
        fs::create_dir(&dir).expect("the directory should be created");
        for issue in issues {
            let file = dir.join(format!("issue-{}.json", issue.number));
            self.write_whole(&file, &issue.json().to_string());
        }
        let open = issues.iter().filter(|issue| issue.is_open);
        let open: Vec<Value> = open.map(CountedIssue::json).collect();
        let count = open.len().div_ceil(PAGE);
        for (page, nodes) in (1..).zip(open.chunks(PAGE)) {
            let next = (page < count).then(|| (page + 1).to_string());
            let info = json!({ "hasNextPage": next.is_some(), "endCursor": next });
            let text = json!({ "pageInfo": info, "nodes": nodes }).to_string();
            self.write_whole(&dir.join(format!("page-{page}.json")), &text);
        }
        for issue in issues.iter().filter(|issue| !issue.is_open) {
            self.close_issue(issue.number);
        }
    }

    /// Says what `login` may do in the repository, in the words of GitHub. Who is not named may
    /// `read`. GitHub has nobody who may `unknown`.
    pub fn set_permission(&self, login: &str, permission: &str) {
        self.set(&format!("permission-{login}"), Some(permission));
    }

    /// Lets GitHub not read a part of this issue, until it is called with `None`.
    pub fn break_counted_issue(&self, number: Option<u64>) {
        let number = number.map(|number| number.to_string());
        self.set("broken-counted", number.as_deref());
    }

    /// Lets GitHub not say what anybody may do, until it is called with `false`.
    pub fn hide_permissions(&self, hides: bool) {
        self.set("hides-permissions", hides.then_some(""));
    }
}
