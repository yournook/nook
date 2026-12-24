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
    // In another case, in which a Mac finds the same program.
    "GIT pull",
    "/opt/bin/JJ git fetch",
    "GH repo sync",
    "GIT-town sync",
    "BASH -c \"$X\"",
    "python -c 'run([\"GIT\", \"pull\"])'",
    "python3 - <<'E'\nrun([\"GIT\", \"pull\"])\nE",
    // Not clear.
    "$X pull",
    "eval \"$X\"",
    "/bin/sh -c \"$X\"",
    "cat script | sh",
    "bash",
    "python -c 'run([\"git\", \"pull\"])'",
    "ssh host git pull",
    "git reflog expire --all",
    "git reflog delete main@{1}",
    "git reflog \"$X\"",
    "cp a \"$DIR/refs/$NAME\"",
    "cp a \"$DIR\"/refs/h*/main",
    "cp a other/refs/tags/v1",
    "cp src/refs/a.rs other/refs/heads/main",
    // In a here-document.
    "bash <<'E'\ncd ../repo\ngit pull\nE",
    "bash <<E\n$X pull\nE",
    "python3 - <<'E'\nrun([\"git\", \"pull\"])\nE",
    "python3 - <<'E'\nopen(folder + \"/refs/heads/main\", \"w\")\nE",
    "python3 - <<E\nrun([\"$X\", \"pull\"])\nE",
    "python3 - <<'E' && git pull\nprint(1)\nE",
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
    "GH pr view 1",
    "GIT status",
    "python -c 'print(\"GitHub\")'",
    "python -c 'print(\"$X\")'",
    "cat .github/workflows/ci.yml .gitignore",
    "cargo test",
    "make release",
    "bash scripts/release.sh",
    "git archive --format=tar HEAD",
    "git check-ignore target",
    "git check-ignore -v src/refs/pulled.rs",
    "git reflog",
    "git reflog -3",
    "git reflog show main",
    "git check-attr -a a",
    "git cherry main",
    "git count-objects -v",
    "git diff-files",
    "git diff-index HEAD",
    "git merge-tree a b",
    "git name-rev HEAD",
    "git range-diff a b c",
    "git var GIT_EDITOR",
    "git whatchanged",
    "cat src/refs/pulled.rs other/refs/remotes/a",
    // In a here-document.
    "bash <<'E'\nset -e\ncargo test\ngit status\nE",
    "python3 - <<'E'\ntext = open(\"src/refs/a.rs\").read() # 3 digits, GitHub, git_dir\nE",
    "python3 - a.rs 2>&1 <<'E' | tail -3\nprint(1)\nE",
    "python3 <<E\nprint(1)\nE",
    "node <<'E'\nconsole.log(1)\nE",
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
