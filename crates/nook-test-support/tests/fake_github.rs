//! What a test reads of the fake GitHub while its `gh` still runs, and the other way round.

mod common;

use std::env;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::PathBuf;
use std::process::{Command, Output};

use common::with_small_files;
use nook_test_support::{FakeGitHub, Merge, TempHome, TestRepo, git, write_executable};
use serde_json::{Value, json};

const ISSUES: &str = "repos/yournook/app/issues";
const PULLS: &str = "repos/yournook/app/pulls";
const COMMENTS: &str = "repos/yournook/app/issues/1/comments";
const MERGE: &str = "repos/yournook/app/pulls/1/merge";

struct Fixture {
    home: TempHome,
    github: FakeGitHub,
    /// The last commit of `main` and of the branch `work`.
    head: String,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("code", "base\n");
        let head = repo.commit("init");
        github.be_origin_of(&repo);
        let branch = ["update-ref", "refs/heads/work", &head];
        git(&github.repository(), &branch);
        Self { home, github, head }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.path().join("github").join(name)
    }

    /// Lets `gh`, a command that runs it, send `request` with `method` to `path`.
    fn send(&self, mut gh: Command, method: &str, path: &str, request: &Value) -> Output {
        let input = self.home.path().join("input");
        fs::write(&input, request.to_string()).unwrap();
        gh.args(["api", "--hostname", "github.com", path])
            .args(["--method", method, "--input", "-"])
            .stdin(File::open(input).unwrap())
            .output()
            .expect("gh should run")
    }

    #[track_caller]
    fn sent(&self, method: &str, path: &str, request: &Value) {
        let output = self.send(Command::new(self.file("bin/gh")), method, path, request);
        assert!(output.status.success(), "{output:?}");
    }

    /// Like [`Fixture::sent`], but `gh` ends in the middle of the first file that is larger
    /// than a block, if there is one.
    fn send_with_small_files(&self, method: &str, path: &str, request: &Value) -> Output {
        let gh = with_small_files(&self.file("bin/gh"), 1);
        self.send(gh, method, path, request)
    }

    #[track_caller]
    fn sent_in_part(&self, method: &str, path: &str, request: &Value) {
        let output = self.send_with_small_files(method, path, request);
        assert!(!output.status.success(), "no write failed: {output:?}");
    }

    /// Checks that `change` replaces the files `names`: who has opened one before still
    /// reads all of the old text.
    #[track_caller]
    fn assert_replaces(&self, names: &[&str], change: impl FnOnce(&FakeGitHub)) {
        let open = |name: &&str| {
            fs::write(self.file(name), "before").unwrap();
            File::open(self.file(name)).unwrap()
        };
        let opened: Vec<File> = names.iter().map(open).collect();

        change(&self.github);

        for (name, mut opened) in names.iter().zip(opened) {
            let mut text = String::new();
            opened.read_to_string(&mut text).unwrap();
            assert_eq!(text, "before", "{name} was written in place");
            let now = fs::read_to_string(self.file(name)).unwrap();
            assert_ne!(now, "before", "{name} was not written");
        }
    }
}

fn pull_request(body: &str) -> Value {
    json!({ "base": "main", "body": body, "draft": false, "head": "work", "title": "t" })
}

/// Larger than a block.
fn long() -> String {
    "long ".repeat(1000)
}

#[test]
fn what_an_issue_or_a_pull_request_was_opened_with_is_there_only_once_it_is_whole() {
    let fixture = Fixture::new();
    let github = &fixture.github;

    let issue = json!({ "body": long(), "title": "t" });
    fixture.sent_in_part("POST", ISSUES, &issue);
    assert_eq!(github.opened_issues(), Vec::<Value>::new());
    fixture.sent("POST", ISSUES, &issue);
    assert_eq!(github.opened_issues(), [issue]);

    let request = pull_request(&long());
    fixture.sent_in_part("POST", PULLS, &request);
    assert_eq!(github.pull_requests(), Vec::<String>::new());
    fixture.sent("POST", PULLS, &request);
    assert_eq!(github.pull_requests(), [request.to_string()]);
}

