//! The programs that run another command, and how to find it in their words.

use crate::{Part, Reason, Word, is_assignment, name_of, syntax};

/// A program that runs the command in its words, and its options. An option that is not
/// listed may take the next word as its value, so then the command is not known.
struct Program {
    names: &'static [&'static str],
    /// The options without a value.
    flags: &'static [&'static str],
    /// The options with a value.
    values: &'static [&'static str],
    /// The options with which it runs nothing.
    stops: &'static [&'static str],
    runs: Runs,
}

/// Which command a program runs.
enum Runs {
    /// The words after its options.
    Rest,
    /// The words after its options and one more word.
    AfterOne,
    /// The words after its options and the variables that it sets.
    AfterVariables,
    /// The words after its options, with more words from its standard input.
    WithInput,
    /// The script after its options with `-c`, a file without it, or its standard input.
    Script,
    /// Code in another language, which is the value of one of these options.
    Code(&'static [&'static str]),
    /// The words after its options and the name of another machine, which runs them.
    Remote,
}

const PROGRAMS: &[Program] = &[
    Program {
        names: &["sh", "bash", "dash", "ksh", "zsh"],
        flags: &[
            "-a",
            "-b",
            "-c",
            "-e",
            "-f",
            "-h",
            "-i",
            "-k",
            "-l",
            "-m",
            "-n",
            "-p",
            "-r",
            "-s",
            "-t",
            "-u",
            "-v",
            "-x",
            "-B",
            "-C",
            "-E",
            "-H",
            "-P",
            "-T",
            "--login",
            "--noediting",
            "--noprofile",
            "--norc",
            "--posix",
            "--restricted",
            "--verbose",
        ],
        values: &["-o", "-O", "--init-file", "--rcfile"],
        stops: &["--help", "--version"],
        runs: Runs::Script,
    },
    Program {
        names: &["env"],
        flags: &[
            "-0",
            "-i",
            "-v",
            "--debug",
            "--ignore-environment",
            "--null",
        ],
        values: &["-C", "-P", "-u", "--chdir", "--unset"],
        stops: &["--help", "--version"],
        runs: Runs::AfterVariables,
    },
    Program {
        names: &["sudo"],
        flags: &[
            "-A",
            "-b",
            "-B",
            "-E",
            "-H",
            "-k",
            "-n",
            "-N",
            "-P",
            "-S",
            "--askpass",
            "--background",
            "--bell",
            "--no-update",
            "--non-interactive",
            "--preserve-env",
            "--preserve-groups",
            "--reset-timestamp",
            "--set-home",
            "--stdin",
        ],
        values: &[
            "-C",
            "-D",
            "-g",
            "-p",
            "-r",
            "-R",
            "-t",
            "-T",
            "-u",
            "--chdir",
            "--chroot",
            "--close-from",
            "--command-timeout",
            "--group",
            "--prompt",
            "--role",
            "--type",
            "--user",
        ],
        stops: &[
            "-K",
            "-l",
            "-v",
            "-V",
            "--help",
            "--list",
            "--remove-timestamp",
            "--validate",
            "--version",
        ],
        runs: Runs::AfterVariables,
    },
    Program {
        names: &["xargs"],
        flags: &[
            "-0",
            "-o",
            "-p",
            "-r",
            "-t",
            "-x",
            "--exit",
            "--interactive",
            "--no-run-if-empty",
            "--null",
            "--open-tty",
            "--verbose",
        ],
        values: &[
            "-a",
            "-d",
            "-E",
            "-I",
            "-L",
            "-n",
            "-P",
            "-R",
            "-s",
            "-S",
            "--arg-file",
            "--delimiter",
            "--max-args",
            "--max-chars",
            "--max-procs",
        ],
        stops: &["--help", "--version"],
        runs: Runs::WithInput,
    },
    Program {
        names: &["nohup", "builtin"],
        flags: &[],
        values: &[],
        stops: &["--help", "--version"],
        runs: Runs::Rest,
    },
    Program {
        names: &["time"],
        flags: &[
            "-a",
            "-h",
            "-l",
            "-p",
            "-v",
            "--append",
            "--portability",
            "--verbose",
        ],
        values: &["-f", "-o", "--format", "--output"],
        stops: &["--help", "--version"],
        runs: Runs::Rest,
    },
    Program {
        names: &["exec"],
        flags: &["-c", "-l"],
        values: &["-a"],
        stops: &[],
        runs: Runs::Rest,
    },
    Program {
        names: &["command"],
        flags: &["-p"],
        values: &[],
        stops: &["-v", "-V"],
        runs: Runs::Rest,
    },
    Program {
        names: &["nice"],
        flags: &[],
        values: &["-n", "--adjustment"],
        stops: &["--help", "--version"],
        runs: Runs::Rest,
    },
    Program {
        names: &["timeout"],
        flags: &[
            "-f",
            "-p",
            "-v",
            "--foreground",
            "--preserve-status",
            "--verbose",
        ],
        values: &["-k", "-s", "--kill-after", "--signal"],
        stops: &["--help", "--version"],
        runs: Runs::AfterOne,
    },
    Program {
        names: &["python", "python3"],
        flags: &[
            "-b", "-B", "-d", "-E", "-i", "-I", "-O", "-P", "-q", "-s", "-S", "-u", "-v", "-x",
        ],
        values: &["-c", "-W", "-X"],
        // What follows `-m` belongs to the module.
        stops: &["-h", "-m", "-V", "--help", "--version"],
        runs: Runs::Code(&["-c"]),
    },
    Program {
        names: &["node"],
        flags: &[
            "-c",
            "-i",
            "--check",
            "--enable-source-maps",
            "--env-file",
            "--experimental-strip-types",
            "--input-type",
            "--inspect",
            "--inspect-brk",
            "--interactive",
            "--max-old-space-size",
            "--no-warnings",
            "--test",
            "--trace-warnings",
            "--watch",
        ],
        values: &[
            "-C",
            "-e",
            "-p",
            "-r",
            "--conditions",
            "--eval",
            "--import",
            "--loader",
            "--print",
            "--require",
        ],
        stops: &["-h", "-v", "--help", "--version"],
        runs: Runs::Code(&["-e", "-p", "--eval", "--print"]),
    },
    Program {
        names: &["ruby"],
        flags: &[
            "-0",
            "-a",
            "-c",
            "-d",
            "-i",
            "-l",
            "-n",
            "-p",
            "-s",
            "-S",
            "-v",
            "-w",
            "--verbose",
        ],
        values: &["-C", "-e", "-E", "-F", "-I", "-r"],
        stops: &["-h", "--help", "--version"],
        runs: Runs::Code(&["-e"]),
    },
    Program {
        names: &["perl"],
        flags: &[
            "-0", "-a", "-c", "-f", "-i", "-l", "-n", "-p", "-s", "-S", "-t", "-T", "-u", "-U",
            "-w", "-W", "-X",
        ],
        values: &["-e", "-E", "-F", "-I", "-m", "-M"],
        stops: &["-h", "-v", "-V", "--help", "--version"],
        runs: Runs::Code(&["-e", "-E"]),
    },
    Program {
        names: &["ssh"],
        flags: &[
            "-4", "-6", "-a", "-A", "-C", "-f", "-g", "-k", "-K", "-M", "-n", "-N", "-q", "-s",
            "-t", "-T", "-v", "-x", "-X", "-y", "-Y",
        ],
        values: &[
            "-b", "-B", "-c", "-D", "-e", "-E", "-F", "-i", "-I", "-J", "-l", "-L", "-m", "-o",
            "-O", "-p", "-P", "-R", "-S", "-w", "-W",
        ],
        stops: &["-G", "-Q", "-V"],
        runs: Runs::Remote,
    },
];

