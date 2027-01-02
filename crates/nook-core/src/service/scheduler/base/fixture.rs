//! A project whose `origin` is a repository on GitHub, and what others do there.

use std::collections::BTreeMap;
use std::fs;
use std::time::SystemTime;

use nook_protocol::base::{BaseRefusal, BaseUpdated, StartedFrom};
use nook_test_support::{FakeGitHub, TempHome, TestRepo, git, wait_while_exists};

use crate::records::github_base::{Known, heard, whom_to_ask};
use crate::records::status::TaskDetails;
use crate::records::task::TaskId;
use crate::service::scheduler::fixture::{App, until};
use crate::system::environment::Environment;

/// The agent runs its prompt as a shell script. In it, `$repo` is the repository.
pub(in super::super) const TOML: &str = "max_parallel = 10\n\
    [[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\nargs = [\"../../../../agent\", \"{prompt}\"]\n\
    [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
    [pull_request]\nauto = false\n";

/// Without what nook adds to the prompt.
const AGENT: &str =
    "now=\"${1##*What the user asks for now}\"\neval \"${now%nook, which started you*}\"\n";

pub(in super::super) struct OnGitHub {
    pub(in super::super) app: App,
    github: FakeGitHub,
    others: TestRepo,
}

impl OnGitHub {
    pub(in super::super) fn new() -> Self {
        Self::with(TOML)
    }

    pub(in super::super) fn with(toml: &str) -> Self {
        Self::around(App::new(toml))
    }

    pub(in super::super) fn around(app: App) -> Self {
        let home = app.home.path().to_owned();
        let repo = app.repo.path().display();
        fs::write(
            home.join("agent"),
            format!("set -e\nrepo='{repo}'\n{AGENT}"),
        )
        .unwrap();
        app.repo.write("code", "base\n").commit("files");
        let github = FakeGitHub::new(&home);
        github.be_origin_of(&app.repo);
        fs::write(home.join("calls"), "").unwrap();
        let remote = github.repository();
        git(&home, &["clone", "-q", remote.to_str().unwrap(), "others"]);
        let others = TestRepo::at(home.join("others"));
        others.set_user();
        let this = Self {
            app,
            github,
            others,
        };
        this.answers();
        app_reaches(&this.app);
        this
    }

    /// The default branch has the `name` instead of `main`, here and on GitHub.
    pub(in super::super) fn with_default_branch(name: &str) -> Self {
        let this = Self::new();
        let remote = this.github.repository();
        git(&remote, &["branch", "-m", "main", name]);
        this.app.repo.git(&["branch", "-m", "main", name]);
        let tracking = "refs/remotes/origin";
        let of = |branch: &str| format!("{tracking}/{branch}");
        this.app.repo.git(&["update-ref", &of(name), name]);
        this.app.repo.git(&["update-ref", "-d", &of("main")]);
        let head = ["symbolic-ref", &of("HEAD"), &of(name)];
        this.app.repo.git(&head);
        this
    }

    fn ssh(&self, script: &str) {
        let real = self.app.home.path().join("github/bin/ssh");
        let home = self.app.home.path().display();
        let text = format!(
            "home='{home}'\n{script}\nexec '{}' \"$@\"\n",
            real.display()
        );
        fs::write(self.app.home.path().join("ssh"), text).unwrap();
    }

    pub(in super::super) fn answers(&self) {
        self.ssh("echo \"$*\" >> \"$home/calls\"");
    }

    pub(in super::super) fn is_offline(&self) {
        self.ssh("echo 'could not resolve github.com' >&2; exit 1");
    }

    /// Only the first question. It goes on with [`Self::goes_on`].
    pub(in super::super) fn hangs_once(&self) {
        let hangs = wait_while_exists("\"$home/hangs\"");
        self.ssh(&format!(
            "echo \"$*\" >> \"$home/calls\"\n\
             if mkdir \"$home/first\" 2>/dev/null; then : > \"$home/hangs\"; {hangs}; fi"
        ));
    }

    pub(in super::super) async fn until_it_hangs(&self) {
        let hangs = self.app.home.path().join("hangs");
        until("GitHub is asked", || hangs.exists()).await;
    }

    pub(in super::super) fn goes_on(&self) {
        fs::remove_file(self.app.home.path().join("hangs")).unwrap();
    }

    /// How often it was asked for its branches.
    pub(in super::super) fn questions(&self) -> usize {
        let calls = fs::read_to_string(self.app.home.path().join("calls")).unwrap();
        calls.lines().count()
    }

    /// To the default branch.
    pub(in super::super) fn others_push(&self, file: &str, text: &str) -> String {
        self.others.write(file, text);
        let commit = self.others.commit("what others did");
        let branch = git(&self.github.repository(), &["symbolic-ref", "HEAD"]);
        let to = format!("HEAD:{branch}");
        self.others.git(&["push", "-q", "origin", &to]);
        commit
    }

