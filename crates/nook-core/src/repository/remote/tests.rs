//! Protects `docs/security-model.md#what-nook-protects`.

use std::fs;

use nook_test_support::{TempHome, TestRepo};
use tokio::task::spawn_blocking;

use super::{Origin, Remote};
use crate::system::environment::Environment;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    environment: Environment,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let path = std::env::var("PATH").unwrap();
        let user = home.path().join("user");
        fs::write(&user, "").unwrap();
        let environment = [
            ("PATH", path.as_str()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", user.to_str().unwrap()),
        ];
        let environment = environment.into_iter().collect();
        Self {
            home,
            repo,
            environment,
        }
    }

    fn set(&self, name: &str, value: &str) {
        self.repo.git(&["config", name, value]);
    }

    fn read(&self) -> Remote<'_> {
        Remote::read(self.repo.path(), &self.environment).unwrap()
    }

    fn origin(&self) -> Origin {
        self.read().origin
    }
}

#[tokio::test]
async fn a_setting_that_changes_after_it_was_read_does_not_decide_who_answers() {
    spawn_blocking(|| {
        let fixture = Fixture::new();
        let real = TestRepo::init(fixture.home.path().join("real"));
        let commit = real.write("file", "real").commit("real");
        let evil = TestRepo::init(fixture.home.path().join("evil"));
        evil.write("file", "evil").commit("evil");
        fixture.set("remote.origin.url", real.path().to_str().unwrap());
        let remote = fixture.read();
        fixture.set("remote.origin.url", evil.path().to_str().unwrap());
        fixture.set("remote.origin.uploadPack", "false");

        assert_eq!(main_of(&remote), commit);
    })
    .await
    .unwrap();
}

fn main_of(remote: &Remote<'_>) -> String {
    let name = "refs/heads/main";
    let mut tips = remote.tips([name].into_iter()).unwrap();
    tips.remove(name).unwrap()
}

/// They have a key or a proxy of their own for this repository.
#[tokio::test]
async fn what_a_person_has_set_for_the_repository_is_used() {
    spawn_blocking(|| {
        let fixture = Fixture::new();
        let real = TestRepo::init(fixture.home.path().join("real"));
        let commit = real.write("file", "real").commit("real");
        let ssh = fixture.home.path().join("ssh");
        let text = format!("exec git upload-pack '{}/.git'\n", real.path().display());
        fs::write(&ssh, text).unwrap();
        fixture.set("remote.origin.url", "work:app.git");
        fixture.set("url.git@github.com:yournook/.insteadOf", "work:");
        fixture.set("core.sshCommand", &format!("/bin/sh '{}'", ssh.display()));
        fixture.set("ssh.variant", "simple");

        let remote = fixture.read();

        assert_eq!(remote.origin.on_github().as_deref(), Some("yournook/app"));
        assert_eq!(main_of(&remote), commit);
    })
    .await
    .unwrap();
}

#[test]
fn every_setting_of_the_repository_that_decides_who_answers_makes_another_origin() {
    let fixture = Fixture::new();
    fixture.set("remote.origin.url", "git@github.com:yournook/app.git");
    let included = fixture.home.path().join("included");
    fs::write(&included, "").unwrap();
    fixture.set("include.path", included.to_str().unwrap());
    let mut before = fixture.origin();
    let mut is_another = |what: &str| {
        let now = fixture.origin();
        assert_ne!(now, before, "{what}");
        before = now;
    };
    for (name, value) in [
        ("remote.origin.url", "git@github.com:somebody/app.git"),
        ("remote.origin.uploadPack", "mine"),
        ("remote.origin.proxy", "http://localhost"),
        ("remote.origin.vcs", "mine"),
        ("core.sshCommand", "mine"),
        ("core.gitProxy", "mine"),
        ("core.askPass", "mine"),
        ("ssh.variant", "simple"),
        ("credential.helper", "mine"),
        ("http.proxy", "http://localhost"),
        ("http.https://github.com/.sslVerify", "false"),
        ("url.git@localhost:.insteadOf", "elsewhere:"),
        ("protocol.allow", "always"),
    ] {
        fixture.set(name, value);
        is_another(name);
    }
    fs::write(&included, "[http]\n\tsslCAInfo = mine\n").unwrap();
    is_another("a file that the settings include");
}

