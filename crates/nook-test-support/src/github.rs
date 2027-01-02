use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use crate::agent::write_executable;
use crate::git::{git, without_maintenance};
use crate::process::output;
use crate::repo::TestRepo;
use crate::shared::{copy, once};
use crate::shell::wait_while_exists;

/// The title is the last field of the request for a pull request.
///
/// The commits and whether they conflict come from the repository, and the rest from files that
/// hold what a test has set. Checks belong to the commit that they were set for.
const GH: &str = include_str!("gh.sh");

/// It gets the host and the command as arguments.
const SSH: &str = "#!/bin/sh\nexec \"${2%% *}\" '{dir}/app.git'\n";

/// A login shell reads it last, so that the fakes come first in `PATH`.
const PROFILE: &str = "PATH='{dir}/bin':$PATH\nGIT_SSH_COMMAND='{dir}/bin/ssh'\n\
                       GIT_SSH_VARIANT=simple\nexport PATH GIT_SSH_COMMAND GIT_SSH_VARIANT\n";

const PRE_RECEIVE: &str = "#!/bin/sh\ntouch '{dir}/push-arrived'\n{wait_while_pushes_are_held}\n";

const POST_RECEIVE: &str = "#!/bin/sh\ncat >> '{dir}/pushes'\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    Commit,
    Squash,
    Rebase,
}

/// What an app does for a commit, also if it has no check.
#[derive(Debug, Clone, Copy)]
pub struct Suite {
    pub app: &'static str,
    /// In the words of GitHub, such as `CANCELLED`, or `None` while it is queued.
    pub ended: Option<&'static str>,
    /// The name of the workflow, if the app is GitHub Actions.
    pub workflow: Option<&'static str>,
}

impl Suite {
    fn json(&self) -> Value {
        let run = { self.workflow }.map(|name| json!({ "workflow": { "name": name } }));
        json!({
            "status": if self.ended.is_some() { "COMPLETED" } else { "QUEUED" },
            "conclusion": self.ended,
            "app": { "slug": self.app },
            "workflowRun": run,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LabeledIssue {
    pub number: u64,
    /// As `owner/name`, which is another one if the issue was moved.
    pub repository: &'static str,
    pub title: &'static str,
    pub body: &'static str,
    /// What its author `mika` is to the repository.
    pub role: &'static str,
    pub labels: &'static [&'static str],
    pub blocked_by: &'static [(&'static str, u64)],
    pub is_open: bool,
    /// In the words of GitHub, if it is not open.
    pub closed_as: &'static str,
    /// Whether the list has it, if it is open.
    pub is_listed: bool,
    /// The second of its last change.
    pub changed: u8,
}

impl LabeledIssue {
    #[must_use]
    pub const fn new(number: u64) -> Self {
        Self {
            number,
            repository: "yournook/app",
            title: "Fix it",
            body: "",
            role: "MEMBER",
            labels: &["nook"],
            blocked_by: &[],
            is_open: true,
            closed_as: "COMPLETED",
            is_listed: true,
            changed: 0,
        }
    }

    fn json(&self) -> Value {
        let whole =
            |nodes: Vec<Value>| json!({ "pageInfo": { "hasNextPage": false }, "nodes": nodes });
        let labels = self.labels.iter().map(|name| json!({ "name": name }));
        let blockers = self.blocked_by.iter().map(|(repository, number)| {
            json!({ "number": number, "repository": { "nameWithOwner": repository } })
        });
        json!({
            "number": self.number,
            "url": format!("https://github.com/{}/issues/{}", self.repository, self.number),
            "title": self.title,
            "state": if self.is_open { "OPEN" } else { "CLOSED" },
            "stateReason": if self.is_open { None } else { Some(self.closed_as) },
            "authorAssociation": self.role,
            "updatedAt": format!("2026-01-01T00:00:{:02}Z", self.changed),
            "author": { "login": "mika" },
            "repository": { "nameWithOwner": self.repository },
            "labels": whole(labels.collect()),
            "blockedBy": whole(blockers.collect()),
            "body": self.body,
        })
    }
}

/// A GitHub that is a directory, with a `gh` and an `ssh` that reach it. Nothing leaves the
/// machine.
///
/// A daemon finds both if its `SHELL` is `/bin/sh` and its `HOME` is the one given to
/// [`FakeGitHub::new`].
#[derive(Debug)]
pub struct FakeGitHub {
    dir: PathBuf,
}

impl FakeGitHub {
    pub const URL: &str = "git@github.com:yournook/app.git";