/// The commands of the shell that run a script which is never known.
const SCRIPTS: &[(&[&str], Reason)] = &[
    (&["eval", "trap", "alias"], Reason::Script),
    (&["source", "."], Reason::ScriptFile),
];

/// What reads a script from the standard input of a command.
pub enum Reader {
    /// A shell, with the part that says so if the script is not known.
    Shell(Part),
    /// A program for another language.
    Other,
}

/// The words of a call after its options.
struct Call {
    options: Vec<(String, Word)>,
    rest: Vec<Word>,
}

/// Adds the command with these words, and what it runs. Returns what reads a script from its
/// standard input, if something does.
pub fn run(words: &[Word], levels: usize, parts: &mut Vec<Part>) -> Option<Reader> {
    let name = match words.first()? {
        Word::Unknown(_) => {
            parts.push(unknown(Reason::ProgramName, words));
            return None;
        }
        Word::Known(program) => name_of(program),
    };
    let name = name.as_str();
    let Some(levels) = levels.checked_sub(1) else {
        parts.push(unknown(Reason::TooDeep, words));
        return None;
    };
    parts.push(Part::Command(words.to_vec()));
    if let Some((_, reason)) = SCRIPTS.iter().find(|(names, _)| names.contains(&name)) {
        parts.push(unknown(*reason, words));
    }
    if name == "find" {
        find(words, levels, parts);
    }
    let program = PROGRAMS.iter().find(|one| one.names.contains(&name))?;
    program.run(words, levels, parts)
}

/// Like [`run`] for a command whose standard input is not that of the program that runs it, or
/// is shared with other commands. So what it reads is not known.
fn run_without_input(words: &[Word], levels: usize, parts: &mut Vec<Part>) {
    if let Some(Reader::Shell(part)) = run(words, levels, parts) {
        parts.push(part);
    }
}

