//! Asking GitHub through `gh`, the GitHub CLI, which brings the login.
//!
//! What GitHub answers is read strictly. Nook goes on only with an answer that has every
//! value it asks for, and [`nullable`] marks what GitHub may leave out.

use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::runtime::Handle;
use tokio::time::timeout;

use crate::Error;
use crate::environment::Environment;
use crate::git::{git, without_logins};
use crate::spawn::spawn;

/// The remote that Nook pushes to.
pub(crate) const REMOTE: &str = "origin";

/// How long GitHub may take to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// One repository on GitHub, through `gh`.
pub(crate) struct GitHub<'a> {
    pub(crate) environment: &'a Environment,
    pub(crate) repository: &'a str,
}

impl GitHub<'_> {
    /// Asks for `path` of the repository.
    pub(crate) fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        parsed(&self.read(path)?)
    }

    /// Sends `input` to `path` of the repository with the HTTP method `method`.
    pub(crate) fn send<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        input: &Value,
    ) -> Result<T, Error> {
        let options = ["--method", method, "--input", "-"];
        parsed(&self.rest(path, &options, input.to_string().as_bytes())?)
    }

    /// Asks for `path` of the repository, which need not be JSON.
    pub(crate) fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        self.rest(path, &[], &[])
    }

    fn rest(&self, path: &str, options: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
        let path = format!("repos/{}/{path}", self.repository);
        let output = self.call(&[&[path.as_str()], options].concat(), input)?;
        self.failure(&output).map_or(Ok(output.stdout), Err)
    }

    /// Asks for these `fields` of the repository with GraphQL. `fragments` are those that
    /// are named in them. The answer is `None` if GitHub shows no such repository.
    pub(crate) fn query<T: DeserializeOwned>(
        &self,
        fields: &str,
        fragments: &str,
    ) -> Result<Option<T>, Error> {
        let query = format!(
            "query($owner: String!, $name: String!) {{ \
             repository(owner: $owner, name: $name) {{ {fields} }} }} {fragments}"
        );
        let (owner, name) = self.repository.split_once('/').unwrap_or_default();
        let request = json!({ "query": query, "variables": { "owner": owner, "name": name } });
        let args = ["graphql", "--input", "-"];
        let output = self.call(&args, request.to_string().as_bytes())?;
        if !output.status.success()
            && !misses_only_whole_entries(&output.stdout)
            && let Some(failure) = self.failure(&output)
        {
            return Err(failure);
        }
        let answer: Answer<T> = parsed(&output.stdout)
            .map_err(|unreadable| self.failure(&output).unwrap_or(unreadable))?;
        Ok(answer.data.repository)
    }

    /// Runs `gh api` with `args`.
    fn call(&self, args: &[&str], input: &[u8]) -> Result<Output, Error> {
        let mut gh = Command::new("gh");
        self.environment
            .apply_alone(&mut gh)
            .env("GH_PROMPT_DISABLED", "1")
            .args(["api", "--hostname", "github.com"])
            .args(args);
        run(gh, input, ANSWER_TIMEOUT).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::other(
                    "the GitHub CLI `gh` was not found; install it from https://cli.github.com and \
                     run `gh auth login`",
                )
            } else {
                Error::GitHub {
                    detail: error.to_string(),
                }
            }
        })
    }

    /// Why `gh` failed, if it did.
    fn failure(&self, output: &Output) -> Option<Error> {
        if output.status.success() {
            return None;
        }
        let said = String::from_utf8_lossy(&output.stderr);
        // `gh` ends with 4 if it has no login.
        if output.status.code() == Some(4) {
            return Some(Error::other(
                "you are not logged in to GitHub; run `gh auth login`",
            ));
        }
        if said.contains("(HTTP 404)") {
            return Some(Error::NoAccessToRepository {
                repository: self.repository.to_owned(),
            });
        }
        let lines = said
            .lines()
            .map(|line| line.trim().trim_start_matches("gh: "));
        let lines: Vec<&str> = lines.filter(|line| !line.is_empty()).collect();
        Some(Error::GitHub {
            detail: if lines.is_empty() {
                format!("gh {}", crate::error::describe_exit(output.status))
            } else {
                lines.join(" ")
            },
        })
    }
}

/// The answer to a query with GraphQL.
#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Answer<T> {
    data: Data<T>,
}

#[derive(Deserialize)]
#[serde(bound = "T: DeserializeOwned")]
struct Data<T> {
    #[serde(deserialize_with = "nullable")]
    repository: Option<T>,
}