    /// The repository is empty. Also writes the `.profile` of `home`.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        let dir = home.join("github");
        for part in ["bin", "pulls", "issues", "opened", "logs"] {
            fs::create_dir_all(dir.join(part)).expect("the directory should be created");
        }
        let empty = once("init-bare", |new| {
            git(new, &["init", "-q", "--bare", "-b", "main"]);
            without_maintenance(new);
        });
        copy(&empty, &dir.join("app.git"));
        let path = dir.to_str().expect("the path should be UTF-8");
        let profile = PROFILE.replace("{dir}", path);
        fs::write(home.join(".profile"), profile).expect("the profile should be written");
        let github = Self::at(home);
        github.allow_merges([true; 3], "MERGE");
        github.write_for_the_queue("Merge it", "\"SQUASH\"");
        github
    }

    /// The `home` is a [copy](crate::TempHome::copy_of). The programs are written anew, because
    /// each belongs to the test that wrote it, and does not wait for anything once that is gone.
    #[must_use]
    pub fn at(home: &Path) -> Self {
        let dir = home.join("github");
        let hooks = dir.join("app.git/hooks");
        fs::create_dir_all(&hooks).expect("the directory should be created");
        let path = dir.to_str().expect("the path should be UTF-8");
        for (file, text) in [
            (dir.join("bin/gh"), GH),
            (dir.join("bin/ssh"), SSH),
            (hooks.join("pre-receive"), PRE_RECEIVE),
            (hooks.join("post-receive"), POST_RECEIVE),
        ] {
            let hangs = wait_while_exists("\"$dir/hangs\"");
            let holds = wait_while_exists("'{dir}/holds-pushes'");
            let is_held = wait_while_exists("\"$held\"");
            let text = text
                .replace("{wait_while_it_hangs}", &hangs)
                .replace("{wait_while_it_is_held}", &is_held)
                .replace("{wait_while_pushes_are_held}", &holds)
                .replace("{dir}", path);
            write_executable(&file, &text);
        }
        Self { dir }
    }

    /// As if `main` of `repo` had been pushed before. It is no push that [`pushes`](Self::pushes)
    /// has.
    ///
    /// It writes what `git remote add` and `git push` write, and starts no process.
    pub fn be_origin_of(&self, repo: &TestRepo) {
        let local = repo.path().join(".git");
        let config = local.join("config");
        let mut text = fs::read_to_string(&config).expect("the config should be read");
        text += "[remote \"origin\"]\n\turl = ";
        text += Self::URL;
        text += "\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n";
        fs::write(config, text).expect("the config should be written");
        let remote = self.repository();
        copy(&local.join("objects"), &remote.join("objects"));
        let main = repo.head() + "\n";
        let tracking = local.join("refs/remotes/origin");
        fs::create_dir_all(&tracking).expect("the directory should be created");
        for file in [remote.join("refs/heads/main"), tracking.join("main")] {
            fs::write(file, &main).expect("the ref should be written");
        }
    }

    #[must_use]
    pub fn repository(&self) -> PathBuf {
        self.dir.join("app.git")
    }

    #[must_use]
    pub fn branch(&self, branch: &str) -> Option<String> {
        let name = format!("refs/heads/{branch}");
        let args = ["for-each-ref", "--format=%(objectname)", &name];
        let found = git(&self.repository(), &args);
        (!found.is_empty()).then_some(found)
    }