impl Program {
    fn run(&self, words: &[Word], levels: usize, parts: &mut Vec<Part>) -> Option<Reader> {
        let Ok(call) = self.call(words) else {
            parts.push(unknown(Reason::Option, words));
            return None;
        };
        let Call { options, mut rest } = call?;
        match self.runs {
            Runs::Rest => {}
            Runs::AfterOne => drop(rest.drain(..rest.len().min(1))),
            Runs::AfterVariables => {
                let variables = rest.iter().take_while(|word| match word {
                    Word::Known(text) => text.contains('='),
                    Word::Unknown(written) => is_assignment(written),
                });
                rest.drain(..variables.count());
            }
            Runs::WithInput => {
                if rest.is_empty() {
                    rest.push(Word::Known("echo".to_owned()));
                }
                match options.iter().find(|(name, _)| name == "-I") {
                    Some((_, mark)) => fill(&mut rest, mark),
                    None => rest.push(Word::Unknown("{}".to_owned())),
                }
                run_without_input(&rest, levels, parts);
                return None;
            }
            Runs::Script => {
                let mut names = options.iter().map(|(name, _)| name.as_str());
                let from = names.find(|name| ["-c", "-s"].contains(name));
                let reason = match (from, rest.first()) {
                    (Some("-c"), Some(Word::Known(script))) => {
                        syntax::read(script, levels, parts);
                        return None;
                    }
                    (Some("-c"), Some(Word::Unknown(_))) => Reason::Script,
                    (None, Some(_)) => Reason::ScriptFile,
                    (Some(_), _) | (None, None) => {
                        return Some(Reader::Shell(unknown(Reason::StandardInput, words)));
                    }
                };
                parts.push(unknown(reason, words));
                return None;
            }
            Runs::Code(code) => {
                if options
                    .iter()
                    .any(|(name, _)| code.contains(&name.as_str()))
                {
                    parts.push(unknown(Reason::Script, words));
                    return None;
                }
                return rest.is_empty().then_some(Reader::Other);
            }
            Runs::Remote => {
                if rest.len() > 1 {
                    parts.push(unknown(Reason::Script, words));
                }
                return None;
            }
        }
        run(&rest, levels, parts)
    }

    /// Reads the options. `None` if it runs nothing with them, and an error if one of them
    /// is not known.
    fn call(&self, words: &[Word]) -> Result<Option<Call>, ()> {
        let mut options = Vec::new();
        let mut words = words.iter().skip(1).cloned().peekable();
        while let Some(word) = words.next_if(|word| word.text().starts_with('-')) {
            let text = word.text();
            if text == "--" {
                break;
            }
            if text == "-" && matches!(self.runs, Runs::Code(_)) {
                // The code comes from the standard input, and the words after it belong to it.
                return Ok(Some(Call {
                    options,
                    rest: Vec::new(),
                }));
            }
            let is_long = text.starts_with("--");
            // The letters of `-abc` are options, up to one with a value, as in `-xvalue`.
            let mut left = &text[1..];
            while let Some(letter) = left.chars().next() {
                left = &left[letter.len_utf8()..];
                let (name, value) = if is_long {
                    match text.split_once('=') {
                        Some((name, value)) => (name.to_owned(), Some(value)),
                        None => (text.to_owned(), None),
                    }
                } else {
                    let value = Some(left).filter(|left| !left.is_empty());
                    (format!("-{letter}"), value)
                };
                let listed = |list: &[&str]| list.contains(&name.as_str());
                if listed(self.stops) {
                    return Ok(None);
                }
                if listed(self.values) {
                    let value = match (value, &word) {
                        (None, _) => words.next().ok_or(())?,
                        (Some(value), Word::Known(_)) => Word::Known(value.to_owned()),
                        (Some(value), Word::Unknown(_)) => Word::Unknown(value.to_owned()),
                    };
                    let is_code =
                        matches!(self.runs, Runs::Code(code) if code.contains(&name.as_str()));
                    options.push((name, value));
                    if is_code {
                        // The words after it belong to the code.
                        return Ok(Some(Call {
                            options,
                            rest: words.collect(),
                        }));
                    }
                    break;
                }
                if !listed(self.flags) {
                    return Err(());
                }
                options.push((name, word.clone()));
                if is_long {
                    break;
                }
            }
        }
        Ok(Some(Call {
            options,
            rest: words.collect(),
        }))
    }
}

/// The commands after `-exec` and the like, up to `;` or `{} +`.
fn find(words: &[Word], levels: usize, parts: &mut Vec<Part>) {
    let mut words = words.iter();
    while words
        .by_ref()
        .any(|word| ["-exec", "-execdir", "-ok", "-okdir"].contains(&word.text()))
    {
        let mut command: Vec<Word> = Vec::new();
        for word in words.by_ref() {
            match (command.last().map(Word::text), word.text()) {
                (_, ";") | (Some("{}"), "+") => break,
                _ => command.push(word.clone()),
            }
        }
        fill(&mut command, &Word::Known("{}".to_owned()));
        run_without_input(&command, levels, parts);
    }
}

/// Marks the words in which the program puts something else in place of `mark`.
fn fill(words: &mut [Word], mark: &Word) {
    for word in words {
        if matches!(mark, Word::Unknown(_)) || word.text().contains(mark.text()) {
            *word = Word::Unknown(word.text().to_owned());
        }
    }
}

fn unknown(reason: Reason, words: &[Word]) -> Part {
    let words: Vec<&str> = words.iter().map(Word::text).collect();
    Part::Unknown {
        reason,
        text: words.join(" "),
    }
}
