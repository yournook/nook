//! Asking GitHub for the issues with a label, as parts of the request for the pull requests.
//!
//! The list has no texts, because they are long and seldom change. They come with the
//! issues that are asked for by their numbers.

use std::collections::HashMap;
use std::fmt::Write as _;

use jiff::Timestamp;
use nook_protocol::text::{plain, plain_line};
use serde::Deserialize;
use serde_json::json;

use super::depends_on::depends_on;
use super::known::{IssueRef, KnownIssue, KnownIssueState, KnownIssueText};
use crate::Error;
use crate::repository::github::{Answers, Failure, Part, name, nullable, unreadable};

/// The names of the parts.
const LIST: &str = "issues";
const NAMED: &str = "named";
const HEAD: &str = "head";

/// What is asked about each issue. An issue has at most 100 labels and is blocked by at most
/// 50 others, so the pages say only whether that has changed.
const FRAGMENT: &str = "fragment issue on Issue {
  number url title state stateReason authorAssociation updatedAt
  author { login }
  repository { nameWithOwner }
  labels(first: 100) { pageInfo { hasNextPage } nodes { name } }
  blockedBy(first: 50) {
    pageInfo { hasNextPage } nodes { number repository { nameWithOwner } }
  }
}";

/// Asks for the open issues with `label` that come after the cursor `after`.
pub(crate) fn list(label: &str, after: Option<&str>) -> Part<'static> {
    // JSON writes a text as GraphQL does.
    let (label, after) = (json!(label), json!(after));
    Part {
        name: LIST,
        fields: format!(
            "issues(first: 100, after: {after}, states: OPEN, labels: [{label}], \
             orderBy: {{ field: CREATED_AT, direction: ASC }}) \
             {{ pageInfo {{ hasNextPage endCursor }} nodes {{ ...issue }} }}"
        ),
        fragments: FRAGMENT,
        may_lack: |_| false,
    }
}

/// Asks for the issues `numbers` with their texts.
pub(crate) fn named(numbers: &[u64]) -> Part<'static> {
    let mut fields = "nameWithOwner".to_owned();
    for number in numbers {
        let _ = write!(
            fields,
            " i{number}: issue(number: {number}) {{ ...issue body }}"
        );
    }
    Part {
        name: NAMED,
        fields,
        fragments: FRAGMENT,
        may_lack: Failure::is_a_missing_entry,
    }
}

/// Asks for the last commit of `branch`.
pub(crate) fn head(branch: &str) -> Part<'static> {
    let name = json!(format!("refs/heads/{branch}"));
    Part {
        name: HEAD,
        fields: format!("ref(qualifiedName: {name}) {{ target {{ oid }} }}"),
        fragments: "",
        may_lack: |_| false,
    }
}

/// Reads what GitHub said to [`head`] about `repository`. It is `None` if there is no such
/// branch.
pub(crate) fn read_head(answers: &mut Answers, repository: &str) -> Result<Option<String>, Error> {
    let head: Option<Head> = answers.take(HEAD)?;
    let branch = head.ok_or_else(|| no_access(repository))?.branch;
    Ok(branch.map(|branch| branch.target.oid))
}

/// A page of the list.
#[derive(Debug)]
pub(crate) struct Page {
    pub(crate) issues: Vec<KnownIssue>,
    /// The cursor that the next page comes after, or `None` if this is the last one.
    pub(crate) next: Option<String>,
}

/// Reads what GitHub said to [`list`] about `repository`.
pub(crate) fn read_list(answers: &mut Answers, repository: &str) -> Result<Page, Error> {
    let list: Option<List> = answers.take(LIST)?;
    let page = list.ok_or_else(|| no_access(repository))?.issues;
    let next = match (page.page_info.has_next_page, page.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(cursor)) => Some(cursor),
        (true, None) => return Err(unreadable("a page without an end")),
    };
    let issues = page.nodes.into_iter().map(Entry::known);
    Ok(Page {
        issues: issues.collect::<Result<_, _>>()?,
        next,
    })
}

