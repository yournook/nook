//! Which command lines may create, move, or delete a branch or a tag.

use std::collections::BTreeMap;

use nook_shell::may_change_refs;

/// Those that may. One that is found later is a new line here.
const CHANGE: &[&str] = &[
    "git pull",
    "git -C ../repo pull",
    "cd ../repo && git pull --ff-only",
    "sh -c 'git pull'",
    "echo $(git fetch origin main:main)",
    "/usr/bin/git update-ref main HEAD",
    "git merge origin/main",
    "git switch -c other",
    "git checkout -b other",
    "git something-new",
    "git $COMMAND",
    // Harmless only without a name.
    "git branch other",
    "git branch -v other",
    "git branch \"$NAME\"",
    "git tag v1",
    "git worktree add ../other",
    "git stash branch other",
    "git remote update",
    // Harmless only where the command runs.
    "git -C ../repo commit -m x",
    "git --git-dir=../repo/.git commit -m x",
    // Behind an alias.
    "git up",
    "git UP",
    "git twice",
    "git script",
    "git circle",
    "git -c alias.x=pull x",
    // Without the program `git`.
    "echo c0ffee > .git/refs/heads/main",
    "rm ../repo/.git/packed-refs",
    "cp a \"$DIR/refs/heads/main\"",
    "git-town sync",
    "/opt/bin/jj git fetch",
    "hub sync",
    "gh pr checkout 1",
    "gh repo sync",
    "gh \"$X\"",
    // Not clear.
    "$X pull",
    "eval \"$X\"",
    "/bin/sh -c \"$X\"",
    "cat script | sh",
    "bash",
    "python -c 'run([\"git\", \"pull\"])'",
    "ssh host git pull",
];

/// Those that do not, and those of which only the name is known.
const DO_NOT: &[&str] = &[
    "ls",
    "echo git pull",
    "git",
    "git --version",
    "git status",
    "git -C ../repo log --oneline",
    "git add -A && git commit -m 'git pull'",
    "git -c user.name=x commit -m x",
    "git rev-parse HEAD",
    "git branch",
    "git branch --show-current",
    "git branch -a -v",
    "git tag -l",
    "git worktree list --porcelain",
    "git stash",
    "git stash pop",
    "git remote -v",
    "git st",
    "git submodule foreach ls",
    "gh pr view 1",
    "python -c 'print(\"$X\")'",
    "cat .github/workflows/ci.yml .gitignore",
    "cargo test",
    "make release",
    "bash scripts/release.sh",
];

fn aliases() -> BTreeMap<String, String> {
    [
        ("up", "pull --ff-only"),
        ("twice", "up"),
        ("script", "!cd .. && git pull"),
        ("circle", "circle"),
        ("st", "status --short"),
        // Git does not use an alias with the name of a command.
        ("status", "pull"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into()
}

#[test]
fn what_can_change_a_branch_or_a_tag_is_told_from_the_rest() {
    let aliases = aliases();
    for line in CHANGE {
        assert!(may_change_refs(line, &aliases), "{line}");
    }
    let too_deep = "sudo ".repeat(40) + "ls";
    assert!(may_change_refs(&too_deep, &aliases));
    for line in DO_NOT {
        assert!(!may_change_refs(line, &aliases), "{line}");
    }
}
