//! Which open issues of a repository count for a lead, whose text nobody has read before.
//!
//! Anyone can write an issue in a public repository, and its text can try to steer who reads it. So
//! one counts only if somebody wrote it who may write to the repository, or if such a person has put
//! the label of `[github.issues]` on it and nobody has changed the text or the title since. GitHub is
//! asked for the rights of each login, because a member of an organization may only read some of its
//! repositories. If it does not say, the issue does not count.

use std::collections::HashMap;
use std::fmt::Write as _;

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;

use super::Issue;
use super::known::IssueRef;
use crate::Error;
use crate::error::describe;
use crate::github::{
    Answers, Failure, GitHub, Part, is_member, name, nullable, query_value, unreadable,
};

/// The name of the part.
const PART: &str = "counts";

/// How many issues are asked for at once.
const PAGE: usize = 50;

/// How many pages of issues are read. A repository with more has only its oldest ones read.
const PAGES: usize = 10;

/// What is asked about each issue. If more than 100 labels and titles came after a label, it is not
/// found, and the issue does not count because of it.
const FRAGMENT: &str = "fragment counted on Issue {
  number url title body state authorAssociation lastEditedAt
  author { login }
  repository { nameWithOwner }
  labels(first: 100) { nodes { name } }
  blockedBy(first: 50) {
    pageInfo { hasNextPage } nodes { number state repository { nameWithOwner } }
  }
  timelineItems(last: 100, itemTypes: [LABELED_EVENT, RENAMED_TITLE_EVENT]) {
    nodes {
      __typename
      ... on LabeledEvent { createdAt label { name } actor { login } }
      ... on RenamedTitleEvent { createdAt }
    }
  }
}";

/// An issue that counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Counted {
    pub(crate) issue: Issue,
    /// Who wrote it, if it counts only because somebody has chosen it with the label.
    pub(crate) stranger: Option<String>,
    /// The issues that GitHub lists under "Blocked by" and that are still open.
    pub(crate) blocked_by: Vec<IssueRef>,
}

/// Because of whom an issue counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counts {
    Author,
    /// Whoever has put the label on it. The author may not write to the repository, or nobody can tell.
    Label,
    Nobody,
}

/// The open issues that were asked for.
#[derive(Debug, Default)]
pub(crate) struct OpenIssues {
    pub(crate) counted: Vec<Counted>,
    /// The numbers of those that do not count.
    pub(crate) others: Vec<u64>,
    /// Those of which GitHub does not say whether they count, and why.
    pub(crate) unclear: Vec<(u64, String)>,
    /// Whether there are later ones that were not read.
    pub(crate) has_more: bool,
}

/// Which issues are read.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Asked<'a> {
    /// All with a higher number.
    After(u64),
    /// Those with these numbers. One that is closed is missing.
    These(&'a [u64]),
}

/// Reads the open issues of the repository that are `asked` for, those with the lowest numbers first
/// if it is not for some of them. `label` is that of `[github.issues]`.
///
/// # Errors
///
/// Fails if GitHub does not answer about the issues. If it cannot read one of them, only that one is
/// unclear.
pub(crate) fn read(
    github: &GitHub<'_>,
    label: &str,
    asked: Asked<'_>,
) -> Result<OpenIssues, Error> {
    let mut found = OpenIssues::default();
    let numbers = match asked {
        Asked::These(numbers) => numbers.to_vec(),
        Asked::After(after) => {
            let (mut numbers, has_more) = open_numbers(github)?;
            found.has_more = has_more;
            // One that was moved here is as old as before, and has a new number.
            numbers.sort_unstable();
            numbers.retain(|number| *number > after);
            numbers
        }
    };
    let mut known = HashMap::new();
    let mut may_write = |login: &str| {
        let asks = || may_write(github, login).map_err(|error| describe(&error));
        let answer = known.entry(login.to_owned()).or_insert_with(asks);
        answer.clone()
    };
    for numbers in numbers.chunks(PAGE) {
        let entries = read_named(&mut github.ask(&[named(numbers)])?, numbers)?;
        for (number, entry) in entries {
            let counts = entry.and_then(|entry| Ok((entry.counts(label, &mut may_write)?, entry)));
            match counts {
                Ok((Counts::Nobody, _)) => found.others.push(number),
                Ok((because_of, entry)) => found.counted.push(entry.into_counted(because_of)),
                Err(why) => found.unclear.push((number, why)),
            }
        }
    }
    Ok(found)
}

