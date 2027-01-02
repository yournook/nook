use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::event::Origin;
use crate::pull_request::{FromOthers, MergeHold, MergeReport, WhyKind};
use crate::status::TaskDetails;
use crate::text::one_line;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// The log of a step of the task, or of a check on GitHub.
    Log {
        name: String,
        /// The run of the task, counted from 1. `None` for a check on GitHub.
        run: Option<u32>,
        /// A step has one for the standard output and one for the standard error.
        files: Vec<PathBuf>,
    },
    File {
        /// The path in the repository.
        path: String,
        line: Option<u32>,
    },
    /// The last message of the agent, with its note if it left one.
    Message {
        /// The run of the agent, counted from 1.
        run: u32,
    },
    Diff,
    /// The page of its pull request, or of a check of that.
    Page {
        url: String,
    },
    Worktree {
        path: PathBuf,
    },
}

/// What a person looks at before they merge what Nook leaves to them: the changes of the files that
/// a reason names, and then the pull request. What the commit does not have anymore is left out.
#[must_use]
pub fn before_merge(details: &TaskDetails) -> Vec<Place> {
    let (names, has_more) = named(&details.task.merge);
    let changed = details.diff.iter().flat_map(|diff| &diff.files);
    let files = changed.filter(|file| {
        let printed = one_line(&file.path);
        names
            .iter()
            .any(|name| *name == file.path || *name == printed)
    });
    let files = files.map(|file| Place::File {
        path: file.path.clone(),
        line: None,
    });
    let page = { details.pull_request.iter() }.map(|open| Place::Page {
        url: open.url.clone(),
    });
    files
        .chain(has_more.then_some(Place::Diff))
        .chain(page)
        .collect()
}

/// Also returns whether a reason is about more files than it names.
fn named(merge: &MergeReport) -> (Vec<&str>, bool) {
    let mut names: Vec<&str> = Vec::new();
    let mut has_more = false;
    for hold in &merge.holds {
        let MergeHold::By(FromOthers { origin, .. }) = hold else {
            continue;
        };
        if let Origin::Files { names: some, more }
        | Origin::InGates {
            names: some, more, ..
        } = origin
        {
            names.extend(some.iter().map(String::as_str));
            has_more |= *more > 0;
        }
    }
    let why = { merge.merger.iter() }.flat_map(|merger| &merger.why);
    let of_ci = why.filter(|why| why.kind == WhyKind::ChangesCi);
    names.extend(of_ci.filter_map(|why| why.detail.as_deref()));
    (names, has_more)
}

#[cfg(test)]
mod tests;
