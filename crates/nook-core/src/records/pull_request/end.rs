//! Nook closes none on its own, and merges one only if [`Task::merge_by_nook`] says so. Otherwise
//! the user confirms a [`MergeTarget`]. GitHub gets the commit in it, so that it refuses to merge a
//! branch that has moved meanwhile. If the base branch has a merge queue, the pull request goes into
//! that, and never past it.

use std::collections::HashMap;

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;
use strum::VariantArray as _;

use super::{PullRequestStatus, repository_with, skips_ci};
use crate::Error;
use crate::records::task::Task;
use crate::repository::github::{GitHub, is_rate_limit, unreadable};

pub use nook_protocol::pull_request::end::*;

pub(crate) fn merge_target(task: &Task) -> Result<MergeTarget, Error> {
    let pull_request = task.pull_request_to_merge()?;
    let id = task.id;
    // One that can be merged has a status.
    let status = task.pull_request_status.as_ref();
    let base = status.map(|status| status.base.to_string());
    let into_queue = status.is_some_and(PullRequestStatus::has_merge_queue);
    let (Some(repository), Some(base)) = (repository_with(pull_request), base) else {
        return Err(no_open_pull_request(id));
    };
    Ok(MergeTarget {
        repository,
        number: pull_request.number,
        base,
        commit: pull_request.commit.clone(),
        into_queue,
    })
}

/// What Nook writes as the message of a merge that it does by itself. GitHub would take the title
/// that the pull request has by then, and the text of it or the messages of all commits. None of
/// that was looked at, and one of them can tell GitHub to run no checks on the base branch.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Message {
    title: String,
    text: String,
}

impl Message {
    /// Like those that GitHub writes. `None` for a rebase, which keeps the messages of the commits.
    pub(crate) fn of(method: MergeMethod, task: &Task, target: &MergeTarget) -> Option<Self> {
        let owner = target.repository.split('/').next().unwrap_or_default();
        let (number, branch) = (target.number, &task.branch);
        let title = task.pull_request.as_ref().map_or("", |it| &it.title);
        let task_line = format!("Nook-Task: {}", task.id);
        match method {
            MergeMethod::Merge => Some(Self {
                title: format!("Merge pull request #{number} from {owner}/{branch}"),
                text: format!("{title}\n\n{task_line}"),
            }),
            MergeMethod::Squash => Some(Self {
                title: format!("{title} (#{number})"),
                text: task_line,
            }),
            MergeMethod::Rebase => None,
        }
    }
}

/// What Nook has to know before it puts a pull request into a merge queue by itself.
#[derive(Debug)]
pub(crate) struct BeforeQueue {
    /// For [`GitHub::try_enqueue`].
    pub(crate) id: String,
    /// The message that GitHub would write for one of its ways of merging tells it to run no
    /// checks. The queue takes no other message.
    pub(crate) skips_ci: bool,
    /// The queue merges with a rebase, or GitHub does not say how.
    pub(crate) may_rebase: bool,
}

/// Why GitHub did not say that it did what it was asked.
#[derive(Debug)]
pub(crate) enum NotMerged {
    /// It decided against the merge, so asking again would be of no use.
    Refused(Error),
    /// The base branch moved at that moment, so it did nothing. It takes the same request again.
    BaseMoved(Error),
    /// It may have merged it all the same, and has to be asked about the pull request first.
    Unknown(Error),
}

impl NotMerged {
    /// For a request that GitHub answers with a status of HTTP. Everything that is not clear is
    /// unknown, such as a `gh` that was killed.
    fn by_status(error: Error) -> Self {
        let is_no = match &error {
            Error::NoAccessToRepository { .. } => true,
            Error::GitHub { detail } => {
                detail.contains("(HTTP 4") && !detail.contains("(HTTP 408)")
            }
            _ => false,
        };
        if is_no && !is_rate_limit(&error) {
            Self::no(error)
        } else {
            Self::Unknown(error)
        }
    }

    fn no(error: Error) -> Self {
        let has_moved = matches!(&error, Error::GitHub { detail }
            if detail.contains("Base branch was modified"));
        if has_moved {
            Self::BaseMoved(error)
        } else {
            Self::Refused(error)
        }
    }

    fn error(self) -> Error {
        match self {
            Self::Refused(error) | Self::BaseMoved(error) | Self::Unknown(error) => error,
        }
    }
}