    /// Each as the old commit, the new one, and the name of the ref.
    #[must_use]
    pub fn pushes(&self) -> Vec<String> {
        self.lines("pushes")
    }

    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.lines("requests")
    }

    #[must_use]
    pub fn pull_requests(&self) -> Vec<String> {
        let mut all = Vec::new();
        loop {
            let file = self.dir.join(format!("pulls/{}.request", all.len() + 1));
            if !file.exists() {
                return all;
            }
            all.push(fs::read_to_string(file).expect("the request should be read"));
        }
    }

    /// In order. The first one is #61.
    #[must_use]
    pub fn opened_issues(&self) -> Vec<Value> {
        let mut all = Vec::new();
        loop {
            let file = self.dir.join(format!("opened/{}.json", all.len() + 61));
            if !file.exists() {
                return all;
            }
            let text = fs::read_to_string(file).expect("the request should be read");
            all.push(serde_json::from_str(&text).expect("the request should be JSON"));
        }
    }

    /// GitHub refuses every new issue, as it does where issues are turned off.
    pub fn refuse_issues(&self, refuses: bool) {
        self.set("no-issues", refuses.then_some(""));
    }

    /// Each as its number, title, text, and labels, from the newest on. As on GitHub, there are 100
    /// on a page. #9999 is a pull request.
    pub fn set_issues(&self, issues: &[(u64, &str, &str, &[&str])]) {
        let entry = |&(number, title, body, labels): &(u64, &str, &str, &[&str])| {
            let labels: Vec<Value> = labels.iter().map(|name| json!({ "name": name })).collect();
            json!({
                "number": number,
                "html_url": format!("https://github.com/yournook/app/issues/{number}"),
                "title": title,
                "body": if body.is_empty() { Value::Null } else { body.into() },
                "labels": labels,
                "state": "open",
            })
        };
        // GitHub lists a pull request as an issue too.
        let pull_request = json!({
            "number": 9999,
            "html_url": "https://github.com/yournook/app/pull/9999",
            "title": "A pull request is no issue",
            "body": null,
            "labels": [],
            "state": "open",
            "pull_request": {},
        });
        let entries: Vec<Value> = [pull_request]
            .into_iter()
            .chain(issues.iter().map(entry))
            .collect();
        let pages = self.dir.join("issues");
        fs::remove_dir_all(&pages).expect("the old pages should be removed");
        fs::create_dir(&pages).expect("the directory should be created");
        for (page, entries) in (1..).zip(entries.chunks(100)) {
            let file = pages.join(format!("{page}.json"));
            let text = Value::from(entries).to_string();
            self.write_whole(&file, &text);
        }
        for entry in &entries {
            let file = pages.join(format!("issue-{}.json", entry["number"]));
            self.write_whole(&file, &entry.to_string());
        }
    }

    /// As on GitHub, there are 100 on a page. A repository other than `yournook/app` lists none.
    pub fn set_labeled_issues(&self, issues: &[LabeledIssue]) {
        let dir = self.dir.join("labeled");
        if dir.exists() {
            fs::remove_dir_all(&dir).expect("the old issues should be removed");
        }
        fs::create_dir(&dir).expect("the directory should be created");
        for issue in issues {
            let file = dir.join(format!("{}.json", issue.number));
            self.write_whole(&file, &issue.json().to_string());
        }
        let labels: BTreeSet<&str> = { issues.iter() }
            .flat_map(|issue| issue.labels)
            .copied()
            .collect();
        for label in labels {
            let listed: Vec<Value> = { issues.iter() }
                .filter(|issue| issue.is_open && issue.is_listed && issue.labels.contains(&label))
                .map(LabeledIssue::json)
                .collect();
            let pages = dir.join(label);
            fs::create_dir(&pages).expect("the directory should be created");
            let count = listed.len().div_ceil(100);
            for (page, nodes) in (1..).zip(listed.chunks(100)) {
                let next = (page < count).then(|| (page + 1).to_string());
                let info = json!({ "hasNextPage": next.is_some(), "endCursor": next });
                let text = json!({ "pageInfo": info, "nodes": nodes }).to_string();
                self.write_whole(&pages.join(format!("{page}.json")), &text);
            }
        }
    }

    /// GitHub cannot read a part of this page, until it is `None`. It still sends the rest, and
    /// answers everything else in the request.
    pub fn break_issue_page(&self, page: Option<u64>) {
        self.set("broken-page", page.map(|page| page.to_string()).as_deref());
    }

    /// GitHub cannot read this labeled issue for those who ask for it by its number. It does not
    /// say that there is no such issue.
    pub fn break_issue(&self, number: Option<u64>) {
        self.set(
            "broken-issue",
            number.map(|number| number.to_string()).as_deref(),
        );
    }

    /// Those that were asked for one by one, with their texts.
    #[must_use]
    pub fn named_issues(&self) -> Vec<u64> {
        let number = |line: String| line.parse().expect("it should be a number");
        self.lines("named").into_iter().map(number).collect()
    }

    /// Only those who ask for it by its number see that.
    pub fn close_issue(&self, number: u64) {
        self.change_issue(number, &[("state", json!("closed"))]);
    }

    /// Only those who ask for it by its number see that. GitHub remembers that there was one,
    /// except for GraphQL.
    pub fn delete_issue(&self, number: u64) {
        self.set(&format!("issues/deleted-{number}"), Some(""));
        let file = self.dir.join(format!("issues/issue-{number}.json"));
        fs::remove_file(file).expect("the issue should be there");
    }

    /// As `owner/name`. GitHub still finds it by its old name, but `gh` cannot send anything there.
    pub fn rename(&self, name: &str) {
        self.set("renamed", Some(name));
    }

    /// The new login did not write the comments that there are, and must not change those of
    /// others, unless [`Self::allow_foreign_changes`] says so.
    pub fn switch_login(&self) {
        let issues = fs::read_dir(self.dir.join("commented"))
            .into_iter()
            .flatten();
        for issue in issues {
            let issue = issue.expect("the directory should be read").path();
            for comment in fs::read_dir(issue).expect("the directory should be read") {
                let comment = comment.expect("the directory should be read").path();
                self.write_whole(&comment.with_extension("foreign"), "");
            }
        }
    }

    /// One who may write to the repository can change the comments of others.
    pub fn allow_foreign_changes(&self) {
        self.set("changes-all", Some(""));
    }

    /// Every change of a comment on an issue fails, as if GitHub had a fault. New comments still
    /// work.
    pub fn break_comment_changes(&self, breaks: bool) {
        self.set("breaks-changes", breaks.then_some(""));
    }

    /// An issue gets this label for each name that differs only in its case.
    pub fn have_label(&self, name: &str) {
        self.set("repository-label", Some(name));
    }

    /// By their IDs, those of the login and of others.
    #[must_use]
    pub fn issue_comments(&self, number: u64) -> BTreeMap<u64, String> {
        let dir = self.dir.join(format!("commented/{number}"));
        let files = fs::read_dir(dir).into_iter().flatten();
        let paths = files.map(|file| file.expect("the directory should be read").path());
        paths
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "body")
            })
            .map(|path| {
                let id = path.file_stem().and_then(|id| id.to_str()?.parse().ok());
                let text = fs::read_to_string(&path).expect("the comment should be read");
                let body = serde_json::from_str(&text).expect("the comment should be a text");
                (id.expect("the name should be a number"), body)
            })
            .collect()
    }

    pub fn add_foreign_comment(&self, number: u64, id: u64, body: &str) {
        let dir = self.dir.join(format!("commented/{number}"));
        fs::create_dir_all(&dir).expect("the directory should be created");
        self.write_whole(&dir.join(format!("{id}.foreign")), "");
        self.write_whole(&dir.join(format!("{id}.body")), &json!(body).to_string());
    }

    pub fn delete_comment(&self, number: u64, id: u64) {
        let file = self.dir.join(format!("commented/{number}/{id}.body"));
        fs::remove_file(file).expect("the comment should be there");
    }

    /// Those that `gh` set and did not remove, sorted.
    #[must_use]
    pub fn issue_labels(&self, number: u64) -> Vec<String> {
        let dir = self.dir.join(format!("issue-labels/{number}"));
        let files = fs::read_dir(dir).into_iter().flatten();
        let name = files.map(|file| file.expect("the directory should be read").file_name());
        let mut labels: Vec<_> = name
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        labels.sort();
        labels
    }

    pub fn refuse_labels(&self, why: Option<&str>) {
        self.set("refuses-labels", why);
    }

    /// GitHub answers every new label as if the issue were not there.
    pub fn lose_labels(&self, loses: bool) {
        self.set("loses-labels", loses.then_some(""));
    }

    /// The answers about comments, labels, merges, and runs of failed jobs get lost after GitHub has done
    /// what was asked, until it is called with `false`.
    pub fn lose_answers(&self, loses: bool) {
        self.set("loses-answers", loses.then_some(""));
    }

    /// It has the page `url` and the number `now` there. `gh` follows GitHub and shows that one.
    pub fn move_issue(&self, number: u64, url: &str, now: u64) {
        self.change_issue(number, &[("html_url", json!(url)), ("number", json!(now))]);
    }

    fn change_issue(&self, number: u64, changes: &[(&str, Value)]) {
        let file = self.dir.join(format!("issues/issue-{number}.json"));
        let text = fs::read_to_string(&file).expect("the issue should be there");
        let mut issue: Value = serde_json::from_str(&text).expect("the issue should be JSON");
        for (field, value) in changes {
            issue[*field] = value.clone();
        }
        self.write_whole(&file, &issue.to_string());
    }

    /// GitHub has the `branch` already. Returns the number.
    #[must_use]
    pub fn open(&self, branch: &str) -> u64 {
        let request =
            json!({ "base": "main", "body": "", "draft": false, "head": branch, "title": "t" });
        let request_file = self.dir.join("request");
        fs::write(&request_file, request.to_string()).expect("the request should be written");
        let mut gh = Command::new(self.dir.join("bin/gh"));
        gh.args([
            "api",
            "--hostname",
            "github.com",
            "repos/yournook/app/pulls",
        ])
        .args(["--method", "POST", "--input", "-"])
        .stdin(File::open(&request_file).expect("the request should be there"));
        let output = output(&mut gh).expect("gh should run");
        let answer: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("refused: {}", String::from_utf8_lossy(&output.stderr)));
        answer["number"].as_u64().expect("it has a number")
    }

    /// For the last commit, each as its name and its conclusion, or `None` while it runs. The job
    /// of the check at `index` has the number `100 * number + index`.
    pub fn set_checks(&self, number: u64, checks: &[(&str, Option<&str>)]) {
        let checks: Vec<_> = { (100 * number..).zip(checks) }
            .map(|(job, &(name, conclusion))| (job, name, conclusion))
            .collect();
        self.set_checks_of_jobs(number, &checks);
    }

    /// Each check has the number of its job first. One with the number 0 is of another app than
    /// GitHub Actions.
    pub fn set_checks_of_jobs(&self, number: u64, checks: &[(u64, &str, Option<&str>)]) {
        let has_ended = !self.dir.join("runs-stay-open").exists()
            && checks.iter().all(|check| check.2.is_some());
        let check = |(job, name, conclusion): &(u64, &str, Option<&str>)| {
            let app = if *job == 0 { "other" } else { "github-actions" };
            json!({
                "__typename": "CheckRun",
                "name": name,
                "status": if conclusion.is_some() { "COMPLETED" } else { "IN_PROGRESS" },
                "conclusion": conclusion,
                "databaseId": job,
                "detailsUrl": format!("https://github.com/yournook/app/actions/runs/1/job/{job}"),
                "checkSuite": {
                    "status": if has_ended { "COMPLETED" } else { "IN_PROGRESS" },
                    "app": { "slug": app },
                },
            })
        };
        let nodes: Vec<Value> = checks.iter().map(check).collect();
        let outcomes = checks.iter().map(|check| check.2);
        self.set_rollup(number, outcomes, &nodes);
    }

    /// GitHub says for all of them together what the worst one says.
    fn set_rollup<'a>(
        &self,
        number: u64,
        outcomes: impl Iterator<Item = Option<&'a str>>,
        nodes: &[Value],
    ) {
        let (mut has_failed, mut runs) = (false, false);
        for outcome in outcomes {
            match outcome {
                Some("SUCCESS" | "NEUTRAL" | "SKIPPED") => {}
                None | Some("PENDING" | "EXPECTED") => runs = true,
                Some(_) => has_failed = true,
            }
        }
        let state = match (has_failed, runs) {
            (true, _) => "FAILURE",
            (false, true) => "PENDING",
            (false, false) => "SUCCESS",
        };
        let rollup = json!({ "state": state, "contexts": list(nodes) });
        let head = self.branch(&self.head(number));
        let head = head.expect("the branch of the pull request should exist");
        self.set_part(number, &format!("checks-{head}"), &rollup);
    }

    /// The checks that are set from now on belong to runs that go on also after all of them have
    /// ended.
    pub fn leave_runs_open(&self, open: bool) {
        self.set("runs-stay-open", open.then_some(""));
    }

    /// The `base` goes into the answer as it is, so without quotes and backslashes. What GitHub
    /// merges into is still `main`.
    pub fn set_base(&self, number: u64, base: &str) {
        self.write_whole(&self.part(number, "base"), base);
    }

    /// Each has its context, its state, and the address of its page. The last commit has no other
    /// check then.
    pub fn set_statuses(&self, number: u64, statuses: &[(&str, &str, &str)]) {
        let status = |(context, state, url): &(&str, &str, &str)| {
            json!({
                "__typename": "StatusContext", "context": context, "state": state,
                "targetUrl": url,
            })
        };
        let nodes: Vec<Value> = statuses.iter().map(status).collect();
        self.set_rollup(number, statuses.iter().map(|it| Some(it.1)), &nodes);
    }

    pub fn set_draft(&self, number: u64, is_draft: bool) {
        self.set_part(number, "draft", &json!(is_draft));
    }

    pub fn set_job_log(&self, job: u64, text: &str) {
        self.write_whole(&self.dir.join(format!("logs/{job}")), text);
    }

    /// An old `gh` prints the log of a job as it is and has no option for that. Otherwise it is as
    /// 2.107.0, which refuses to print escape sequences without the option.
    pub fn use_old_gh(&self, is_old: bool) {
        self.set("old-gh", is_old.then_some(""));
    }

    /// Each as the ID of the review, the person, and `APPROVED` or `CHANGES_REQUESTED`.
    pub fn set_reviews(&self, number: u64, reviews: &[(&str, &str, &str)]) {
        let opinion = |(id, author, state): &(&str, &str, &str)| json!({ "id": id, "state": state, "author": { "login": author } });
        let nodes: Vec<Value> = reviews.iter().map(opinion).collect();
        self.set_part(number, "opinions", &list(&nodes));
    }

    /// Each as its author, file, line, text, and whether it is resolved.
    pub fn set_line_comments(&self, number: u64, comments: &[(&str, &str, u64, &str, bool)]) {
        let thread = |(author, path, line, body, is_resolved): &(&str, &str, u64, &str, bool)| {
            let said = said(author, "MEMBER", body);
            json!({
                "isResolved": is_resolved,
                "path": path,
                "line": line,
                "comments": list(&[said]),
            })
        };
        let nodes: Vec<Value> = comments.iter().map(thread).collect();
        self.set_part(number, "threads", &list(&nodes));
    }

    /// Each as its author, what they are to the repository, such as `OWNER` or `NONE`, and its
    /// text.
    pub fn set_comments(&self, number: u64, comments: &[(&str, &str, &str)]) {
        let comments = comments.iter();
        let nodes: Vec<Value> = comments
            .map(|(author, association, body)| said(author, association, body))
            .collect();
        self.set_part(number, "comments", &list(&nodes));
    }

    pub fn leave_conflicts_undecided(&self, undecided: bool) {
        self.set("undecided", undecided.then_some(""));
    }

    pub fn merge(&self, number: u64, how: Merge) {
        let head = self.branch(&self.head(number));
        self.merge_commit(number, &head.expect("the branch should exist"), how);
    }

    /// From now on, a pull request that lacks commits of its base branch is not merged.
    pub fn require_up_to_date(&self) {
        self.set("needs-up-to-date", Some(""));
        self.say_of_the_rule(Some(true));
    }

    /// What GitHub says if it is asked whether there is such a rule, whatever it does. With `None`,
    /// the login has no right to see that.
    pub fn say_of_the_rule(&self, strict: Option<bool>) {
        let protection = strict.map(
            |strict| json!({ "requiresStatusChecks": true, "requiresStrictStatusChecks": strict }),
        );
        let answer = json!({
            "viewerPermission": "WRITE",
            "ref": {
                "branchProtectionRule": protection,
                "rules": { "pageInfo": { "hasNextPage": false }, "nodes": [] },
            },
        });
        self.set("rules", Some(&answer.to_string()));
    }

    /// Only that question fails then, with `why`.
    pub fn fail_rule_questions(&self, why: Option<&str>) {
        self.set("fails-rules", why);
    }

    /// The branches for which GitHub was asked that.
    #[must_use]
    pub fn rule_questions(&self) -> Vec<String> {
        self.lines("rule-questions")
    }

    /// What GitHub names as the last commit of each branch then, whatever Git says. With `once`, only
    /// for the next question.
    pub fn name_tip(&self, commit: &str, once: bool) {
        self.set(if once { "tip-once" } else { "tip" }, Some(commit));
    }

    /// Only the question for the last commit of a branch fails then, with `why`.
    pub fn fail_tip_questions(&self, why: Option<&str>) {
        self.set("fails-tips", why);
    }

    /// The branches whose last commit GitHub was asked for.
    #[must_use]
    pub fn tip_questions(&self) -> Vec<String> {
        self.lines("tip-questions")
    }

    /// Nothing is merged into `main` past the queue then.
    pub fn have_merge_queue(&self) {
        self.set("merge-queue", Some(""));
    }

    #[must_use]
    pub fn queued(&self, number: u64) -> Option<String> {
        fs::read_to_string(self.part(number, "queued")).ok()
    }

    pub fn enqueue(&self, number: u64) {
        let head = self.branch(&self.head(number));
        let head = head.expect("the branch should exist");
        self.write_whole(&self.part(number, "queued"), &head);
    }

    pub fn take_out(&self, number: u64, reason: &str) {
        self.write_whole(&self.part(number, "taken-out"), reason);
        fs::remove_file(self.part(number, "queued")).expect("it should be in the queue");
    }

    /// This merges with a squash. As GitHub does, it names the last commit of the branch
    /// afterwards, also if that is another one.
    pub fn merge_queued(&self, number: u64) {
        let queued = self.queued(number).expect("it should be in the queue");
        self.merge_commit(number, &queued, Merge::Squash);
        fs::remove_file(self.part(number, "queued")).expect("it should be in the queue");
    }

    fn merge_commit(&self, number: u64, head: &str, how: Merge) {
        let repo = self.repository();
        let last = self.branch(&self.head(number));
        let last = last.expect("the branch should exist");
        let tree = git(&repo, &["merge-tree", "--write-tree", "main", head]);
        let mut commit = vec![
            "-c",
            "user.name=GitHub",
            "-c",
            "user.email=github@example.com",
            "commit-tree",
            &tree,
            "-p",
            "main",
            "-m",
        ];
        match how {
            Merge::Commit => commit.extend(["Merge pull request", "-p", head]),
            Merge::Squash => commit.push("Squashed"),
            Merge::Rebase => commit.push("Rebased"),
        }
        let merged = git(&repo, &commit);
        git(&repo, &["update-ref", "refs/heads/main", &merged]);
        self.write_whole(&self.part(number, "merged-head"), &last);
        self.write_whole(&self.part(number, "state"), "MERGED");
    }

    pub fn close(&self, number: u64) {
        self.write_whole(&self.part(number, "state"), "CLOSED");
    }

    pub fn reopen(&self, number: u64) {
        fs::remove_file(self.part(number, "state")).expect("the pull request should be closed");
    }

    /// What GitHub sends of the pull request still looks whole. `None` ends it.
    pub fn break_pull_request(&self, number: Option<u64>) {
        let number = number.map(|number| number.to_string());
        self.set("broken-pull", number.as_deref());
    }

    /// The default is `MERGE`, `SQUASH`, or `REBASE`.
    pub fn allow_merges(&self, [merge, squash, rebase]: [bool; 3], default: &str) {
        let methods = json!({
            "mergeCommitAllowed": merge,
            "squashMergeAllowed": squash,
            "rebaseMergeAllowed": rebase,
            "viewerDefaultMergeMethod": default,
        });
        self.set("merge-methods", Some(&methods.to_string()));
    }

    /// Those that `gh` was asked for and GitHub did.
    #[must_use]
    pub fn merges(&self) -> Vec<Value> {
        let parse = |line: String| serde_json::from_str(&line).expect("it should be JSON");
        self.lines("merges").into_iter().map(parse).collect()
    }

    /// How often GitHub was asked for a merge, past the queue, whatever it answered.
    #[must_use]
    pub fn merge_tries(&self) -> usize {
        self.lines("merge-tries").len()
    }

    /// The commits that `gh` put into the merge queue.
    #[must_use]
    pub fn queuings(&self) -> Vec<String> {
        self.lines("queuings")
    }

    /// GitHub does not merge or queue what it is asked for, and `gh` says `why`, as for a fault of
    /// GitHub.
    pub fn lose_merges(&self, why: Option<&str>) {
        self.set("merge-loses", why);
    }

    /// The same for this pull request alone, and not for the merge queue.
    pub fn lose_merges_of(&self, number: u64, why: &str) {
        self.write_whole(&self.part(number, "loses"), why);
    }

    /// The `text` of the messages that GitHub would write for a merge, and how the queue merges,
    /// as JSON.
    pub fn write_for_the_queue(&self, text: &str, method: &str) {
        let texts = ["MERGE", "SQUASH", "REBASE"].map(|method| {
            let text = json!(text);
            format!("\"title_{method}\":{text},\"text_{method}\":\"\"")
        });
        let queue = format!("{{\"configuration\":{{\"mergeMethod\":{method}}}}}");
        let rest = format!("{}}},\"mergeQueue\":{queue}}}}}}}\n", texts.join(","));
        self.set("merge-texts", Some(&rest));
    }

    /// The process that asks GitHub is killed once it comes to `point`: `question-1` for the next
    /// question about pull requests, and `question-2` for the one after it, `methods` for the ways
    /// of merging, and `before-merge` or `after-merge`, which also stand for the merge queue.
    pub fn kill_at(&self, point: &str) {
        self.set("kills-at", Some(point));
    }

    /// They are for every commit of the pull request.
    pub fn set_suites(&self, number: u64, suites: &[Suite]) {
        let nodes: Vec<Value> = suites.iter().map(Suite::json).collect();
        self.set_part(number, "suites", &list(&nodes));
    }

    /// The pull requests whose runs GitHub was asked for, once for each question.
    #[must_use]
    pub fn suites_asked(&self) -> Vec<String> {
        self.lines("suites-asked")
    }

    pub fn refuse_merges(&self, why: Option<&str>) {
        self.set("refuses-merges", why);
    }

    pub fn refuse_closes(&self, why: Option<&str>) {
        self.set("refuses-closes", why);
    }

    pub fn refuse_comments(&self, why: Option<&str>) {
        self.set("refuses-comments", why);
    }

    /// These are the ones that `gh` wrote while it was open.
    #[must_use]
    pub fn comments(&self, number: u64) -> Vec<String> {
        let body = |line: String| {
            let request: Value = serde_json::from_str(&line).expect("it should be JSON");
            let body = request["body"].as_str().expect("it should have a text");
            body.to_owned()
        };
        let lines = self.lines(&format!("pulls/{number}.written"));
        lines.into_iter().map(body).collect()
    }

    /// Another commit reaches `branch` just before GitHub looks at a merge. Returns that commit.
    #[must_use]
    pub fn push_before_merge(&self, branch: &str) -> String {
        let repo = self.repository();
        let tree = format!("{branch}^{{tree}}");
        let author = ["-c", "user.name=Mika", "-c", "user.email=mika@example.com"];
        let commit = ["commit-tree", &tree, "-p", branch, "-m", "Unseen"];
        let commit = git(&repo, &[&author[..], &commit[..]].concat());
        self.set("push-before-merge", Some(&commit));
        commit
    }

    /// Every question about pull requests and labeled issues fails with `why`.
    pub fn fail(&self, why: Option<&str>) {
        self.set("fails", why);
    }

    /// Questions about pull requests wait until it is called with `false`.
    pub fn hang(&self, hang: bool) {
        self.set("hangs", hang.then_some(""));
    }

    /// The next question about pull requests, for the ways of merging, or for the log of a job, is answered with what is
    /// true when it is asked, but only once [`hand_out`](Self::hand_out) is called with `name`. The
    /// answer waits as soon as [`held`](Self::held) is there. Questions that come later are
    /// answered meanwhile.
    pub fn hold_next_answer(&self, name: &str) {
        self.set("holds-answer", Some(name));
    }

    /// It is there while the answer `name` waits.
    #[must_use]
    pub fn held(&self, name: &str) -> PathBuf {
        self.dir.join(format!("held-{name}"))
    }

    pub fn hand_out(&self, name: &str) {
        fs::remove_file(self.held(name)).expect("the answer should wait");
    }

    fn head(&self, number: u64) -> String {
        fs::read_to_string(self.part(number, "head")).expect("the pull request should exist")
    }

    fn part(&self, number: u64, name: &str) -> PathBuf {
        self.dir.join(format!("pulls/{number}.{name}"))
    }

    fn set_part(&self, number: u64, name: &str, value: &Value) {
        self.write_whole(&self.part(number, name), &value.to_string());
    }

    pub fn log_out(&self, out: bool) {
        self.set("logged-out", out.then_some(""));
    }

    pub fn refuse(&self, why: Option<&str>) {
        self.set("refuses", why);
    }

    pub fn hold_pushes(&self, hold: bool) {
        self.set("holds-pushes", hold.then_some(""));
    }

    /// This is also true for one that waits.
    #[must_use]
    pub fn a_push_arrived(&self) -> bool {
        self.dir.join("push-arrived").exists()
    }

    fn set(&self, name: &str, text: Option<&str>) {
        let file = self.dir.join(name);
        match text {
            Some(text) => self.write_whole(&file, text),
            None if file.exists() => fs::remove_file(file).expect("the file should be removed"),
            None => {}
        }
    }

    /// The file is renamed into its place, because a daemon may run a `gh` that reads it at any
    /// moment.
    fn write_whole(&self, file: &Path, text: &str) {
        let partial = self.dir.join(format!("partial.{}", std::process::id()));
        fs::write(&partial, text).expect("the file should be written");
        fs::rename(partial, file).expect("the file should get its name");
    }

    /// One that has no newline yet is still being written, so it is left out.
    fn lines(&self, name: &str) -> Vec<String> {
        let mut text = fs::read(self.dir.join(name)).unwrap_or_default();
        let end = text.iter().rposition(|byte| *byte == b'\n');
        text.truncate(end.unwrap_or_default());
        let text = String::from_utf8(text).expect("the lines should be UTF-8");
        text.lines().map(str::to_owned).collect()
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        // A push that waits would never end.
        let _ = fs::remove_file(self.dir.join("holds-pushes"));
        let _ = fs::remove_file(self.dir.join("hangs"));
        for file in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if file.file_name().to_string_lossy().starts_with("held-") {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

fn said(author: &str, association: &str, body: &str) -> Value {
    json!({ "body": body, "authorAssociation": association, "author": { "login": author } })
}

fn list(nodes: &[Value]) -> Value {
    json!({ "pageInfo": { "hasNextPage": false, "hasPreviousPage": false }, "nodes": nodes })
}