/// Whether `answer`, with which `gh` failed, only lacks whole fields of the query, such as
/// a pull request that GitHub does not show. For a part of one that GitHub could not read,
/// such as its reviews, it sends `null`, which must not be read as "there are none".
fn misses_only_whole_entries(answer: &[u8]) -> bool {
    serde_json::from_slice::<Failed>(answer).is_ok_and(|failed| {
        let mut paths = failed.errors.iter().map(|error| error.path.len());
        // `repository`, or `repository` and the name of a field in the query.
        paths.all(|depth| (1..=2).contains(&depth))
    })
}

#[derive(Deserialize)]
struct Failed {
    errors: Vec<Failure>,
}

#[derive(Deserialize)]
struct Failure {
    /// The keys and indexes that lead to what is missing.
    path: Vec<IgnoredAny>,
}

/// A field that GitHub always sends, and sends as `null` if there is nothing. Without this,
/// serde reads a field that is missing as `null`, and Nook would go on with an answer that
/// lost it.
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// The JSON that GitHub answered.
fn parsed<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(|error| Error::GitHub {
        detail: format!("the answer cannot be read: {error}"),
    })
}

/// `text` as a value in the query of a URL.
pub(crate) fn query_value(text: &str) -> String {
    let encode = |byte: u8| match byte {
        b'-' | b'.' | b'_' | b'~' | b'/' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
            char::from(byte).to_string()
        }
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encode).collect()
}

/// Runs `command` with `input` for at most `limit`. It is killed after that.
pub(crate) fn run(command: Command, input: &[u8], limit: Duration) -> io::Result<Output> {
    Handle::current().block_on(async {
        let mut command = tokio::process::Command::from(command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = spawn(&mut command)?;
        let answer = async {
            if let Some(mut stdin) = child.stdin.take() {
                // A program that has ended already says itself why.
                let _ = stdin.write_all(input).await;
            }
            child.wait_with_output().await
        };
        timeout(limit, answer).await.unwrap_or_else(|_| {
            let seconds = limit.as_secs();
            let message = format!("no answer after {seconds} seconds");
            Err(io::Error::new(io::ErrorKind::TimedOut, message))
        })
    })
}

/// The repository on GitHub that a push to [`REMOTE`] goes to.
pub(crate) fn repository_of(repo: &Path) -> Result<String, Error> {
    let no_remote = || {
        Error::other(
            "the repository has no remote \"origin\" to push to; add one with `git remote add \
             origin <url>`",
        )
    };
    if git(repo, ["config", "--get-regexp", r"^remote\.origin\."])
        .line()?
        .is_none()
    {
        return Err(no_remote());
    }
    let urls = git(repo, ["remote", "get-url", "--push", "--all", REMOTE]).text()?;
    let mut repositories = urls.lines().map(|url| {
        parse_url(url).ok_or_else(|| {
            Error::other(format!(
                "the remote \"origin\" is not on github.com, so there is no pull request: {}",
                without_logins(url)
            ))
        })
    });
    let first = repositories.next().ok_or_else(no_remote)??;
    // Git pushes to every one of them.
    if repositories.next().is_some() {
        return Err(Error::other(
            "the remote \"origin\" has several push URLs, and Nook pushes to one repository only",
        ));
    }
    Ok(first)
}

/// `owner/name` in the URL of a repository on GitHub.
pub(crate) fn parse_url(url: &str) -> Option<String> {
    let (host, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            ["https", "http", "ssh", "git"]
                .iter()
                .find(|known| scheme.eq_ignore_ascii_case(known))?;
            rest.split_once('/')?
        }
        None => url.split_once(':')?,
    };
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    ["github.com", "www.github.com", "ssh.github.com"]
        .iter()
        .find(|known| host.eq_ignore_ascii_case(known))?;
    let path = path.trim_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    let is_name = |name: &str| {
        let mut chars = name.chars();
        !matches!(name, "" | "." | "..")
            && chars.all(|char| char.is_ascii_alphanumeric() || "-_.".contains(char))
    };
    (is_name(owner) && is_name(name)).then(|| format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;
    use std::process::Command;
    use std::time::Duration;

    use nook_test_support::{TempHome, write_executable};
    use serde_json::{Value, json};
    use tokio::runtime::Builder;
    use tokio::task::spawn_blocking;

    use super::{GitHub, parse_url, query_value, run};
    use crate::Error;
    use crate::environment::Environment;

    /// What `ask` gets from a `gh` that prints `answer` and then fails.
    fn from_failing(
        answer: &str,
        ask: impl FnOnce(&GitHub<'_>) -> Result<Value, Error> + Send + 'static,
    ) -> Result<Value, String> {
        let home = TempHome::new();
        let script = format!("#!/bin/sh\necho '{answer}'\necho 'gh: No (HTTP 422)' >&2\nexit 1\n");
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
            let mut sleep = Command::new("sleep");
            sleep.arg("30");
            run(sleep, &input, Duration::from_millis(100))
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
}