impl GitHub<'_> {
    /// The default method is first.
    pub(crate) fn merge_methods(&self) -> Result<Vec<MergeMethod>, Error> {
        let fields =
            "mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed viewerDefaultMergeMethod";
        let allowed: Option<Allowed> = self.query(fields, "")?;
        allowed
            .map(Allowed::methods)
            .filter(|methods| !methods.is_empty())
            .ok_or_else(|| Error::GitHub {
                detail: format!("it names no way to merge into {}", self.repository),
            })
    }

    /// Merges only if the branch has not moved.
    pub(crate) fn merge(&self, target: &MergeTarget, method: MergeMethod) -> Result<(), Error> {
        self.try_merge(target, method, None)
            .map_err(|why| not_done("merged", target.number, why.error()))
    }

    /// The error is that of GitHub. Without a `message`, GitHub writes one.
    pub(crate) fn try_merge(
        &self,
        target: &MergeTarget,
        method: MergeMethod,
        message: Option<&Message>,
    ) -> Result<(), NotMerged> {
        let path = format!("pulls/{}/merge", target.number);
        let mut request = json!({ "sha": target.commit, "merge_method": method });
        if let Some(Message { title, text }) = message {
            request["commit_title"] = json!(title);
            request["commit_message"] = json!(text);
        }
        let answer: Merged = { self.send("PUT", &path, &request) }.map_err(NotMerged::by_status)?;
        answer.merged.then_some(()).ok_or_else(|| {
            let detail = "GitHub answered that it did not merge it".to_owned();
            NotMerged::no(Error::GitHub { detail })
        })
    }

    /// Queues it only if the branch has not moved.
    pub(crate) fn enqueue(&self, target: &MergeTarget) -> Result<(), Error> {
        let number = target.number;
        let id = self.place(number)?.id;
        self.try_enqueue(target, &id)
            .map_err(|why| not_done("put into the merge queue", number, why.error()))
    }

    /// The same with the error of GitHub, as in [`try_merge`](Self::try_merge).
    pub(crate) fn try_enqueue(&self, target: &MergeTarget, id: &str) -> Result<(), NotMerged> {
        let input = json!({ "pullRequestId": id, "expectedHeadOid": target.commit });
        let mutation = "mutation($input: EnqueuePullRequestInput!) { \
                        enqueuePullRequest(input: $input) { clientMutationId } }";
        self.mutate(mutation, &input)
            .map_err(NotMerged::Unknown)?
            .map_err(NotMerged::no)
    }

    pub(crate) fn look_before_queue(&self, target: &MergeTarget) -> Result<BeforeQueue, Error> {
        let texts = |method: &str| {
            format!(
                "title_{method}: viewerMergeHeadlineText(mergeType: {method}) \
                 text_{method}: viewerMergeBodyText(mergeType: {method})"
            )
        };
        let texts = ["MERGE", "SQUASH", "REBASE"].map(texts).join(" ");
        let (number, base) = (target.number, json!(target.base));
        let fields = format!(
            "pullRequest(number: {number}) {{ id {texts} }} \
             mergeQueue(branch: {base}) {{ configuration {{ mergeMethod }} }}"
        );
        let found: Option<Messages> = self.query(&fields, "")?;
        let found = found.ok_or_else(|| Error::NoAccessToRepository {
            repository: self.repository.to_owned(),
        })?;
        let MessagesOf { id, texts } = found.pull_request;
        if texts.len() != 6 {
            return Err(unreadable("it lacks the message of a merge"));
        }
        let queue = found.merge_queue.and_then(|queue| queue.configuration);
        let method = queue.and_then(|queue| queue.merge_method);
        Ok(BeforeQueue {
            id,
            skips_ci: texts.values().any(|text| skips_ci(text)),
            may_rebase: method.is_none_or(|method| method == "REBASE"),
        })
    }

    pub(crate) fn is_queued(&self, number: u64) -> Result<bool, Error> {
        Ok(self.place(number)?.is_in_merge_queue)
    }

    fn place(&self, number: u64) -> Result<Place, Error> {
        let fields = format!("pullRequest(number: {number}) {{ id isInMergeQueue }}");
        let found: Option<Placed> = self.query(&fields, "")?;
        let found = found.ok_or_else(|| Error::NoAccessToRepository {
            repository: self.repository.to_owned(),
        })?;
        Ok(found.pull_request)
    }

    pub(crate) fn comment(&self, number: u64, reason: &str) -> Result<(), Error> {
        let request = json!({ "body": reason });
        self.send("POST", &format!("issues/{number}/comments"), &request)
            .map(|IgnoredAny| ())
            .map_err(|source| {
                let what = "closed: the reason could not be written there";
                not_done(what, number, source)
            })
    }

    pub(crate) fn close(&self, number: u64) -> Result<(), Error> {
        let request = json!({ "state": "closed" });
        let answer: Closed = self
            .send("PATCH", &format!("pulls/{number}"), &request)
            .map_err(|source| not_done("closed", number, source))?;
        (answer.state == "closed").then_some(()).ok_or_else(|| {
            let detail = format!("GitHub answered that it is {}", answer.state);
            not_done("closed", number, Error::GitHub { detail })
        })
    }
}

/// GitHub says why it refuses. Another error says itself what is missing.
fn not_done(what: &str, number: u64, error: Error) -> Error {
    match error {
        Error::GitHub { detail } | Error::NoAnswer { detail, .. } => {
            Error::other(format!("pull request #{number} was not {what}: {detail}"))
        }
        other => other,
    }
}

#[derive(Debug, Deserialize)]
struct Merged {
    merged: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Placed {
    pull_request: Place,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    id: String,
    is_in_merge_queue: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Messages {
    pull_request: MessagesOf,
    merge_queue: Option<Queue>,
}

#[derive(Debug, Deserialize)]
struct Queue {
    configuration: Option<QueueConfiguration>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueConfiguration {
    merge_method: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MessagesOf {
    id: String,
    #[serde(flatten)]
    texts: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct Closed {
    state: String,
}

#[derive(Debug, Deserialize)]
struct Allowed {
    #[serde(rename = "mergeCommitAllowed")]
    merge: bool,
    #[serde(rename = "squashMergeAllowed")]
    squash: bool,
    #[serde(rename = "rebaseMergeAllowed")]
    rebase: bool,
    #[serde(rename = "viewerDefaultMergeMethod")]
    default: String,
}

impl Allowed {
    fn methods(self) -> Vec<MergeMethod> {
        let mut methods = MergeMethod::VARIANTS.to_vec();
        methods.retain(|method| match method {
            MergeMethod::Merge => self.merge,
            MergeMethod::Squash => self.squash,
            MergeMethod::Rebase => self.rebase,
        });
        let default = self.default.to_lowercase();
        methods.sort_by_key(|method| method.as_str() != default);
        methods
    }
}

#[cfg(test)]
mod tests;