#[test]
fn a_comment_or_a_merge_is_there_only_once_it_is_whole() {
    let fixture = Fixture::new();
    let github = &fixture.github;
    assert_eq!(github.open("work"), 1);

    fixture.sent("POST", COMMENTS, &json!({ "body": "short" }));
    fixture.sent_in_part("POST", COMMENTS, &json!({ "body": long() }));
    assert_eq!(github.comments(1), ["short"]);

    let merge = |text: &str| json!({ "commit_message": text, "merge_method": "squash", "sha": fixture.head });
    fixture.sent("PUT", MERGE, &merge("short"));
    fixture.sent_in_part("PUT", MERGE, &merge(&long()));
    assert_eq!(github.merges(), [merge("short")]);
}

#[test]
fn github_lists_a_pull_request_only_once_it_is_whole() {
    let mut cut = 0;
    // What GitHub says about the pull request is a bit longer than such a request. So for
    // one of the two sizes of a block, the request still fits and the other file does not.
    for block in [512, 1024] {
        let fixture = Fixture::new();
        let request = |title: &str| json!({ "head": "work", "title": title });
        let title = "t".repeat(block - request("").to_string().len());
        fixture.send_with_small_files("POST", PULLS, &request(&title));

        let output = Command::new(fixture.file("bin/gh"))
            .args(["api", "--hostname", "github.com"])
            .arg(format!("{PULLS}?state=open&head=yournook%3Awork"))
            .output()
            .expect("gh should run");

        assert!(output.status.success(), "{output:?}");
        let listed: Vec<Value> = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {output:?}"));
        match &listed[..] {
            [] => cut += fixture.github.pull_requests().len(),
            [listed] => assert_eq!(listed["title"], title),
            more => panic!("{more:?}"),
        }
    }
    assert_eq!(cut, 1, "gh never ended in the middle of the file");
}

#[test]
fn gh_replaces_a_file_and_never_writes_into_it() {
    let fixture = Fixture::new();

    fixture.assert_replaces(&["pulls/1.head", "pulls/1.request"], |_| {
        fixture.sent("POST", PULLS, &pull_request(""));
    });
    fixture.assert_replaces(&["pulls/1.merged-head", "pulls/1.state"], |_| {
        let merge = json!({ "merge_method": "squash", "sha": fixture.head });
        fixture.sent("PUT", MERGE, &merge);
    });
    fixture.assert_replaces(&["pulls/1.state"], |_| {
        let path = format!("{PULLS}/1");
        fixture.sent("PATCH", &path, &json!({ "state": "closed" }));
    });
}

/// A daemon asks `gh` again and again while a test changes what GitHub says.
#[test]
fn a_test_replaces_a_file_that_gh_may_be_reading() {
    let fixture = Fixture::new();
    assert_eq!(fixture.github.open("work"), 1);
    let checks = format!("pulls/1.checks-{}", fixture.head);

    fixture.assert_replaces(&[&checks], |github| github.set_checks(1, &[("test", None)]));
    fixture.assert_replaces(&["logs/100"], |github| github.set_job_log(100, "log"));
    fixture.assert_replaces(&["fails"], |github| github.fail(Some("why")));
    fixture.assert_replaces(&["pulls/1.state"], |github| github.close(1));
    fixture.assert_replaces(&["pulls/1.merged-head", "pulls/1.state"], |github| {
        github.merge(1, Merge::Squash);
    });
}

