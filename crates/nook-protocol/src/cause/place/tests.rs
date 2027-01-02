use super::{Place, before_merge};
use crate::event::{DiffSummary, Event, FileChange, HoldBy, Origin};
use crate::protocol::samples::status::sample_details;
use crate::pull_request::MergeReport;
use crate::pull_request::event::samples::sample_pull_request;
use crate::pull_request::merger::samples::{
    sample_hold, sample_hold_of_gate, sample_task_to_merge,
};

fn places(why: Event, changed: &[&str]) -> Vec<Place> {
    let task = sample_task_to_merge([why]);
    let mut details = sample_details();
    *details.task.merge = MergeReport::of(&task);
    details.pull_request = Some(sample_pull_request());
    details.diff = Some(diff(changed));
    before_merge(&details)
}

fn diff(changed: &[&str]) -> DiffSummary {
    let files = changed.iter().map(|path| FileChange {
        path: (*path).to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(0),
    });
    DiffSummary {
        base_commit: "ba5e".to_owned(),
        skips_ci: Some(false),
        files: files.collect(),
    }
}

fn file(path: &str) -> Place {
    Place::File {
        path: path.to_owned(),
        line: None,
    }
}

#[test]
fn what_a_reason_names_is_looked_at_before_the_pull_request() {
    let page = || Place::Page {
        url: sample_pull_request().url,
    };
    let edited = |name: &str| {
        let names = vec![name.to_owned(), "gone.rs".to_owned()];
        sample_hold(HoldBy::Nobody, Some(Origin::Files { names, more: 0 }))
    };
    let of_ci = [".github/workflows/ci.yml", "a.rs"];
    for (why, changed, expected) in [
        (edited("a.rs"), vec!["a.rs", "b.rs"], vec![file("a.rs")]),
        // It was recorded as it can be printed.
        (
            edited("a\\u{1b}.rs"),
            vec!["a\u{1b}.rs"],
            vec![file("a\u{1b}.rs")],
        ),
        (edited("a.rs"), vec!["b.rs"], vec![]),
        (
            sample_hold_of_gate(),
            vec!["src/invoice.rs", "src/lib.rs", "src/plan.rs"],
            vec![file("src/invoice.rs"), file("src/plan.rs"), Place::Diff],
        ),
        (
            Event::DiffSummaryRecorded(diff(&of_ci)),
            of_ci.to_vec(),
            vec![file(".github/workflows/ci.yml")],
        ),
        (sample_hold(HoldBy::Person, None), vec!["a.rs"], vec![]),
    ] {
        let expected: Vec<_> = expected.into_iter().chain([page()]).collect();
        assert_eq!(places(why, &changed), expected);
    }
}
