//! Asking GitHub through `gh`, which brings the login. nook goes on only with an answer that has
//! every value it asks for, and [`nullable`] marks what GitHub may leave out.

use std::collections::HashMap;
use std::fmt::{Display, Write as _};
use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use nook_protocol::text::{plain, plain_line};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::runtime::Handle;
use tokio::time::timeout;

use crate::Error;
use crate::repository::git::{git, without_logins};
use crate::system::environment::Environment;
use crate::system::spawn::spawn;

pub use nook_protocol::github::*;

pub(crate) const REMOTE: &str = "origin";

const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
pub(crate) struct GitHub<'a> {
    pub(crate) environment: &'a Environment,
    pub(crate) repository: &'a str,
}

impl<'a> GitHub<'a> {
    pub(crate) fn at(&self, repository: &'a str) -> Self {
        Self {
            environment: self.environment,
            repository,
        }
    }
}

impl GitHub<'_> {
    pub(crate) fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        parsed(&self.rest(path, &[], &[])?)
    }

    pub(crate) fn send<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        input: &Value,
    ) -> Result<T, Error> {
        let options = ["--method", method, "--input", "-"];
        parsed(&self.rest(path, &options, input.to_string().as_bytes())?)
    }

    pub(crate) fn delete(&self, path: &str) -> Result<(), Error> {
        self.rest(path, &["--method", "DELETE"], &[]).map(drop)
    }

    /// For an answer that is text and can have escape sequences. A new `gh` prints them only with
    /// an option, which an older one does not know.
    pub(crate) fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        match self.rest(path, &["--allow-escape-sequences"], &[]) {
            Err(Error::GitHub { detail })
                if detail.contains("unknown flag: --allow-escape-sequences") =>
            {
                self.rest(path, &[], &[])
            }
            answer => answer,
        }
    }

    fn rest(&self, path: &str, options: &[&str], input: &[u8]) -> Result<Vec<u8>, Error> {
        let path = format!("repos/{}/{path}", self.repository);
        let output = self.call(&[&[path.as_str()], options].concat(), input)?;
        self.failure(&output).map_or(Ok(output.stdout), Err)
    }

    /// `fragments` are those that are named in `fields`. `None` if GitHub shows no such repository.
    pub(crate) fn query<T: DeserializeOwned>(
        &self,
        fields: &str,
        fragments: &str,
    ) -> Result<Option<T>, Error> {
        let part = Part {
            name: "repository",
            fields: fields.to_owned(),
            fragments,
            may_lack: Failure::is_about_a_whole_entry,
        };
        self.ask(std::slice::from_ref(&part))?.take(part.name)
    }

    /// What GitHub cannot read in one of the `parts` is an error of that one alone.
    pub(crate) fn ask(&self, parts: &[Part<'_>]) -> Result<Answers, Error> {
        let mut query = "query($owner: String!, $name: String!) {".to_owned();
        for Part { name, fields, .. } in parts {
            let _ = write!(
                query,
                " {name}: repository(owner: $owner, name: $name) {{ {fields} }}"
            );
        }
        query += " }";
        for part in parts {
            // GraphQL refuses a fragment that is there twice.
            if !query.contains(part.fragments) {
                query += " ";
                query += part.fragments;
            }
        }
        let (owner, name) = self.repository.split_once('/').unwrap_or_default();
        let request = json!({ "query": query, "variables": { "owner": owner, "name": name } });
        let args = ["graphql", "--input", "-"];
        let output = self.call(&args, request.to_string().as_bytes())?;
        let mut errors = Vec::new();
        if let Some(failure) = self.failure(&output) {
            let Ok(failed) = serde_json::from_slice::<Failed>(&output.stdout) else {
                return Err(failure);
            };
            errors = failed.errors;
            let of_a_part = |error: &Failure| parts.iter().any(|part| error.is_in(part.name));
            if !errors.iter().all(of_a_part) {
                return Err(failure);
            }
        }
        let mut answer: Answer = parsed(&output.stdout)
            .map_err(|unreadable| self.failure(&output).unwrap_or(unreadable))?;
        let read = |part: &Part<'_>| {
            let mut errors = errors.iter().filter(|error| error.is_in(part.name));
            let found = if errors.all(part.may_lack) {
                let found = answer.data.remove(part.name);
                found.ok_or_else(|| unreadable(format!("it has no {:?}", part.name)))
            } else {
                Err(self.failure(&output).expect("only a failure has errors"))
            };
            (part.name.to_owned(), found)
        };
        Ok(Answers {
            parts: parts.iter().map(read).collect(),
        })
    }

    /// `$input` is the only variable of `mutation`. The inner error is a clear no of GitHub. With
    /// the outer one, nobody knows whether it did what it was asked.
    pub(crate) fn mutate(&self, mutation: &str, input: &Value) -> Result<Result<(), Error>, Error> {
        let request = json!({ "query": mutation, "variables": { "input": input } });
        let args = ["graphql", "--input", "-"];
        let output = self.call(&args, request.to_string().as_bytes())?;
        let Some(failure) = self.failure(&output) else {
            return Ok(Ok(()));
        };
        let failed = serde_json::from_slice::<Failed>(&output.stdout);
        let is_refused = failed.is_ok_and(|failed| {
            !failed.errors.is_empty() && failed.errors.iter().all(Failure::is_refusal)
        });
        if is_refused {
            Ok(Err(failure))
        } else {
            Err(failure)
        }
    }

    fn call(&self, args: &[&str], input: &[u8]) -> Result<Output, Error> {
        let mut gh = Command::new("gh");
        self.environment
            .apply_alone(&mut gh)
            .env("GH_PROMPT_DISABLED", "1")
            .args(["api", "--hostname", "github.com"])
            .args(args);
        run(gh, input, ANSWER_TIMEOUT).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => Error::other(
                "the GitHub CLI `gh` was not found; install it from https://cli.github.com and \
                 run `gh auth login`",
            ),
            io::ErrorKind::TimedOut => no_answer(error.to_string()),
            _ => Error::GitHub {
                detail: error.to_string(),
            },
        })
    }

    fn failure(&self, output: &Output) -> Option<Error> {
        if output.status.success() {
            return None;
        }
        // What GitHub says is recorded and can reach an agent.
        let said = plain(&String::from_utf8_lossy(&output.stderr));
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
        let detail = if lines.is_empty() {
            format!("gh {}", crate::system::error::describe_exit(output.status))
        } else {
            lines.join(" ")
        };
        // `gh` prints what GitHub answered, also if that is a refusal, and names its status.
        let has_answer = !output.stdout.is_empty() || said.contains("(HTTP ");
        Some(if !has_answer && is_lost(&said) {
            no_answer(detail)
        } else {
            Error::GitHub { detail }
        })
    }
}

