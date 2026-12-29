//! What a person reads about the commits that a recheck would take over, before it does.

use nook_core::by_hand::{ByHand, CommitBy, WorktreeNow};

/// What a take-over means for what was decided before.
pub const DECIDED_BEFORE: &str = "An approval or a rejection from before does not count for them.";

/// The commits that are new, each below who made it, and only the newest `most` of them.
#[must_use]
pub fn new_commits(found: &ByHand, most: usize) -> Vec<String> {
    let older = found.commits.len().saturating_sub(most);
    let mut lines = Vec::new();
    let mut last: Option<CommitBy> = None;
    for commit in &found.commits[older..] {
        if last != Some(commit.by) {
            lines.push(format!("{}:", capitalized(commit.by.describe())));
            last = Some(commit.by);
        }
        lines.push(format!("  {}", commit.line.describe()));
    }
    let older = found.count.saturating_sub(most);
    if older > 0 {
        lines.push(format!("  and {older} older"));
    }
    if found.from_base {
        lines.push("Newer commits of the base branch".to_owned());
    }
    lines
}

/// The commits that the task loses, and only the newest `most` of them.
#[must_use]
pub fn lost_commits(found: &ByHand, most: usize) -> Vec<String> {
    if !found.is_rewritten() {
        return Vec::new();
    }
    let older = found.lost.len().saturating_sub(most);
    let mut lines = vec!["Not in the branch anymore, so the task loses them:".to_owned()];
    let lost = found.lost[older..].iter();
    lines.extend(lost.map(|line| format!("  {}", line.describe())));
    if older > 0 {
        lines.push("  and older ones".to_owned());
    }
    lines
}

/// What keeps the gates from starting now, and what Nook could not read.
#[must_use]
pub fn in_the_way(now: &WorktreeNow) -> Vec<String> {
    let files = now.describe_uncommitted();
    let files = files.map(|files| format!("Not committed, so the gates cannot start: {files}"));
    let way = now.in_the_way.as_ref();
    let way = way.map(|what| format!("The gates cannot start: {what}"));
    let not_known = now.not_known.as_ref();
    let not_known = not_known.map(|why| format!("Nook could not look at the worktree: {why}"));
    let waits = now.push_waits.as_ref();
    let waits = waits.map(|why| {
        format!(
            "The commits are pushed, but the gates could not start yet, and Nook tries again: {why}"
        )
    });
    let all = [files, way, not_known, waits];
    all.into_iter().flatten().collect()
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|letter| letter.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

#[cfg(test)]
mod tests {
    use nook_core::by_hand::{ByHand, CommitBy, CommitLine, NewCommit, WorktreeNow};

    use super::{in_the_way, lost_commits, new_commits};

    fn line(hash: &str) -> CommitLine {
        CommitLine {
            hash: hash.to_owned(),
            author: "Ada".to_owned(),
            subject: "Correct it".to_owned(),
        }
    }

    fn found(by: &[CommitBy], count: usize, lost: &[&str]) -> ByHand {
        let commits = (1..).zip(by).map(|(number, &by)| NewCommit {
            line: line(&format!("c{number}")),
            by,
        });
        ByHand {
            commit: "c9".to_owned(),
            commits: commits.collect(),
            count,
            from_base: false,
            lost: lost.iter().map(|hash| line(hash)).collect(),
            after_run: true,
        }
    }

    #[test]
    fn the_newest_commits_are_named_below_who_made_them() {
        use CommitBy::{Agent, Person, Unknown};

        let all = found(&[Agent, Person, Person, Unknown], 4, &[]);
        let expected = [
            "By the agent:",
            "  c1 Correct it (Ada)",
            "By you:",
            "  c2 Correct it (Ada)",
            "  c3 Correct it (Ada)",
            "Nook cannot tell by whom:",
            "  c4 Correct it (Ada)",
        ];
        assert_eq!(new_commits(&all, 4), expected);
        let newest = [&expected[4..5], &expected[5..]].concat();
        let newest = [&["By you:"], &newest[..], &["  and 2 older"]].concat();
        assert_eq!(new_commits(&all, 2), newest);
        // Not all of them came from the daemon.
        let many = found(&[Person], 300, &[]);
        assert_eq!(new_commits(&many, 4)[2..], ["  and 296 older"]);
    }

    #[test]
    fn commits_of_the_base_branch_are_said_and_not_named() {
        let mut by_you = found(&[CommitBy::Person], 1, &[]);
        by_you.from_base = true;
        let base = "Newer commits of the base branch";
        let expected = ["By you:", "  c1 Correct it (Ada)", base];
        assert_eq!(new_commits(&by_you, 4), expected);
        by_you.commits.clear();
        by_you.count = 0;
        assert_eq!(new_commits(&by_you, 4), [base]);
    }

    #[test]
    fn the_newest_lost_commits_are_named() {
        assert_eq!(lost_commits(&found(&[], 0, &[]), 3), [""; 0]);
        let says = "Not in the branch anymore, so the task loses them:";
        let lost = found(&[], 0, &["c1", "c2"]);
        let [one, two] = ["  c1 Correct it (Ada)", "  c2 Correct it (Ada)"];
        assert_eq!(lost_commits(&lost, 2), [says, one, two]);
        assert_eq!(lost_commits(&lost, 1), [says, two, "  and older ones"]);
    }

    #[test]
    fn everything_that_is_in_the_way_is_said() {
        let mut now = WorktreeNow::default();
        assert_eq!(in_the_way(&now), [""; 0]);
        now.uncommitted = vec!["a".to_owned()];
        now.in_the_way = Some("a merge is not finished in the worktree".to_owned());
        now.not_known = Some("no disk".to_owned());
        now.push_waits = Some("project app is stopped".to_owned());
        let expected = [
            "Not committed, so the gates cannot start: a",
            "The gates cannot start: a merge is not finished in the worktree",
            "Nook could not look at the worktree: no disk",
            "The commits are pushed, but the gates could not start yet, and Nook tries again: \
             project app is stopped",
        ];
        assert_eq!(in_the_way(&now), expected);
    }
}
