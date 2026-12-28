//! Decides whether a command line runs something that is forbidden.
//!
//! It prevents mistakes. It is no boundary for security, because a script or a program can
//! run the same command without being seen here.

use std::collections::{BTreeMap, VecDeque};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{Part, Reason, Word, git, take_apart};

/// What an agent must not run: the defaults, and the rules of the user.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// The defaults that the user turned off.
    pub off: Vec<DefaultRule>,
    /// The rules of the user.
    pub own: Vec<Rule>,
}

/// A rule of the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    /// The commands that it forbids.
    pub commands: Vec<CommandPattern>,
    /// Why they are forbidden.
    pub reason: String,
}

/// What is forbidden unless the user turns it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultRule {
    GitPush,
    Gh,
    Nook,
}

/// The first words of the commands that a rule forbids, such as `terraform apply`. A `*`
/// at the end stands for any further words, and means the same as none.
///
/// It is stored as its text, so one that is valid now must stay valid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct CommandPattern(String);

/// Whether a command line may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Forbidden(Refusal),
    Allowed {
        /// The parts of which it is not clear what they run.
        unclear: Vec<String>,
    },
}

/// Why a command line must not run. Its text is for the agent that wanted to run it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The part of the line that is forbidden, cut off if it is long.
    pub command: String,
    /// The name of the default, or the command as the user wrote it in the rule.
    pub rule: String,
    pub reason: String,
    /// What the agent does instead.
    pub instead: String,
    /// How the user gets it done, for an agent whose user asked for it.
    pub by_user: String,
}

/// What a default forbids, and what it says about it.
struct Builtin {
    name: &'static str,
    commands: &'static [&'static str],
    /// The first words after the program of what only reads. A `*` is any word.
    reads: &'static [&'static [&'static str]],
    reason: &'static str,
    instead: &'static str,
    by_user: &'static str,
}

/// One command that is forbidden.
struct Forbidden<'a> {
    rule: &'a str,
    words: Vec<&'a str>,
    reads: &'a [&'a [&'a str]],
    reason: &'a str,
    instead: &'a str,
    by_user: &'a str,
}

/// What a rule says about a part of a command line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Allowed,
    Unclear,
    /// It is not clear, but it names what is forbidden.
    Named,
    Forbidden,
}

const DEFAULTS: &[(DefaultRule, Builtin)] = &[
    (
        DefaultRule::GitPush,
        Builtin {
            name: "git push",
            commands: &[
                "git push",
                "git send-pack",
                "git subtree push",
                "git lfs push",
            ],
            reads: &[],
            reason: "It leaves the machine before the checks.",
            instead: "Do not push. Commit your changes, and Nook pushes this branch after the \
                      checks passed.",
            by_user: "When the user ends this conversation with `f`, Nook runs the checks. If it \
                      does not push on its own then, the user can press `p` or run `nook task pr`.",
        },
    ),
    (
        DefaultRule::Gh,
        Builtin {
            name: "gh",
            commands: &["gh"],
            reads: &[
                &["help"],
                &["status"],
                &["*", "view"],
                &["*", "list"],
                &["*", "diff"],
                &["*", "status"],
                &["*", "checks"],
            ],
            reason: "It opens, merges, or closes things on GitHub.",
            instead: "Use only what reads, such as `gh pr view`, `list`, `diff`, `status`, or \
                      `checks`. Leave the rest to the user, and say what is to be done.",
            by_user: "Once this conversation is over and the checks passed, the user can open the \
                      pull request of this task with `p`, merge it with `m`, and close it with \
                      `X`, or with `nook task pr`, `merge`, and `close-pr`.",
        },
    ),
    (
        DefaultRule::Nook,
        Builtin {
            name: "nook",
            commands: &["nook"],
            reads: &[
                &["help"],
                &["status"],
                &["project", "history"],
                &["task", "history"],
                &["task", "log"],
                &["task", "diff"],
            ],
            reason: "An agent could approve its own task.",
            instead: "Use only `nook status`, `nook project history`, `nook task history`, `nook \
                      task log`, and `nook task diff`. Leave the rest to the user, and say what is to be done.",
            by_user: "The user can do it in the terminal UI, such as `f` to end this conversation \
                      and run the checks and `a` to approve the task, or run the command in \
                      another terminal.",
        },
    ),
];

const LEAVE_IT: &str = "Go on without it, and tell the user what is to be done.";
const NOTHING_IN_NOOK: &str =
    "Nook has no action for it, so the user has to run it in another terminal.";
const WRITE_IT_PLAINLY: &str = "It is not clear what this runs. Write it as a plain command of its \
                                own, without variables, `eval`, or another program around it.";

