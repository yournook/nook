use std::fs;

use nook_test_support::{TempHome, TestRepo};
use tokio::task::spawn_blocking;

use super::*;

/// As in a round, which is not async.
#[tokio::test]
async fn a_remote_that_does_not_answer_is_asked_once_and_what_is_here_is_found() {
    spawn_blocking(asks_twice).await.unwrap();
}

fn asks_twice() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let here = repo.write("code", "").commit("here");
    let url = "git@github.com:yournook/app.git";
    repo.git(&["remote", "add", "origin", url]);
    // Otherwise Git asks the program first which one it is.
    repo.git(&["config", "ssh.variant", "simple"]);
    let asked = home.path().join("asked");
    let environment = Environment::from_iter([("PATH", std::env::var("PATH").unwrap())]);
    for (said, expected) in [
        (
            "ssh: connect to host github.com port 22: Connection refused",
            1,
        ),
        ("git@github.com: Permission denied (publickey).", 2),
    ] {
        fs::write(&asked, "").unwrap();
        let ssh = format!("echo one >> {asked:?}; echo '{said}' >&2; exit 255; :");
        repo.git(&["config", "core.sshCommand", &ssh]);
        let mut fetches = Fetches::default();
        let first = fetches.get_base(repo.path(), &environment, &"1".repeat(40));
        let second = fetches.get(repo.path(), &environment, &"2".repeat(40));
        let errors = [first, second].map(|got| got.unwrap_err().to_string());
        assert!(errors[0].contains(said), "{errors:?}");
        assert_eq!(errors[0], errors[1]);
        fetches.get(repo.path(), &environment, &here).unwrap();
        fetches.get_base(repo.path(), &environment, &here).unwrap();
        let times = fs::read_to_string(&asked).unwrap().lines().count();
        assert_eq!(times, expected, "{said}");
    }
}