/// The numbers of the oldest open issues, and whether there are more than Nook reads.
fn open_numbers(github: &GitHub<'_>) -> Result<(Vec<u64>, bool), Error> {
    let mut numbers = Vec::new();
    let mut after = None;
    for _ in 0..PAGES {
        let read = read_page(&mut github.ask(&[list(after.as_deref())])?)?;
        numbers.extend(read.0);
        after = read.1;
        if after.is_none() {
            break;
        }
    }
    Ok((numbers, after.is_some()))
}

/// Whether the person with this `login` may write to the repository.
fn may_write(github: &GitHub<'_>, login: &str) -> Result<bool, Error> {
    #[derive(Deserialize)]
    struct Rights {
        /// GitHub says `write` for `maintain`, and `read` for `triage`.
        permission: String,
    }
    let path = format!("collaborators/{}/permission", query_value(login));
    let rights = github.get::<Rights>(&path).map_err(|error| {
        let what = format!("GitHub does not say whether {login} may write to the repository");
        match error {
            // It says the same of somebody it does not know, such as a program, and to whoever may not
            // ask that.
            Error::NoAccessToRepository { .. } => Error::other(what),
            error => Error::failed(what, error),
        }
    })?;
    Ok(matches!(rights.permission.as_str(), "admin" | "write"))
}

fn list(after: Option<&str>) -> Part<'static> {
    let after = serde_json::json!(after);
    Part {
        name: PART,
        fields: format!(
            "issues(first: {PAGE}, after: {after}, states: OPEN, \
             orderBy: {{ field: CREATED_AT, direction: ASC }}) \
             {{ pageInfo {{ hasNextPage endCursor }} nodes {{ number }} }}"
        ),
        fragments: "",
        may_lack: |_| false,
    }
}

fn named(numbers: &[u64]) -> Part<'static> {
    let mut fields = "nameWithOwner".to_owned();
    for number in numbers {
        let _ = write!(
            fields,
            " i{number}: issue(number: {number}) {{ ...counted }}"
        );
    }
    Part {
        name: PART,
        fields,
        fragments: FRAGMENT,
        may_lack: Failure::is_about_one_entry,
    }
}

/// The numbers of the issues of a page, and the cursor that the next one comes after.
fn read_page(answers: &mut Answers) -> Result<(Vec<u64>, Option<String>), Error> {
    let page: Option<Page> = answers.take(PART)?;
    let Page { issues } = page.ok_or_else(|| unreadable("it has no repository"))?;
    let next = match (issues.page_info.has_next_page, issues.page_info.end_cursor) {
        (false, _) => None,
        (true, Some(cursor)) => Some(cursor),
        (true, None) => return Err(unreadable("a page without an end")),
    };
    Ok((issues.nodes.into_iter().map(|it| it.number).collect(), next))
}

/// The number of an issue that was asked for, and what GitHub has of it or why that cannot be read.
type Found = (u64, Result<Entry, String>);

/// Those of the issues `numbers` that are open and still in this repository, or that cannot be read.
fn read_named(answers: &mut Answers, numbers: &[u64]) -> Result<Vec<Found>, Error> {
    let named: Option<Named> = answers.take(PART)?;
    let mut named = named.ok_or_else(|| unreadable("it has no repository"))?;
    let mut entries = Vec::new();
    for &number in numbers {
        let name = format!("i{number}");
        let entry = named.issues.remove(&name).unwrap_or_default();
        // What GitHub sent of one can look whole although it could not read a part of it.
        let entry = { answers.ensure_whole(PART, &name) }
            .and_then(|()| serde_json::from_value::<Entry>(entry).map_err(unreadable));
        // GitHub answers for an issue that was moved with the one in the other repository.
        let is_here = |it: &Entry| {
            it.state == State::Open && it.repository.name_with_owner == named.name_with_owner
        };
        if entry.as_ref().map_or(true, is_here) {
            entries.push((number, entry.map_err(|error| describe(&error))));
        }
    }
    Ok(entries)
}