/// How many aliases of Git are looked up for one line, because they can name each other.
const LOOKUPS: usize = 100;

/// How many characters of a command a refusal shows.
const SHOWN: usize = 100;

impl Rules {
    /// Decides about a command line. `aliases` are those of Git, each with its name and
    /// what `git config alias.<name>` prints.
    #[must_use]
    pub fn check(&self, line: &str, aliases: &BTreeMap<String, String>) -> Decision {
        let forbidden = self.forbidden();
        let mut unclear = Vec::new();
        let mut lookups = LOOKUPS;
        let mut parts = VecDeque::from(take_apart(line));
        while let Some(part) = parts.pop_front() {
            let (text, verdicts): (String, Vec<Verdict>) = match part {
                Part::Command(words) => {
                    let text = text_of(&words);
                    let git = git::Command::read(&words);
                    if let Some(runs) = git.as_ref().and_then(|git| git.runs(aliases)) {
                        if let Some(left) = lookups.checked_sub(1) {
                            lookups = left;
                            parts.extend(runs);
                        } else {
                            unclear.push(text.clone());
                        }
                    }
                    let without_options = git.map(git::Command::without_options);
                    let words = without_options.as_deref().unwrap_or(&words);
                    let verdicts = forbidden.iter().map(|one| one.command(words)).collect();
                    (text, verdicts)
                }
                // It can name a command without running it, such as a script that edits a text.
                Part::Code(_) => continue,
                Part::Unknown { reason, text } => {
                    let verdicts = forbidden
                        .iter()
                        .map(|one| one.unknown(reason, &text, line))
                        .collect();
                    (text, verdicts)
                }
            };
            for (one, verdict) in forbidden.iter().zip(&verdicts) {
                let instead = match verdict {
                    Verdict::Forbidden => one.instead,
                    Verdict::Named => WRITE_IT_PLAINLY,
                    Verdict::Unclear | Verdict::Allowed => continue,
                };
                return Decision::Forbidden(Refusal {
                    command: shortened(&text),
                    rule: one.rule.to_owned(),
                    reason: one.reason.to_owned(),
                    instead: instead.to_owned(),
                    by_user: one.by_user.to_owned(),
                });
            }
            if verdicts.contains(&Verdict::Unclear) {
                unclear.push(text);
            }
        }
        Decision::Allowed { unclear }
    }

    /// Every command that is forbidden, those of the defaults first.
    fn forbidden(&self) -> Vec<Forbidden<'_>> {
        let defaults = DEFAULTS
            .iter()
            .filter(|(rule, _)| !self.off.contains(rule))
            .flat_map(|(_, default)| {
                default.commands.iter().map(|command| Forbidden {
                    rule: default.name,
                    words: command.split(' ').collect(),
                    reads: default.reads,
                    reason: default.reason,
                    instead: default.instead,
                    by_user: default.by_user,
                })
            });
        let own = self.own.iter().flat_map(|rule| {
            rule.commands.iter().map(|command| Forbidden {
                rule: &command.0,
                words: command.words(),
                reads: &[],
                reason: &rule.reason,
                instead: LEAVE_IT,
                by_user: NOTHING_IN_NOOK,
            })
        });
        defaults.chain(own).collect()
    }
}

