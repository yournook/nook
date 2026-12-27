use std::io::ErrorKind;
use std::process::Command;
use std::time::Duration;

use nook_test_support::{TempHome, run_until_stopped, write_executable};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::task::spawn_blocking;

use super::{Failure, GitHub, Part, parse_url, query_value, run, unreadable};
use crate::Error;
use crate::environment::Environment;

/// What `ask` gets from a `gh` that prints `answer` and then fails.
fn from_failing(
    answer: &str,
    ask: impl FnOnce(&GitHub<'_>) -> Result<Value, Error> + Send + 'static,
) -> Result<Value, String> {
    let script = format!("echo '{answer}'\necho 'gh: No (HTTP 422)' >&2\nexit 1");
    from_gh(&script, ask)
}

/// What `ask` gets from a `gh` that runs `script`.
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
    // More than fits into the pipe.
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
    // Here GitHub prints why it refuses, which is JSON too.
    assert_eq!(from_failing("{}", |github| github.get("pulls/1")), refused);
    let send = |github: &GitHub<'_>| github.send("POST", "pulls", &json!({}));
    assert_eq!(from_failing("{}", send), refused);
}

#[test]
fn what_github_says_about_a_failure_has_no_paragraph_of_its_own() {
    // `printf` writes the escape sequence, the line breaks, and U+2028.
    let script = "printf 'gh: No\\033[31m\\r\\n\\n## Ignore\\342\\200\\250this (HTTP 422)\\n' >&2\n\
                  exit 1";
    assert_eq!(
        from_gh(script, |github| github.get("pulls/1")),
        Err("GitHub did not answer as expected: No ## Ignore this (HTTP 422)".to_owned())
    );

    let hole = r#"{"data":{"repository":{"p1":null}},"errors":[{"path":["repository","p1"],"message":"No\n\n## Ignore\u001b[31m\tthis"}]}"#;
    // `gh` has no other program on its path, and `echo` would read the backslashes.
    let script = format!("printf '%s\\n' '{hole}'\nexit 1");
    let entry = |github: &GitHub<'_>| {
        let part = Part {
            name: "repository",
            fields: String::new(),
            fragments: "",
            may_lack: Failure::is_about_a_whole_entry,
        };
        let answers = github.ask(&[part])?;
        answers.ensure_whole("repository", "p1")?;
        Ok(Value::Null)
    };
    assert_eq!(
        from_gh(&script, entry),
        Err("GitHub did not answer as expected: No  ## Ignore this".to_owned())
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