/// Reads what GitHub said to [`named`] about the issues `numbers` of `repository`. One that
/// it does not have there any more is `None`.
pub(crate) fn read_named(
    answers: &mut Answers,
    repository: &str,
    numbers: &[u64],
) -> Result<Vec<(u64, Option<KnownIssue>)>, Error> {
    let named: Option<Named> = answers.take(NAMED)?;
    let mut named = named.ok_or_else(|| no_access(repository))?;
    let mut read = |&number: &u64| {
        let entry = named.issues.remove(&format!("i{number}"));
        let entry = entry.ok_or_else(|| unreadable(format!("it has no issue #{number}")))?;
        // GitHub answers for an issue that was moved with the one in the other repository.
        let entry = entry.filter(|NamedEntry { issue, .. }| {
            issue.number == number && issue.repository.name_with_owner == named.name_with_owner
        });
        Ok((number, entry.map(NamedEntry::known).transpose()?))
    };
    numbers.iter().map(&mut read).collect()
}

fn no_access(repository: &str) -> Error {
    Error::NoAccessToRepository {
        repository: repository.to_owned(),
    }
}

#[derive(Deserialize)]
struct Head {
    #[serde(rename = "ref", deserialize_with = "nullable")]
    branch: Option<Branch>,
}

#[derive(Deserialize)]
struct Branch {
    target: Target,
}

#[derive(Deserialize)]
struct Target {
    oid: String,
}

#[derive(Deserialize)]
struct List {
    issues: Issues,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issues {
    page_info: Cursor,
    nodes: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cursor {
    has_next_page: bool,
    #[serde(deserialize_with = "nullable")]
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Named {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
    #[serde(flatten)]
    issues: HashMap<String, Option<NamedEntry>>,
}

#[derive(Deserialize)]
struct NamedEntry {
    #[serde(flatten)]
    issue: Entry,
    body: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    number: u64,
    url: String,
    title: String,
    state: State,
    /// Missing for an issue that was closed before GitHub had reasons, and for an open one.
    #[serde(deserialize_with = "nullable")]
    state_reason: Option<String>,
    author_association: String,
    updated_at: Timestamp,
    #[serde(deserialize_with = "nullable")]
    author: Option<Author>,
    repository: Repository,
    labels: Whole<Label>,
    blocked_by: Whole<Blocker>,
}

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum State {
    Open,
    Closed,
}

/// The author is missing if the account was deleted.
#[derive(Deserialize)]
struct Author {
    #[serde(deserialize_with = "name")]
    login: String,
}

#[derive(Deserialize)]
struct Repository {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
struct Blocker {
    number: u64,
    repository: Repository,
}

/// A list of which nothing may be missing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Whole<T> {
    page_info: End,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct End {
    has_next_page: bool,
}

impl<T> Whole<T> {
    fn entries(self, number: u64) -> Result<Vec<T>, Error> {
        if self.page_info.has_next_page {
            let detail = format!("issue #{number} has more labels or blockers than fit into it");
            return Err(unreadable(detail));
        }
        Ok(self.nodes)
    }
}

impl Entry {
    /// This without its text.
    fn known(self) -> Result<KnownIssue, Error> {
        let number = self.number;
        let repository = self.repository.name_with_owner;
        let labels = self.labels.entries(number)?.into_iter();
        let blockers = self.blocked_by.entries(number)?.into_iter();
        Ok(KnownIssue {
            number,
            url: self.url,
            title: plain_line(&self.title),
            state: match self.state {
                State::Open => KnownIssueState::Open,
                State::Closed => match self.state_reason.as_deref() {
                    Some("NOT_PLANNED" | "DUPLICATE") => KnownIssueState::NotPlanned,
                    _ => KnownIssueState::Closed,
                },
            },
            author: self
                .author
                .map_or_else(|| "ghost".to_owned(), |author| author.login),
            author_role: self.author_association,
            labels: labels.map(|label| plain_line(&label.name)).collect(),
            blocked_by: blockers
                .map(|blocker| {
                    let named = Some(blocker.repository.name_with_owner);
                    IssueRef::new(named, blocker.number, &repository)
                })
                .collect(),
            changed_at: self.updated_at,
            text: None,
            is_missing: false,
        })
    }
}

impl NamedEntry {
    fn known(self) -> Result<KnownIssue, Error> {
        let body = plain(&self.body);
        let depends_on = depends_on(&body, &self.issue.repository.name_with_owner);
        let issue = self.issue.known()?;
        let text = KnownIssueText {
            body,
            depends_on,
            changed_at: issue.changed_at,
        };
        Ok(KnownIssue {
            text: Some(text),
            ..issue
        })
    }
}

#[cfg(test)]
mod tests;
