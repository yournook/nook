use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::agent::write_executable;
use crate::git::git;

/// What stands in for `gh`. It knows the three requests that nook sends, and refuses a
/// pull request as GitHub does. The title is the last field of the request.
const GH: &str = r#"#!/bin/sh
set -eu
dir='{dir}'
echo "$*" >> "$dir/requests"
if [ -e "$dir/logged-out" ]; then
    echo 'To get started with GitHub CLI, please run:  gh auth login' >&2
    exit 4
fi
refuse() {
    echo "gh: Validation Failed (HTTP 422)" >&2
    echo "$1" >&2
    exit 1
}
[ "$1 $2 $3" = 'api --hostname github.com' ]
case "$4" in
'repos/yournook/app/pulls?state=open&head=yournook%3A'*)
    branch="${4##*%3A}"
    for pull in "$dir"/pulls/*.json; do
        if [ -e "$pull" ] && [ "$(cat "${pull%.json}.head")" = "$branch" ]; then
            printf '[%s]' "$(cat "$pull")"
            exit
        fi
    done
    echo '[]'
    ;;
'repos/yournook/app/issues?state=open&per_page=100&page='*)
    page="${4##*=}"
    if [ -e "$dir/issues/$page.json" ]; then cat "$dir/issues/$page.json"; else echo '[]'; fi
    ;;
'repos/yournook/app/pulls')
    [ "$5 $6 $7 $8" = '--method POST --input -' ]
    request=$(cat)
    if [ -e "$dir/refuses" ]; then refuse "$(cat "$dir/refuses")"; fi
    branch=$(printf '%s' "$request" | sed 's/.*"head":"\([^"]*\)","title".*/\1/')
    title=$(printf '%s' "$request" | sed 's/.*"title":\(.*\)}$/\1/')
    git --git-dir="$dir/app.git" show-ref --quiet --verify "refs/heads/$branch" ||
        refuse 'PullRequest.head is invalid'
    if grep -qxF "$branch" "$dir"/pulls/*.head 2>/dev/null; then
        refuse "A pull request already exists for yournook:$branch."
    fi
    number=$(($(ls "$dir/pulls" | grep -c 'json$' || true) + 1))
    printf '%s' "$branch" > "$dir/pulls/$number.head"
    printf '%s' "$request" > "$dir/pulls/$number.request"
    printf '{"number":%s,"html_url":"https://github.com/yournook/app/pull/%s","title":%s}' \
        "$number" "$number" "$title" | tee "$dir/pulls/$number.json"
    ;;
*)
    echo 'gh: Not Found (HTTP 404)' >&2
    exit 1
    ;;
esac
"#;

/// What stands in for `ssh`, with the host and the command as arguments.
const SSH: &str = "#!/bin/sh\nexec \"${2%% *}\" '{dir}/app.git'\n";

/// What a login shell reads last, so that the fakes come first in `PATH`.
const PROFILE: &str = "PATH='{dir}/bin':$PATH\nGIT_SSH_COMMAND='{dir}/bin/ssh'\n\
                       GIT_SSH_VARIANT=simple\nexport PATH GIT_SSH_COMMAND GIT_SSH_VARIANT\n";

/// Waits while a test holds pushes, and notes that one has arrived.
const PRE_RECEIVE: &str = "#!/bin/sh\ntouch '{dir}/push-arrived'\n\
                           while [ -e '{dir}/holds-pushes' ]; do sleep 0.02; done\n";

/// Notes every ref that a push changed.
const POST_RECEIVE: &str = "#!/bin/sh\ncat >> '{dir}/pushes'\n";

/// A repository `yournook/app` on a GitHub that is a directory, with a `gh` and an
/// `ssh` that reach it. Nothing leaves the machine.
///
/// A daemon finds both if its `SHELL` is `/bin/sh` and its `HOME` is the one given to
/// [`FakeGitHub::new`].
#[derive(Debug)]
pub struct FakeGitHub {
    dir: PathBuf,
}

impl FakeGitHub {
    /// The URL of the repository, for a remote.
    pub const URL: &str = "git@github.com:yournook/app.git";

    /// Creates the repository, which is empty, and the programs in `home`, and
    /// writes its `.profile`.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        let dir = home.join("github");
        for part in ["bin", "pulls", "issues"] {
            fs::create_dir_all(dir.join(part)).expect("the directory should be created");
        }
        git(&dir, &["init", "-q", "--bare", "-b", "main", "app.git"]);
        let hooks = dir.join("app.git/hooks");
        fs::create_dir_all(&hooks).expect("the directory should be created");
        let path = dir.to_str().expect("the path should be UTF-8");
        for (file, text) in [
            (dir.join("bin/gh"), GH),
            (dir.join("bin/ssh"), SSH),
            (hooks.join("pre-receive"), PRE_RECEIVE),
            (hooks.join("post-receive"), POST_RECEIVE),
        ] {
            write_executable(&file, &text.replace("{dir}", path));
        }
        let profile = PROFILE.replace("{dir}", path);
        fs::write(home.join(".profile"), profile).expect("the profile should be written");
        Self { dir }
    }

    /// The directory of the repository.
    #[must_use]
    pub fn repository(&self) -> PathBuf {
        self.dir.join("app.git")
    }

    /// The commit of `branch`, if the repository has it.
    #[must_use]
    pub fn branch(&self, branch: &str) -> Option<String> {
        let name = format!("refs/heads/{branch}");
        let args = ["for-each-ref", "--format=%(objectname)", &name];
        let found = git(&self.repository(), &args);
        (!found.is_empty()).then_some(found)
    }

    /// The refs that pushes changed, each as the old commit, the new one, and the name.
    #[must_use]
    pub fn pushes(&self) -> Vec<String> {
        self.lines("pushes")
    }

    /// The arguments of every `gh` so far.
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.lines("requests")
    }

    /// The JSON that each pull request was opened with, in order.
    ///
    /// # Panics
    ///
    /// Panics if a request cannot be read.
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

    /// Replaces the open issues, each as its number, title, text, and labels, from the
    /// newest on. As on GitHub, there are 100 on a page.
    ///
    /// # Panics
    ///
    /// Panics if the files cannot be written.
    pub fn set_issues(&self, issues: &[(u64, &str, &str, &[&str])]) {
        let entry = |&(number, title, body, labels): &(u64, &str, &str, &[&str])| {
            let labels: Vec<Value> = labels.iter().map(|name| json!({ "name": name })).collect();
            json!({
                "number": number,
                "html_url": format!("https://github.com/yournook/app/issues/{number}"),
                "title": title,
                "body": if body.is_empty() { Value::Null } else { body.into() },
                "labels": labels,
            })
        };
        // GitHub lists a pull request as an issue too.
        let pull_request = json!({
            "number": 9999,
            "html_url": "https://github.com/yournook/app/pull/9999",
            "title": "A pull request is no issue",
            "body": null,
            "labels": [],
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
            fs::write(file, text).expect("the page should be written");
        }
    }

    /// Whether `gh` has no login from now on.
    pub fn log_out(&self, out: bool) {
        self.set("logged-out", out.then_some(""));
    }

    /// Refuses to open a pull request and says `why`, until it is `None`.
    pub fn refuse(&self, why: Option<&str>) {
        self.set("refuses", why);
    }

    /// Lets every push wait on the side of GitHub, until it is called with `false`.
    pub fn hold_pushes(&self, hold: bool) {
        self.set("holds-pushes", hold.then_some(""));
    }

    /// Whether a push has reached GitHub, also one that waits.
    #[must_use]
    pub fn a_push_arrived(&self) -> bool {
        self.dir.join("push-arrived").exists()
    }

    fn set(&self, name: &str, text: Option<&str>) {
        let file = self.dir.join(name);
        match text {
            Some(text) => fs::write(file, text).expect("the file should be written"),
            None if file.exists() => fs::remove_file(file).expect("the file should be removed"),
            None => {}
        }
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.dir.join(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        // A push that waits would never end.
        let _ = fs::remove_file(self.dir.join("holds-pushes"));
    }
}