#[derive(Deserialize)]
struct Page {
    issues: Issues,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issues {
    page_info: Cursor,
    nodes: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    number: u64,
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
    issues: HashMap<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    number: u64,
    url: String,
    title: String,
    body: String,
    state: State,
    author_association: String,
    #[serde(deserialize_with = "nullable")]
    last_edited_at: Option<Timestamp>,
    #[serde(deserialize_with = "nullable")]
    author: Option<Person>,
    repository: Repository,
    labels: Nodes<Label>,
    blocked_by: Blockers,
    timeline_items: Nodes<Happened>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum State {
    Open,
    Closed,
}

/// Somebody whose account was deleted is `null`.
#[derive(Deserialize)]
struct Person {
    #[serde(deserialize_with = "name")]
    login: String,
}

#[derive(Deserialize)]
struct Repository {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

/// Without all of them, an issue would look as if it could begin.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Blockers {
    page_info: End,
    nodes: Vec<Blocker>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct End {
    has_next_page: bool,
}

#[derive(Deserialize)]
struct Blocker {
    number: u64,
    state: State,
    repository: Repository,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Happened {
    #[serde(rename = "LabeledEvent", rename_all = "camelCase")]
    Labeled {
        created_at: Timestamp,
        label: Label,
        #[serde(deserialize_with = "nullable")]
        actor: Option<Person>,
    },
    #[serde(rename = "RenamedTitleEvent", rename_all = "camelCase")]
    Renamed { created_at: Timestamp },
}

impl Entry {
    /// Whether this counts and because of whom, or why nobody can tell.
    fn counts(
        &self,
        label: &str,
        may_write: &mut impl FnMut(&str) -> Result<bool, String>,
    ) -> Result<Counts, String> {
        if self.blocked_by.page_info.has_next_page {
            return Err("more issues block it than Nook reads".to_owned());
        }
        // GitHub names everybody who can have rights so, which saves a question about each stranger.
        let author = { self.author.as_ref() }.filter(|_| is_member(&self.author_association));
        let by_author = author.map_or(Ok(false), |author| may_write(&author.login));
        if by_author == Ok(true) {
            return Ok(Counts::Author);
        }
        match self.chosen_by(label).map_or(Ok(false), may_write) {
            Ok(true) => Ok(Counts::Label),
            Ok(false) => by_author.map(|_| Counts::Nobody),
            Err(why) => Err(why),
        }
    }

    /// Who has put `label` on it last, if it still has that and is as it was then.
    fn chosen_by(&self, label: &str) -> Option<&str> {
        // GitHub does not tell labels apart by their case.
        let is_it = |it: &Label| it.name.to_lowercase() == label.to_lowercase();
        if !self.labels.nodes.iter().any(is_it) {
            return None;
        }
        let mut chosen = None;
        let mut changed = self.last_edited_at;
        for happened in &self.timeline_items.nodes {
            match happened {
                Happened::Labeled {
                    created_at,
                    label,
                    actor,
                } if is_it(label) => chosen = Some((*created_at, actor.as_ref())),
                Happened::Labeled { .. } => {}
                Happened::Renamed { created_at } => changed = changed.max(Some(*created_at)),
            }
        }
        let (at, by) = chosen?;
        // In the same second, nobody can tell which was first.
        let is_as_then = changed.is_none_or(|changed| changed < at);
        by.filter(|_| is_as_then).map(|by| by.login.as_str())
    }

    fn into_counted(self, because_of: Counts) -> Counted {
        let author = { self.author }.map_or_else(|| "a deleted account".to_owned(), |it| it.login);
        let own = self.repository.name_with_owner;
        let open = { self.blocked_by.nodes.into_iter() }.filter(|it| it.state == State::Open);
        let blocked_by = open.map(|it| {
            let named = Some(it.repository.name_with_owner);
            IssueRef::new(named, it.number, &own)
        });
        Counted {
            blocked_by: blocked_by.collect(),
            stranger: (because_of != Counts::Author).then_some(author),
            issue: Issue {
                number: self.number,
                url: self.url,
                title: self.title,
                body: self.body,
            }
            .cleaned(),
        }
    }
}

#[cfg(test)]
mod tests;
