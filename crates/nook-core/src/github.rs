//! Asking GitHub through `gh`, the GitHub CLI, which brings the login.
//!
//! What GitHub answers is read strictly. Nook goes on only with an answer that has every
//! value it asks for, and [`nullable`] marks what GitHub may leave out.

use std::collections::HashMap;
use std::fmt::{Display, Write as _};
use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde::de::DeserializeOwned;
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

impl<'a> GitHub<'a> {
    /// The same GitHub with another `repository`.
    pub(crate) fn at(&self, repository: &'a str) -> Self {
        Self {
            environment: self.environment,
            repository,
        }
    }
}

impl GitHub<'_> {
    /// Asks for `path` of the repository.
    pub(crate) fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        parsed(&self.rest(path, &[], &[])?)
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

    /// Asks for what `path` of the repository does. The answer says nothing more.
    pub(crate) fn post(&self, path: &str) -> Result<(), Error> {
        self.rest(path, &["--method", "POST"], &[]).map(drop)
    }

    /// Deletes `path` of the repository.
    pub(crate) fn delete(&self, path: &str) -> Result<(), Error> {
        self.rest(path, &["--method", "DELETE"], &[]).map(drop)
    }

    /// Asks for `path` of the repository, which is no JSON but text that can have escape
    /// sequences in it.
    ///
    /// A new `gh` prints them only with an option. An older one does not know the option,
    /// says so before it asks GitHub, and prints them without it.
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

    /// Asks for these `fields` of the repository with GraphQL. `fragments` are those that
    /// are named in them. The answer is `None` if GitHub shows no such repository.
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

    /// Asks for all `parts` with GraphQL in one request. What GitHub cannot read in one of
    /// them is an error of that one alone.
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
            holes: errors.iter().filter_map(Failure::hole).collect(),
        })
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

/// Fields of the repository that a request with GraphQL asks for under a name.
pub(crate) struct Part<'a> {
    /// What the answer has them under.
    pub(crate) name: &'static str,
    pub(crate) fields: String,
    /// The fragments that are named in the fields.
    pub(crate) fragments: &'a str,
    /// Whether the rest of the part can be used although GitHub could not read something.
    pub(crate) may_lack: fn(&Failure) -> bool,
}

/// What GitHub said about each [`Part`].
pub(crate) struct Answers {
    parts: HashMap<String, Result<Value, Error>>,
    /// Why GitHub could not read an entry of a part or something in it, by the names of both.
    holes: HashMap<(String, String), String>,
}

impl Answers {
    /// The part `name`, which was asked for, or `None` if GitHub shows no such repository.
    pub(crate) fn take<T: DeserializeOwned>(&mut self, name: &str) -> Result<Option<T>, Error> {
        let part = self.parts.remove(name).expect("the part was asked for")?;
        serde_json::from_value(part).map_err(unreadable)
    }

    /// Fails if GitHub could not read the `entry` of the part `name`, or something in it. What
    /// it sent of the entry can look whole then.
    pub(crate) fn ensure_whole(&self, name: &str, entry: &str) -> Result<(), Error> {
        let hole = self.holes.get(&(name.to_owned(), entry.to_owned()));
        hole.map_or(Ok(()), |detail| {
            let detail = detail.clone();
            Err(Error::GitHub { detail })
        })
    }
}

/// The answer to a query with GraphQL.
#[derive(Deserialize)]
struct Answer {
    data: HashMap<String, Value>,
}

#[derive(Deserialize)]
struct Failed {
    errors: Vec<Failure>,
}

/// Something that GitHub could not read. It sends `null` for it, which must not be read as
/// "there are none".
#[derive(Deserialize)]
pub(crate) struct Failure {
    /// The keys and indexes that lead to it. The first one is the name of the part.
    path: Vec<Value>,
    #[serde(rename = "type")]
    kind: Option<String>,
    message: Option<String>,
}

impl Failure {
    fn is_in(&self, part: &str) -> bool {
        self.path.first().is_some_and(|first| first == part)
    }

    /// Whether it is the part or a whole field of it, such as a pull request that GitHub
    /// does not show, and not something inside of one, such as its reviews.
    pub(crate) fn is_about_a_whole_entry(&self) -> bool {
        self.path.len() <= 2
    }

    /// Whether it is one entry of the part or something inside of one, and not the part. Who goes
    /// on with the others has to ask [`Answers::ensure_whole`] about each.
    pub(crate) fn is_about_one_entry(&self) -> bool {
        self.hole().is_some()
    }

    /// The names of the part and of its entry that GitHub could not read as a whole, and why.
    fn hole(&self) -> Option<((String, String), String)> {
        let name = |at: usize| Some(self.path.get(at)?.as_str()?.to_owned());
        let why = "GitHub could not read it and does not say why";
        let why = self.message.clone().unwrap_or_else(|| why.to_owned());
        Some(((name(0)?, name(1)?), why))
    }

    /// Whether it is a whole entry that GitHub does not have, or hides from the login.
    pub(crate) fn is_a_missing_entry(&self) -> bool {
        self.is_about_a_whole_entry() && self.kind.as_deref() == Some("NOT_FOUND")
    }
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

/// Whether what the author of a text is to the repository, in the words of GitHub, makes
/// them one of those whose text reaches an agent without a person who has read it.
pub(crate) fn is_member(role: &str) -> bool {
    matches!(role, "OWNER" | "MEMBER" | "COLLABORATOR")
}

/// The JSON that GitHub answered.
fn parsed<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(unreadable)
}

/// The error for an answer that Nook cannot use because of `why`.
pub(crate) fn unreadable(why: impl Display) -> Error {
    Error::GitHub {
        detail: format!("the answer cannot be read: {why}"),
    }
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

    use nook_test_support::{TempHome, run_until_stopped, write_executable};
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
}
