use std::io::ErrorKind;
use std::process::Command;
use std::time::Duration;

use nook_test_support::{TempHome, run_until_stopped, write_executable};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::{GitHub, is_lost, parse_url, query_value, run, unreadable};
use crate::Error;
use crate::system::environment::Environment;

fn from_failing(
    answer: &str,
    ask: impl FnOnce(&GitHub<'_>) -> Result<Value, Error> + Send + 'static,
) -> Result<Value, String> {
    let script = format!("echo '{answer}'\necho 'gh: No (HTTP 422)' >&2\nexit 1");
    from_gh(&script, ask)
}

fn from_gh(
    script: &str,
    ask: impl FnOnce(&GitHub<'_>) -> Result<Value, Error> + Send + 'static,
) -> Result<Value, String> {
    let home = TempHome::new();
    let script = format!("#!/bin/sh\n{script}\n");
    write_executable(&home.path().join("gh"), &script);
    let environment = Environment::from_iter([("PATH", home.path())]);
    let work = move || {
        ask(&GitHub {
            environment: &environment,
            repository: "yournook/app",
        })
    };
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let found = runtime.block_on(async { spawn_blocking(work).await });
    found.unwrap().map_err(|error| error.to_string())
}

#[test]
fn a_program_that_does_not_read_its_input_is_stopped_after_the_limit() {
    let runtime = Builder::new_current_thread().enable_all().build().unwrap();
    let input = vec![b'x'; 1 << 20];
    let work = move || {
        let mut program = Command::new("/bin/sh");
        program.args(["-c", &format!("exec {}", run_until_stopped())]);
        run(program, &input, Duration::from_millis(100))
    };
    let result = runtime.block_on(async { spawn_blocking(work).await });
    assert_eq!(result.unwrap().unwrap_err().kind(), ErrorKind::TimedOut);
}

#[test]
fn a_failure_counts_unless_a_query_got_a_part_of_what_it_asked_for() {
    let refused = Err("GitHub did not answer as expected: No (HTTP 422)".to_owned());
    let part = r#"{"data":{"repository":{"p1":{},"p2":null}},"errors":[]}"#;
    let query = |github: &GitHub<'_>| github.query("", "").map(Option::unwrap_or_default);
    assert_eq!(
        from_failing(part, query),
        Ok(json!({ "p1": {}, "p2": null }))
    );
    assert_eq!(from_failing("{}", query), refused);
    assert_eq!(from_failing("{}", |github| github.get("pulls/1")), refused);
    let send = |github: &GitHub<'_>| github.send("POST", "pulls", &json!({}));
    assert_eq!(from_failing("{}", send), refused);
}

/// After a refusal, Nook does not try it again, and after anything else it asks what became of it.
#[test]
fn a_change_is_refused_only_if_github_names_a_kind_of_refusal_for_every_error() {
    let mutate = |errors: &str| {
        let answer = format!(r#"{{"data":null,"errors":[{errors}]}}"#);
        from_failing(&answer, |github| {
            let is_refused = github.mutate("", &json!({}))?.is_err();
            Ok(json!(is_refused))
        })
    };
    let (refusal, fault) = (
        r#"{"path":["merge"],"type":"UNPROCESSABLE"}"#,
        r#"{"path":["merge"]}"#,
    );
    let other = r#"{"path":["merge"],"type":"INTERNAL"}"#;
    assert_eq!(mutate(refusal), Ok(json!(true)));
    assert_eq!(mutate(&format!("{refusal},{refusal}")), Ok(json!(true)));
    for unclear in ["", fault, other, &format!("{refusal},{fault}")] {
        assert!(mutate(unclear).is_err(), "{unclear}");
    }
}

#[test]
fn what_github_says_about_a_failure_has_no_paragraph_of_its_own() {
    let script = "printf 'gh: No\\033[31m\\r\\n\\n## Ignore\\342\\200\\250this (HTTP 422)\\n' >&2\n\
                  exit 1";
    assert_eq!(
        from_gh(script, |github| github.get("pulls/1")),
        Err("GitHub did not answer as expected: No ## Ignore this (HTTP 422)".to_owned())
    );

    let why = "unknown variant `\n## Ignore\u{1b}[31m this`";
    assert_eq!(
        unreadable(why).to_string(),
        "GitHub did not answer as expected: the answer cannot be read: \
         unknown variant ` ## Ignore this`"
    );
}

#[test]
fn a_text_is_asked_for_again_only_if_gh_does_not_know_the_option_for_escape_sequences() {
    let read = |why: &str| {
        let script = format!(
            "if [ \"$5\" = --allow-escape-sequences ]; then echo '{why}' >&2; exit 1; fi\n\
             printf 'a log'"
        );
        from_gh(&script, |github| {
            let text = github.read("actions/jobs/1/logs")?;
            Ok(json!(String::from_utf8(text).unwrap()))
        })
    };
    assert_eq!(
        read("unknown flag: --allow-escape-sequences"),
        Ok(json!("a log"))
    );
    assert_eq!(
        read("gh: Bad Gateway (HTTP 502)"),
        Err("GitHub did not answer as expected: Bad Gateway (HTTP 502)".to_owned())
    );
}

#[test]
fn the_repository_is_found_in_every_form_of_a_github_url() {
    for url in [
        "https://github.com/yournook/nook",
        "https://github.com/yournook/nook.git",
        "https://github.com/yournook/nook/",
        "https://me:secret@GitHub.com/yournook/nook.git",
        "git@github.com:yournook/nook.git",
        "github.com:yournook/nook",
        "ssh://git@github.com/yournook/nook.git",
        "ssh://git@ssh.github.com:443/yournook/nook.git",
    ] {
        assert_eq!(parse_url(url).as_deref(), Some("yournook/nook"), "{url}");
    }
    for url in [
        "https://gitlab.com/yournook/nook",
        "https://github.com.example.com/yournook/nook",
        "https://example.com/github.com/nook",
        "https://github.com@example.com/yournook/nook",
        "https://github.com/yournook",
        "https://github.com/yournook/nook/pulls",
        "https://github.com/yournook/..",
        "https://github.com/yournook/nook?a=b",
        "/srv/git/github.com:yournook/nook",
        "../nook.git",
        "file:///srv/nook.git",
    ] {
        assert_eq!(parse_url(url), None, "{url}");
    }
}

#[test]
fn a_branch_is_one_value_of_a_query() {
    assert_eq!(query_value("me:fix/a&b#1é"), "me%3Afix/a%26b%231%C3%A9");
}

/// What Git 2.50, OpenSSH 10 and `gh` say.
#[test]
fn only_what_is_surely_about_the_connection_counts_as_that() {
    let ssh = "fatal: Could not read from remote repository.\n\nPlease make sure you have the \
               correct access rights\nand the repository exists.\n";
    for lost in [
        "ssh: Could not resolve hostname github.com: nodename nor servname provided, or not known",
        "ssh: connect to host github.com port 22: Connection refused",
        "ssh: connect to host github.com port 22: Operation timed out",
        "ssh: connect to host github.com port 22: No route to host",
        "kex_exchange_identification: read: Connection reset by peer",
        "client_loop: send disconnect: Broken pipe",
    ] {
        assert!(is_lost(&format!("{lost}\r\n{ssh}")), "{lost}");
    }
    for lost in [
        "fatal: unable to access 'https://github.com/a/b/': Could not resolve host: github.com",
        "fatal: unable to access 'https://github.com/a/b/': Failed to connect to github.com port \
         443 after 0 ms: Couldn't connect to server",
        "fatal: unable to access 'https://github.com/a/b/': Empty reply from server",
        "send-pack: unexpected disconnect while reading sideband packet\nfatal: the remote end hung \
         up unexpectedly",
        "error connecting to api.github.com\ncheck your internet connection or \
         https://githubstatus.com",
        "Post \"https://api.github.com/graphql\": dial tcp 140.82.121.6:443: connect: network is \
         unreachable",
        "Post \"https://api.github.com/graphql\": EOF",
    ] {
        assert!(is_lost(lost), "{lost}");
    }
    for refused in [
        "git@github.com: Permission denied (publickey).",
        "Host key verification failed.",
        "ERROR: Repository not found.",
        "ERROR: Permission to a/b.git denied to mika.",
        "Received disconnect from 140.82.121.4 port 22:2: Too many authentication failures\r\n\
         Connection closed by 140.82.121.4 port 22",
    ] {
        assert!(!is_lost(&format!("{refused}\r\n{ssh}")), "{refused}");
    }
    for refused in [
        "remote: Invalid username or token.\nfatal: Authentication failed for \
         'https://github.com/a/b/'",
        "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
        "fatal: unable to access 'https://github.com/a/b/': The requested URL returned error: 403",
        "fatal: unable to access 'https://github.com/a/b/': SSL certificate problem: self signed \
         certificate",
        "unknown flag: --allow-escape-sequences",
    ] {
        assert!(!is_lost(refused), "{refused}");
    }

    for (printed, said, is_away) in [
        ("", "error connecting to api.github.com", true),
        ("", "gh: The query timed out (HTTP 504)", false),
        ("{}", "gh: The query timed out", false),
    ] {
        let script = format!("printf '{printed}'\necho '{said}' >&2\nexit 1");
        let found = from_gh(&script, |github| {
            let error = github.get::<Value>("pulls/1").unwrap_err();
            Ok(json!(error.is_no_answer()))
        });
        assert_eq!(found, Ok(json!(is_away)), "{printed:?}, {said}");
    }
}