/// It remembers for two commits whether they conflict, and says it anew for each other commit.
#[test]
fn whether_there_is_a_conflict_follows_every_commit_of_both_branches() {
    let fixture = Fixture::new();
    let github = &fixture.github;
    assert_eq!(github.open("work"), 1);
    let repo = TestRepo::at(fixture.home.path().join("repo"));
    let remote = github.repository();
    // Moves `branch` on GitHub to a commit on top of the first one with this `code`.
    let moves = |branch: &str, code: &str| {
        repo.git(&["checkout", "-q", "--detach", &fixture.head]);
        repo.write("code", code);
        let commit = repo.commit(code);
        let to = format!("HEAD:refs/heads/{branch}");
        repo.git(&["push", "-q", "-f", remote.to_str().unwrap(), &to]);
        commit
    };
    let request = json!({
        "query": "repository: repository( p1: pullRequest(number: 1)",
        "variables": { "name": "App", "owner": "YourNook" },
    });
    let input = fixture.home.path().join("asked");
    fs::write(&input, request.to_string()).unwrap();
    let path = env::var("PATH").unwrap();
    let asked_with = |path: &str| {
        let output = Command::new(fixture.file("bin/gh"))
            .args(["api", "--hostname", "github.com", "graphql", "--input", "-"])
            .env("PATH", path)
            .stdin(File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        let pull = &answer["data"]["repository"]["p1"];
        let says = [&pull["mergeable"], &pull["mergeStateStatus"]];
        let says = says.map(|word| word.as_str().unwrap().to_owned());
        let commits = [&pull["headRefOid"], &pull["baseRef"]["target"]["oid"]];
        (says, commits.map(|oid| oid.as_str().unwrap().to_owned()))
    };
    let asked = || asked_with(&path);
    let clean = ["MERGEABLE", "CLEAN"].map(str::to_owned);
    let conflict = ["CONFLICTING", "DIRTY"].map(str::to_owned);
    let first = fixture.head.clone();

    let work = moves("work", "mine\n");
    let main = moves("main", "theirs\n");
    for _ in 0..2 {
        let commits = [work.clone(), main.clone()];
        assert_eq!(asked(), (conflict.clone(), commits));
    }

    let solved = moves("work", "theirs\n");
    // A git that fails, such as without memory, says nothing about the next answer.
    let broken = fixture.home.path().join("broken");
    fs::create_dir(&broken).unwrap();
    write_executable(&broken.join("git"), "#!/bin/sh\nexit 128\n");
    asked_with(&format!("{}:{path}", broken.display()));
    for _ in 0..2 {
        let commits = [solved.clone(), main.clone()];
        assert_eq!(asked(), (clean.clone(), commits));
    }

    // The other branch moves, and the first commits come again.
    git(&remote, &["update-ref", "refs/heads/work", &work]);
    assert_eq!(asked().0, conflict);
    git(&remote, &["update-ref", "refs/heads/main", &first]);
    let answer = (clean, [work, first]);
    assert_eq!(asked(), answer);

    // No branch has a file of its own then.
    git(&remote, &["pack-refs", "--all"]);
    assert!(!remote.join("refs/heads/main").exists());
    assert_eq!(asked(), answer);
}

/// Those of the original belong to a test that may be gone, and end instead of waiting.
#[test]
fn the_programs_of_a_copied_github_are_those_of_the_test_that_has_it() {
    let Fixture { home, .. } = Fixture::new();
    let github = home.path().join("github");
    let programs = [
        "bin/gh",
        "bin/ssh",
        "app.git/hooks/pre-receive",
        "app.git/hooks/post-receive",
    ];
    let read = |name: &str| fs::read_to_string(github.join(format!("{name}.body"))).unwrap();
    let written = programs.map(read);
    for name in programs {
        fs::write(github.join(format!("{name}.body")), "#!/bin/sh\nexit 1\n").unwrap();
    }

    let copied = FakeGitHub::at(home.path());

    assert_eq!(programs.map(read), written);
    assert_eq!(copied.open("work"), 1);
}

/// A test that fails can leave a `gh` or a push that waits, and nobody would end it anymore.
#[test]
fn nothing_waits_for_github_once_the_test_is_over() {
    let Fixture { home, github, .. } = Fixture::new();
    github.hang(true);
    github.hang_jobs(true);
    github.hold_pushes(true);
    assert!(!github.a_job_hangs(), "nobody has asked yet");
    fs::write(github.held("late"), "").unwrap();
    let waits_for = ["hangs", "hangs-jobs", "holds-pushes", "held-late"];
    let there = || waits_for.map(|name| home.path().join("github").join(name).exists());
    assert_eq!(there(), [true; 4]);

    drop(github);
    assert_eq!(there(), [false; 4]);
}

/// Tests name the job of a check by this number.
#[test]
fn a_job_has_the_number_of_its_pull_request_and_of_its_check() {
    let fixture = Fixture::new();
    let branch = ["update-ref", "refs/heads/other", &fixture.head];
    git(&fixture.github.repository(), &branch);
    assert_eq!(fixture.github.open("work"), 1);
    assert_eq!(fixture.github.open("other"), 2);
    fixture
        .github
        .set_checks(2, &[("lint", None), ("test", None)]);

    let checks = fixture.file(&format!("pulls/2.checks-{}", fixture.head));
    let checks: Value = serde_json::from_slice(&fs::read(checks).unwrap()).unwrap();
    let text = checks.to_string();
    assert!(
        text.contains("/job/200\"") && text.contains("/job/201\""),
        "{text}"
    );
}