impl Forbidden<'_> {
    /// What the rule says about a command. The options in front of each of its words do not
    /// count, as in `terraform -chdir=infra apply`.
    fn command(&self, words: &[Word]) -> Verdict {
        let (Some((program, rest)), Some((name, expected))) =
            (words.split_first(), self.words.split_first())
        else {
            return Verdict::Allowed;
        };
        if !is_called(program.text(), name) {
            return Verdict::Allowed;
        }
        let mut left = rest.iter();
        for expected in expected {
            loop {
                match left.next() {
                    Some(Word::Known(text)) if text == expected => break,
                    Some(word) if word.text().starts_with('-') => {}
                    Some(Word::Unknown(_)) => {
                        let words = words.iter().flat_map(|word| match word {
                            Word::Known(text) => vec![text.as_str()],
                            Word::Unknown(written) => words_in(written).collect(),
                        });
                        return self.named_in(words, true);
                    }
                    Some(Word::Known(_)) | None => return Verdict::Allowed,
                }
            }
        }
        if self.only_reads(rest) {
            Verdict::Allowed
        } else {
            Verdict::Forbidden
        }
    }

    /// What the rule says about a part of `line` that cannot be known.
    fn unknown(&self, reason: Reason, text: &str, line: &str) -> Verdict {
        match reason {
            // Only the name of the program counts, not the directory that it is in.
            Reason::ProgramName => {
                let program = text.split(' ').next().unwrap_or(text);
                let name = program.rfind('/').map_or(0, |slash| slash + 1);
                self.named_in(words_in(&text[name..]), true)
            }
            // What the shell reads is somewhere else on the line, as in `echo "git push" | sh`.
            Reason::StandardInput => self.named_in(words_in(line), false),
            _ => self.named_in(words_in(text), false),
        }
    }

    /// Looks for the words of the rule, in their order. One that is only known when the
    /// command runs, such as `$X`, can stand for all of them but the last.
    /// `has_unknown` says that there is such a word in front of the others.
    fn named_in<'w>(&self, words: impl Iterator<Item = &'w str>, mut has_unknown: bool) -> Verdict {
        let mut missing = self.words.as_slice();
        for word in words {
            // With its case, because a script can have `Nook` in a text that it prints.
            if self.words.last() == Some(&word) && (has_unknown || missing.len() <= 1) {
                return Verdict::Named;
            }
            has_unknown |= word.contains('$');
            if missing.first().is_some_and(|name| is_called(word, name)) {
                missing = &missing[1..];
            }
        }
        Verdict::Unclear
    }

    /// Whether the words after the program say that it only reads. An option in front of
    /// them that is not known here may take one of them as its value, so then they do not.
    /// The same goes for an option that asks for help or for the version.
    fn only_reads(&self, words: &[Word]) -> bool {
        let mut names = Vec::new();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            match word {
                word if ["-R", "--repo"].contains(&word.text()) => drop(words.next()),
                word if word.text().starts_with("--") && word.text().contains('=') => {}
                Word::Known(name) if !name.starts_with('-') => names.push(name.as_str()),
                // With a word after it, `-h` can mean something else, as in `gh repo edit -h url`.
                Word::Known(name)
                    if ["--help", "--version"].contains(&name.as_str())
                        || (name == "-h" && words.as_slice().is_empty()) =>
                {
                    return !self.reads.is_empty();
                }
                _ => break,
            }
        }
        self.reads.iter().any(|read| {
            read.len() <= names.len()
                && read
                    .iter()
                    .zip(&names)
                    .all(|(read, name)| ["*", name].contains(read))
        })
    }
}

/// Whether the program, which can have a path, is the one with this name. The case does not
/// matter, as for [`name_of`](crate::name_of).
fn is_called(program: &str, name: &str) -> bool {
    let name = name.strip_prefix("./").unwrap_or(name);
    program
        .to_ascii_lowercase()
        .strip_suffix(&name.to_ascii_lowercase())
        .is_some_and(|path| path.is_empty() || path.ends_with('/'))
}

/// The words in a script of any language.
fn words_in(text: &str) -> impl Iterator<Item = &str> {
    text.split(|char: char| char.is_whitespace() || "\"'`\\;|&<>()[]{},=".contains(char))
        .filter(|word| !word.is_empty())
}

fn text_of(words: &[Word]) -> String {
    words.iter().map(Word::text).collect::<Vec<_>>().join(" ")
}

/// The text on one line, and cut off if it is long.
fn shortened(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

impl CommandPattern {
    fn words(&self) -> Vec<&str> {
        let mut words: Vec<&str> = self.0.split_whitespace().collect();
        words.pop_if(|last| *last == "*");
        words
    }
}

impl FromStr for CommandPattern {
    /// What is wrong, for people to read.
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let pattern = Self(text.to_owned());
        let words = pattern.words();
        let problem = match words.as_slice() {
            [] if text.trim().is_empty() => "must not be empty",
            // These mean something to the shell. Here they would match only themselves, and
            // the rule would silently miss the commands that it is meant for.
            _ if text.contains(|char| "\"'\\$`;&|<>(){}[]?".contains(char)) => {
                "must be the plain words of one command, without quotes, variables, \
                 redirections, or patterns"
            }
            words if words.iter().any(|word| word.contains('*')) => {
                "can have a `*` only as its last word, where it stands for any further words"
            }
            [] => "must start with the name of a program",
            [program, ..] if program.starts_with('-') || program.contains('=') => {
                "must start with the name of a program"
            }
            ["git", option, ..] if option.starts_with('-') => {
                "must have the command of Git right after `git`, because the options between \
                 them do not count"
            }
            _ => return Ok(pattern),
        };
        Err(format!("invalid command {text:?}: {problem}"))
    }
}

impl From<CommandPattern> for String {
    fn from(pattern: CommandPattern) -> Self {
        pattern.0
    }
}

impl TryFrom<String> for CommandPattern {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}