    /// Somebody pushes the commit of a task by hand, and the others go on from there.
    pub(in super::super) fn pushed_as_main(&self, commit: &str) {
        let (to, remote) = (
            format!("{commit}:refs/heads/main"),
            self.github.repository(),
        );
        { &self.app.repo }.git(&["push", "-q", remote.to_str().unwrap(), &to]);
        self.others_pull();
    }

    /// As after `git clone --filter=blob:none`.
    pub(in super::super) fn is_partial(&self) {
        for key in ["allowFilter", "allowAnySHA1InWant"] {
            let key = format!("uploadpack.{key}");
            git(&self.github.repository(), &["config", &key, "true"]);
        }
        for (key, value) in [("promisor", "true"), ("partialclonefilter", "blob:none")] {
            let key = format!("remote.origin.{key}");
            self.app.repo.git(&["config", &key, value]);
        }
    }

    pub(in super::super) fn others_pull(&self) {
        self.others.git(&["pull", "-q"]);
    }

    /// Runs the script in the clone of the others, who push what it has changed.
    pub(in super::super) fn others_do(&self, script: &str) {
        fs::write(self.others.path().join(".git/script"), script).unwrap();
        self.others
            .git(&["-c", "alias.does=!sh -e .git/script", "does"]);
        self.others.commit("what others did");
        self.others.git(&["push", "-q", "origin", "HEAD:main"]);
    }

    /// To another branch than the default one, which can be new there.
    pub(in super::super) fn others_push_to(&self, branch: &str, file: &str, text: &str) -> String {
        self.others.write(file, text);
        let commit = self.others.commit("what others did");
        let to = format!("HEAD:refs/heads/{branch}");
        self.others.git(&["push", "-q", "origin", &to]);
        commit
    }

    /// The last commit but one of the default branch is another one now, and the last one is gone.
    pub(in super::super) fn others_rewrite(&self, file: &str, text: &str) {
        self.others.git(&["reset", "-q", "--hard", "HEAD~1"]);
        self.others.write(file, text);
        let amend = ["commit", "-q", "-a", "--amend", "-m", "rewritten"];
        self.others.git(&amend);
        self.others
            .git(&["push", "-q", "-f", "origin", "HEAD:main"]);
    }

    pub(in super::super) fn has_no_main(&self) {
        git(
            &self.github.repository(),
            &["update-ref", "-d", "refs/heads/main"],
        );
    }

    /// What nook knows once GitHub has named these commits for `main`.
    pub(in super::super) fn named<'a>(
        &self,
        answers: impl IntoIterator<Item = (&'a String, SystemTime)>,
    ) -> Known {
        let (nook, project, repo) = (&self.app.nook, &self.app.project, self.app.repo.path());
        let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
        let remote = whom_to_ask(nook, project, repo, &environment).unwrap();
        let origin = remote.unwrap().origin;
        for (commit, at) in answers {
            let named = BTreeMap::from([("main".to_owned(), commit.clone())]);
            heard(nook, project, &origin, &named, at).unwrap();
        }
        Known::read(nook, project)
    }

    pub(in super::super) fn main(&self) -> String {
        self.app.repo.git(&["rev-parse", "main"])
    }

    /// The task has ended.
    pub(in super::super) async fn run(&self, script: &str) -> TaskDetails {
        let task = self.app.run(script).await;
        self.details(task.id).await
    }

    pub(in super::super) async fn details(&self, id: TaskId) -> TaskDetails {
        let details = self.app.scheduler.task_details(&self.app.project, id);
        details.await.unwrap()
    }

    pub(in super::super) async fn update(&self) -> Result<BaseUpdated, BaseRefusal> {
        let update = self.app.scheduler.update_base(self.app.project.clone());
        update.await.unwrap()
    }
}

/// Where the branch of the task started, and why there.
pub(in super::super) fn start_of(details: &TaskDetails) -> (&str, Option<&StartedFrom>) {
    let start = details.start.as_ref().unwrap();
    (&start.commit, start.base.as_ref().map(|base| &base.from))
}

/// Git reaches GitHub through the script `ssh` of the home.
fn app_reaches(app: &App) {
    let ssh = format!("/bin/sh '{}'", app.home.path().join("ssh").display());
    app.repo.git(&["config", "core.sshCommand", &ssh]);
    app.repo.git(&["config", "ssh.variant", "simple"]);
}

/// Without a daemon, for what needs only the files.
pub(in super::super) fn home_settings(home: &TempHome, text: &str) {
    fs::write(home.nook_dir().join("nook.toml"), text).unwrap();
}