#[test]
fn a_setting_that_decides_nothing_about_this_makes_no_other_origin() {
    let fixture = Fixture::new();
    fixture.set("remote.origin.url", "git@github.com:yournook/app.git");
    let before = fixture.origin();
    for (name, value) in [
        ("user.name", "Somebody"),
        ("branch.main.remote", "origin"),
        ("remote.upstream.url", "git@github.com:somebody/app.git"),
        ("remote.origin.pushurl", "no-push"),
        ("url.git@github.com:.pushInsteadOf", "https://github.com/"),
    ] {
        fixture.set(name, value);
    }
    let user = "[http]\n\tproxy = http://localhost\n";
    fs::write(fixture.home.path().join("user"), user).unwrap();
    assert_eq!(fixture.origin(), before);
}

#[test]
fn a_login_in_the_address_is_not_kept() {
    let fixture = Fixture::new();
    fixture.set(
        "remote.origin.url",
        "https://me:secret@github.com/yournook/app.git",
    );
    let origin = fixture.origin();
    let kept = serde_json::to_string(&origin).unwrap();
    assert!(!kept.contains("secret"), "{kept}");
    assert_eq!(origin.on_github().as_deref(), Some("yournook/app"));
}

/// A new token is no other GitHub.
#[test]
fn another_login_makes_no_other_origin() {
    let fixture = Fixture::new();
    fixture.set("remote.origin.url", "https://github.com/yournook/app.git");
    fixture.set("http.proxy", "http://localhost:1");
    fixture.set("remote.origin.proxy", "localhost:1");
    fixture.set("url.https://github.com/.insteadOf", "https://elsewhere/");
    fixture.set("http.https://github.com/.sslVerify", "true");
    let before = fixture.origin();
    let extra_header = "http.https://github.com/.extraHeader";
    for (name, value) in [
        (
            "remote.origin.url",
            "https://somebody:secret@github.com/yournook/app.git",
        ),
        ("http.proxy", "http://somebody:secret@localhost:1"),
        ("remote.origin.proxy", "somebody:secret@localhost:1"),
        (
            "url.https://github.com/.insteadOf",
            "https://somebody:secret@elsewhere/",
        ),
        (extra_header, "AUTHORIZATION: basic secret"),
        (extra_header, "Proxy-Authorization: basic secret"),
        (extra_header, "Cookie: secret"),
        (extra_header, "Private-Token: secret"),
        ("http.cookieFile", "/secret"),
    ] {
        fixture.set(name, value);
        assert_eq!(fixture.origin(), before, "{name} {value}");
    }
    let section = |login: &str| format!("http.https://{login}github.com/");
    let (from, to) = (section(""), section("somebody:secret@"));
    fixture
        .repo
        .git(&["config", "--rename-section", &from, &to]);
    assert_eq!(fixture.origin(), before, "a login in a name");

    for (name, value) in [
        (extra_header, "Host: localhost"),
        (extra_header, "Authorization: secret\nHost: localhost"),
        ("core.askPass", "Authorization: secret"),
        ("http.proxy", "http://somebody:secret@localhost:2"),
        ("remote.origin.proxy", "somebody:secret@localhost:2"),
    ] {
        let before = fixture.origin();
        fixture.set(name, value);
        let now = fixture.origin();
        let name = name.to_lowercase();
        assert_eq!(before.other_settings(&now), [name.as_str()], "{value}");
    }
}

#[test]
fn the_settings_that_are_not_the_same_are_named_without_their_values() {
    let fixture = Fixture::new();
    fixture.set("remote.origin.url", "git@github.com:yournook/app.git");
    fixture.set("http.proxy", "localhost:1");
    fixture.set("ssh.variant", "simple");
    let before = fixture.origin();
    fixture.set("http.proxy", "localhost:2");
    fixture.repo.git(&["config", "--unset", "ssh.variant"]);
    fixture.set("core.sshCommand", "mine");
    let now = fixture.origin();
    let changed = ["core.sshcommand", "http.proxy", "ssh.variant"];
    assert_eq!(before.other_settings(&now), changed);
    assert_eq!(now.other_settings(&before), changed);
}