pub(crate) struct Part<'a> {
    pub(crate) name: &'static str,
    pub(crate) fields: String,
    pub(crate) fragments: &'a str,
    pub(crate) may_lack: fn(&Failure) -> bool,
}

pub(crate) struct Answers {
    parts: HashMap<String, Result<Value, Error>>,
}

impl Answers {
    pub(crate) fn take<T: DeserializeOwned>(&mut self, name: &str) -> Result<Option<T>, Error> {
        let part = self.parts.remove(name).expect("the part was asked for")?;
        serde_json::from_value(part).map_err(unreadable)
    }
}

#[derive(Deserialize)]
struct Answer {
    data: HashMap<String, Value>,
}

#[derive(Deserialize)]
struct Failed {
    errors: Vec<Failure>,
}

/// GitHub sends `null` for what it could not read, which must not be read as "there are none".
#[derive(Deserialize)]
pub(crate) struct Failure {
    /// Keys and indexes. The first one is the name of the part.
    path: Vec<Value>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl Failure {
    fn is_in(&self, part: &str) -> bool {
        self.path.first().is_some_and(|first| first == part)
    }

    /// GitHub names no kind for a fault of its own.
    fn is_refusal(&self) -> bool {
        let kind = self.kind.as_deref();
        matches!(kind, Some("UNPROCESSABLE" | "FORBIDDEN" | "NOT_FOUND"))
    }

    /// Such as a pull request that GitHub does not show, and not something inside of one.
    pub(crate) fn is_about_a_whole_entry(&self) -> bool {
        self.path.len() <= 2
    }

    /// GitHub does not have it, or hides it from the login.
    pub(crate) fn is_a_missing_entry(&self) -> bool {
        self.is_about_a_whole_entry() && self.kind.as_deref() == Some("NOT_FOUND")
    }
}

/// For a field that GitHub always sends. Without this, serde reads a missing field as `null`, and
/// nook would go on with an answer that lost it.
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// The text of these authors reaches an agent without a person who has read it.
pub(crate) fn is_member(role: &str) -> bool {
    matches!(role, "OWNER" | "MEMBER" | "COLLABORATOR")
}

fn parsed<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(unreadable)
}

fn no_answer(detail: String) -> Error {
    Error::NoAnswer {
        what: "GitHub did not answer as expected".to_owned(),
        detail,
    }
}

/// Whoever goes on asking then is kept out for longer.
pub(crate) fn is_rate_limit(error: &Error) -> bool {
    matches!(error, Error::GitHub { detail }
        if detail.contains("(HTTP 429)") || detail.to_lowercase().contains("rate limit"))
}

/// Counts only what `gh`, Git, or `ssh` says for sure about the connection.
pub(crate) fn is_lost(said: &str) -> bool {
    const REFUSED: [&str; 6] = [
        "permission denied",
        "access denied",
        "authenticat",
        "host key",
        "could not read username",
        "could not read password",
    ];
    // What `gh`, `curl` in Git, and `ssh` say, in this order.
    const LOST: [&str; 26] = [
        "error connecting to ",
        "dial tcp",
        "no such host",
        "i/o timeout",
        "handshake timeout",
        "deadline exceeded",
        "unexpected eof",
        "\": eof",
        "connection lost",
        "could not resolve ",
        "couldn't connect to server",
        "connection refused",
        "connection reset",
        "connection closed by ",
        "closed by remote host",
        "timed out",
        "timeout was reached",
        "timeout, server ",
        "no route to host",
        "network is unreachable",
        "network is down",
        "host is down",
        "broken pipe",
        "empty reply from server",
        "ssl_error_syscall",
        "the remote end hung up unexpectedly",
    ];
    let said = said.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|words| said.contains(words));
    has(&LOST) && !has(&REFUSED)
}

pub(crate) fn unreadable(why: impl Display) -> Error {
    // The error can quote the answer.
    let why = plain_line(&why.to_string());
    Error::GitHub {
        detail: format!("the answer cannot be read: {why}"),
    }
}

pub(crate) fn query_value(text: &str) -> String {
    let encode = |byte: u8| match byte {
        b'-' | b'.' | b'_' | b'~' | b'/' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => {
            char::from(byte).to_string()
        }
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encode).collect()
}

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
    // Git pushes to every push URL.
    if repositories.next().is_some() {
        return Err(Error::other(
            "the remote \"origin\" has several push URLs, and nook pushes to one repository only",
        ));
    }
    Ok(first)
}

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
mod tests;
