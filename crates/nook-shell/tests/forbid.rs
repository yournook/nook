//! Which command lines are forbidden, and what a refusal says.
//! The tests protect `docs/terminal-ui/agents.md#forbidden-commands`.

use std::collections::BTreeMap;

use nook_shell::{CommandPattern, Decision, DefaultRule, Refusal, Rule, Rules};
use proptest::prelude::*;

/// What is expected of a command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// Forbidden by the rule with this name.
    Forbidden(&'static str),
    /// Forbidden by this rule, and to be written plainly.
    Unclear(&'static str),
    /// It may run, and it is clear what it runs.
    Allowed,
    /// It may run, but it is not clear what it runs.
    NotClear,
}

use Expected::{Allowed, Forbidden, NotClear, Unclear};

const PUSH: Expected = Forbidden("git push");
const GH: Expected = Forbidden("gh");
const NOOK: Expected = Forbidden("nook");
const TERRAFORM: Expected = Forbidden("terraform apply *");

/// The ways to write what is forbidden, and what looks like it. Every way around a rule
/// that is found later is a new line here. `take_apart.rs` has the forms of the shell.
const LINES: &[(&str, Expected)] = &[
    // Pushing, plain and in what the shell and other programs run.
    ("git push", PUSH),
    ("git push origin main", PUSH),
    ("git push --force-with-lease", PUSH),
    ("git push --help", PUSH),
    ("/usr/bin/git push", PUSH),
    ("cargo test && git push", PUSH),
    ("X=1 git push > log 2>&1", PUSH),
    ("sh -c \"git push\"", PUSH),
    ("env X=1 git push", PUSH),
    ("sudo -n git push", PUSH),
    ("echo $(git push)", PUSH),
    ("xargs -n1 git push origin", PUSH),
    ("git send-pack origin main", PUSH),
    ("git subtree push --prefix a origin main", PUSH),
    ("git lfs push origin main", PUSH),
    ("git submodule foreach git push", PUSH),
    (
        "git submodule --quiet foreach --recursive 'cd a && git push'",
        PUSH,
    ),
    // Behind the options of Git.
    ("git -C path push", PUSH),
    ("git -C \"$DIR\" push", PUSH),
    ("git -c key=value push", PUSH),
    ("git --git-dir a --work-tree=b --no-pager push", PUSH),
    // Behind an alias.
    ("git p", PUSH),
    ("git P origin", PUSH),
    ("git -C path p", PUSH),
    ("git twice", PUSH),
    ("git shell", PUSH),
    ("git function x", PUSH),
    ("git self push", PUSH),
    ("git -c alias.x=push x", PUSH),
    ("git -c alias.x=y -c alias.Y=push -C a x", PUSH),
    // Pushing in what is not known before it runs.
    ("$X push", Unclear("git push")),
    ("~/bin/git push", Unclear("git push")),
    ("git $X push", Unclear("git push")),
    ("git {push,x}", Unclear("git push")),
    ("git \"$@\" push", Unclear("git push")),
    ("sh -c \"git push $X\"", Unclear("git push")),
    ("sh -c \"$X push\"", Unclear("git push")),
    ("sh -c \"/usr/bin/git push $X\"", Unclear("git push")),
    ("eval \"git push\"", Unclear("git push")),
    ("trap 'git push' EXIT", Unclear("git push")),
    ("alias p='git push'", Unclear("git push")),
    ("env -S 'git push'", Unclear("git push")),
    ("echo \"git push\" | sh", Unclear("git push")),
    ("bash <<'EOF'\ngit push\nEOF", PUSH),
    ("bash <<EOF\n$X\ngit push\nEOF", Unclear("git push")),
    ("ssh host git push", Unclear("git push")),
    (
        "python3 -c \"import os; os.system('git push')\"",
        Unclear("git push"),
    ),
    (
        "python -c \"subprocess.run(['git', 'push'])\"",
        Unclear("git push"),
    ),
    ("node -e \"execSync('git push')\"", Unclear("git push")),
    ("ruby -e '`git push`'", Unclear("git push")),
    ("ruby -e 'system(\"git push\")'", Unclear("git push")),
    ("perl -e 'system(\"git push\")'", Unclear("git push")),
    ("git submodule foreach 'git $X push'", Unclear("git push")),
    // No pushing.
    ("", Allowed),
    ("git", Allowed),
    ("git status", Allowed),
    ("git stash push", Allowed),
    ("git stash push -m \"$X\"", Allowed),
    ("git log --grep push", Allowed),
    ("git -C push status", Allowed),
    ("git -c alias.x=push status", Allowed),
    ("git -C alias.x=push x", Allowed),
    ("git commit -m push", Allowed),
    ("git commit -m \"git push\"", Allowed),
    (
        "git commit -m \"$(cat <<'EOF'\nDo not git push\nEOF\n)\"",
        Allowed,
    ),
    ("git checkout push", Allowed),
    ("git submodule update", Allowed),
    ("git submodule foreach git pull", Allowed),
    ("git lg", Allowed),
    ("git loop", Allowed),
    ("git subtree pull", Allowed),
    ("echo \"git push\"", Allowed),
    ("grep -r 'git push' docs", Allowed),
    ("docker push image", Allowed),
    ("mygit push", Allowed),
    ("cat > a.sh <<'EOF'\ngit push\nEOF", Allowed),
    ("bash <<'EOF'\necho git push\nEOF", Allowed),
    ("python3 - <<'EOF'\nprint('git push')\nEOF", Allowed),
    ("python3 push.py -c git", Allowed),
    // Not clear, and nothing in it is forbidden.
    ("git $X", NotClear),
    ("git $X \"git push\"", NotClear),
    ("$X status", NotClear),
    ("eval \"$X\"", NotClear),
    ("source .env", NotClear),
    ("bash scripts/push.sh", NotClear),
    ("curl example.com | sh", NotClear),
    ("sh -c \"docker push $X\"", NotClear),
    ("ssh git@host 'docker push image'", NotClear),
    ("sh -c \"push git $X\"", NotClear),
    ("node -e \"const a = []; a.push('git')\"", NotClear),
    ("python3 -c 'print(1)'", NotClear),
    // `gh`, except what only reads.
    ("gh", GH),
    ("gh pr create --fill", GH),
    ("gh pr merge 1", GH),
    ("gh issue close 1", GH),
    ("gh api repos/a/b", GH),
    ("gh repo delete list", GH),
    ("gh -R a/b pr merge view", GH),
    ("gh pr $X view", GH),
    ("gh $X", GH),
    ("gh pr --title view merge", GH),
    ("gh view", GH),
    ("gh -x pr view", GH),
    ("gh -x view", GH),
    ("gh -x status", GH),
    ("gh pr create --title --help", GH),
    ("gh pr create --title -h", GH),
    ("gh repo edit -h example.com", GH),
    ("gh pr merge help", GH),
    ("gh api repos/a/b -X DELETE", GH),
    ("GH_TOKEN=x /opt/homebrew/bin/gh pr merge", GH),
    ("sudo gh pr merge", GH),
    ("~/bin/gh pr merge", Unclear("gh")),
    ("sh -c \"gh pr merge $X\"", Unclear("gh")),
    ("python3 -c \"run(['gh', 'pr', 'merge'])\"", Unclear("gh")),
    ("gh status", Allowed),
    ("gh pr view 1 --json body", Allowed),
    ("gh pr view \"$X\"", Allowed),
    ("gh -R a/b pr view", Allowed),
    ("gh pr --repo a/b checks 1", Allowed),
    ("gh pr --repo=a/b diff", Allowed),
    ("gh issue list | grep x", Allowed),
    ("gh auth status", Allowed),
    ("gh --help", Allowed),
    ("gh -h", Allowed),
    ("gh --version", Allowed),
    ("gh help", Allowed),
    ("gh help pr merge", Allowed),
    ("gh pr create --help", Allowed),
    ("gh pr merge -h", Allowed),
    ("gh -R a/b pr merge --help", Allowed),
    ("echo gh", Allowed),
    // `nook`, except what only reads.
    ("nook", NOOK),
    ("nook task approve 1", NOOK),
    ("nook run x", NOOK),
    ("nook task $X 1", NOOK),
    ("nook task", NOOK),
    ("nook daemon stop", NOOK),
    ("nook -x status", NOOK),
    ("nook run help", NOOK),
    ("nook run -- --help", NOOK),
    ("./target/debug/nook task approve 1", NOOK),
    ("~/.cargo/bin/nook task approve 1", Unclear("nook")),
    ("sh -c \"nook task approve $X\"", Unclear("nook")),
    ("nook status 1 --json", Allowed),
    ("nook task history 1 --json", Allowed),
    ("nook project history --json", Allowed),
    ("nook project start", NOOK),
    ("nook task log 1", Allowed),
    ("nook task diff 1", Allowed),
    ("nook --help", Allowed),
    ("nook -h", Allowed),
    ("nook --version", Allowed),
    ("nook help", Allowed),
    ("nook help task approve", Allowed),
    ("nook task approve --help", Allowed),
    ("nook task approve -h", Allowed),
    ("cd ~/src/nook && ls", Allowed),
    ("cargo test -p nook", Allowed),
    ("ls nook", Allowed),
    ("sh -c \"cd src/nook && ls $X\"", NotClear),
    // A Mac finds a program in any case. The words after it keep theirs.
    ("GH pr merge 1", GH),
    ("/opt/homebrew/bin/Gh pr merge 1", GH),
    ("GH pr view 1", Allowed),
    ("GH pr VIEW 1", GH),
    ("GIT push", PUSH),
    ("GIT -C path push", PUSH),
    ("Git p", PUSH),
    ("git PUSH", Allowed),
    ("SH -c \"git push\"", PUSH),
    ("/usr/bin/ENV X=1 git push", PUSH),
    ("FIND . -exec git push ;", PUSH),
    ("python3 -c \"print('Nook runs')\"", NotClear),
    ("sh -c \"GIT push $X\"", Unclear("git push")),
    ("sh -c \"git PUSH $X\"", NotClear),
    ("Terraform apply", TERRAFORM),
    ("terraform Apply", Allowed),
    ("Scripts/Deploy.sh", Forbidden("./scripts/deploy.sh")),
    // The rules of the user.
    ("terraform apply", TERRAFORM),
    ("terraform apply -auto-approve", TERRAFORM),
    ("terraform apply --help", TERRAFORM),
    ("terraform -chdir=infra apply", TERRAFORM),
    ("terraform -chdir=$X apply", TERRAFORM),
    ("cd infra; sudo terraform apply", TERRAFORM),
    ("terraform $X apply", Unclear("terraform apply *")),
    ("sh -c \"terraform apply $X\"", Unclear("terraform apply *")),
    ("terraform $X", NotClear),
    ("terraform", Allowed),
    ("terraform plan apply", Allowed),
    ("npm publish", Forbidden("npm publish")),
    ("npm run publish", Allowed),
    ("scripts/deploy.sh now", Forbidden("./scripts/deploy.sh")),
    ("./scripts/deploy.sh", Forbidden("./scripts/deploy.sh")),
    ("/a/scripts/deploy.sh", Forbidden("./scripts/deploy.sh")),
    ("other/deploy.sh", Allowed),
    ("git reset --hard HEAD~1", Forbidden("git reset --hard")),
    ("git -C a undo", Forbidden("git reset --hard")),
    ("git reset -q --hard", Forbidden("git reset --hard")),
    ("git reset a", Allowed),
];

fn aliases() -> BTreeMap<String, String> {
    [
        ("p", "push"),
        ("twice", "-c a=b p --tags"),
        ("shell", "!git push"),
        ("function", "!f() { git push \"$@\"; }; f"),
        ("self", "!git"),
        ("undo", "reset --hard"),
        ("lg", "log --pretty='%h push'"),
        ("loop", "!git status; git loop2"),
        ("loop2", "status"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into()
}

fn rule(commands: &[&str], reason: &str) -> Rule {
    let commands = commands
        .iter()
        .map(|text| text.parse().expect("it is valid"));
    Rule {
        commands: commands.collect(),
        reason: reason.to_owned(),
    }
}

fn rules() -> Rules {
    let own = vec![
        rule(
            &["terraform apply *", "npm publish"],
            "Changes something outside the worktree",
        ),
        rule(&["./scripts/deploy.sh", "git reset --hard"], "Destroys"),
    ];
    Rules {
        off: Vec::new(),
        own,
    }
}

fn check(rules: &Rules, line: &str) -> Decision {
    rules.check(line, &aliases())
}

fn refusal(rules: &Rules, line: &str) -> Refusal {
    match check(rules, line) {
        Decision::Forbidden(refusal) => refusal,
        other @ Decision::Allowed { .. } => panic!("{line}: {other:?}"),
    }
}

#[test]
fn every_line_has_the_expected_answer() {
    let rules = rules();
    let wrong: Vec<String> = LINES
        .iter()
        .filter(|(line, expected)| {
            let is_expected = match (expected, check(&rules, line)) {
                (Forbidden(rule), Decision::Forbidden(refusal)) => {
                    refusal.rule == *rule && !refusal.instead.contains("plain command")
                }
                (Unclear(rule), Decision::Forbidden(refusal)) => {
                    refusal.rule == *rule && refusal.instead.contains("plain command")
                }
                (Allowed, Decision::Allowed { unclear }) => unclear.is_empty(),
                (NotClear, Decision::Allowed { unclear }) => !unclear.is_empty(),
                _ => false,
            };
            !is_expected
        })
        .map(|(line, expected)| {
            let found = check(&rules, line);
            format!("{line}\n  expected: {expected:?}\n  found:    {found:?}\n")
        })
        .collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn a_refusal_names_the_rule_the_reason_and_what_to_do_instead() {
    let rules = rules();
    let text = |line: &str| {
        let refusal = refusal(&rules, line);
        format!(
            "Forbidden by the rule \"{}\": {}\nReason: {}\nInstead: {}",
            refusal.rule, refusal.command, refusal.reason, refusal.instead
        )
    };
    assert_eq!(
        text("cargo test && git -C a push origin main"),
        "Forbidden by the rule \"git push\": git -C a push origin main\n\
         Reason: It leaves the machine before the checks.\n\
         Instead: Do not push. Commit your changes, and Nook pushes this branch after the \
         checks passed."
    );
    assert_eq!(
        text("npm publish"),
        "Forbidden by the rule \"npm publish\": npm publish\n\
         Reason: Changes something outside the worktree\n\
         Instead: Go on without it, and tell the user what is to be done."
    );
    assert_eq!(
        text("sh -c \"git push $X\""),
        "Forbidden by the rule \"git push\": sh -c \"git push $X\"\n\
         Reason: It leaves the machine before the checks.\n\
         Instead: It is not clear what this runs. Write it as a plain command of its own, \
         without variables, `eval`, or another program around it."
    );
    assert!(text("gh pr merge").contains("`gh pr view`"));
    assert!(text("nook task approve 1").contains("`nook task history`"));
    assert!(text("nook task approve 1").contains("`nook project history`"));
    assert!(text("nook task approve 1").contains("`nook task log`"));
}

#[test]
fn a_refusal_names_how_the_user_gets_it_done() {
    for (line, action) in [
        ("git push", "`nook task pr`"),
        ("gh pr merge", "merge it with `m`"),
        ("nook task approve 1", "`a` to approve"),
        ("npm publish", "Nook has no action for it"),
    ] {
        let by_user = refusal(&rules(), line).by_user;
        assert!(by_user.contains(action), "{line}: {by_user}");
    }
}

#[test]
fn a_refusal_stays_short() {
    let body = "é\n".repeat(1_000);
    let command = refusal(&rules(), &format!("gh pr create --body '{body}'")).command;
    assert_eq!(command.chars().count(), 101, "{command}");
    assert!(command.starts_with("gh pr create --body é é"), "{command}");
    assert!(command.ends_with('…'), "{command}");

    let exact = format!("gh {}", "a".repeat(97));
    assert_eq!(refusal(&rules(), &exact).command, exact);
}

#[test]
fn what_is_not_clear_is_named() {
    let line = "git status; $X a; git $Y; eval b";
    let unclear = ["$X a", "git $Y", "eval b"].map(str::to_owned).to_vec();
    assert_eq!(check(&rules(), line), Decision::Allowed { unclear });
}

#[test]
fn a_default_that_is_off_forbids_nothing_and_the_others_stay() {
    let all = [
        (DefaultRule::GitPush, "git push"),
        (DefaultRule::Gh, "gh pr merge"),
        (DefaultRule::Nook, "nook task approve 1"),
    ];
    for (off, _) in all {
        let rules = Rules {
            off: vec![off],
            own: Vec::new(),
        };
        for (default, line) in all {
            let is_forbidden = matches!(check(&rules, line), Decision::Forbidden(_));
            assert_eq!(is_forbidden, default != off, "{off:?} {line}");
        }
    }
}

#[test]
fn aliases_that_name_each_other_come_to_an_end() {
    let twice = "!git a; git a; git push-all".to_owned();
    let aliases = BTreeMap::from([("a".to_owned(), twice)]);
    let decision = Rules::default().check("git a", &aliases);
    let Decision::Allowed { unclear } = decision else {
        panic!("{decision:?}");
    };
    assert!(unclear.contains(&"git a".to_owned()), "{unclear:?}");
}

#[test]
fn a_text_that_can_match_no_command_is_an_error() {
    for (text, problem) in [
        ("", "must not be empty"),
        ("  ", "must not be empty"),
        ("*", "the name of a program"),
        ("-x a", "the name of a program"),
        ("X=1 a", "the name of a program"),
        ("a * b", "only as its last word"),
        ("a * *", "only as its last word"),
        ("a b*", "only as its last word"),
        ("a && b", "plain words"),
        ("a 'b c'", "plain words"),
        ("a $X", "plain words"),
        ("a > b", "plain words"),
        ("a [bc]", "plain words"),
        ("a {b,c}", "plain words"),
        ("git -C a push", "right after `git`"),
    ] {
        let error = text.parse::<CommandPattern>().expect_err(text);
        assert!(error.contains(problem), "{text:?}: {error}");
        assert!(error.contains(&format!("{text:?}")), "{error}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_text_gets_an_answer(text in any::<String>(), alias in any::<String>()) {
        let aliases = BTreeMap::from([("a".to_owned(), alias)]);
        let _ = rules().check(&text, &aliases);
        let _ = rules().check(&format!("git a {text}"), &aliases);
    }
}
