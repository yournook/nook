//! A TOML file that describes several tasks, which `nook run --file` creates.
//!
//! This module has no I/O. It turns the text into the [`PlannedTask`]s of
//! [`Request::RunAll`](crate::service::protocol::Request::RunAll) and knows the line of everything
//! in them, so that a [`Mistake`] that the daemon finds can be shown with its line.
//! `docs/task-files.md` describes the format.

use std::str::FromStr;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::records::queue::Priority;
use crate::records::task::TaskId;
use crate::service::scheduler::{Field, Mistake, Needed, PlannedTask};

/// What an entry can have.
const KEYS: &str = "name, prompt, issue, after, priority, agent, scope, branch, title";

/// The tasks of a file.
#[derive(Debug, Default)]
pub struct TaskFile {
    /// They can be created only if the file has no mistake.
    pub tasks: Vec<PlannedTask>,
    /// The lines of each task.
    lines: Vec<Lines>,
    mistakes: Vec<FileMistake>,
    /// How many of the mistakes are in an entry with a name.
    in_named: usize,
}

/// Something that is wrong in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMistake {
    /// Counted from 1.
    pub line: usize,
    /// A sentence for a person.
    pub message: String,
}

#[derive(Debug)]
struct Lines {
    /// The line where the task begins.
    start: usize,
    fields: Vec<(Field, usize)>,
}

type Value<'a> = Spanned<DeValue<'a>>;

impl TaskFile {
    /// Reads `text`. If it is not valid TOML, there are no tasks, because nobody knows then
    /// what the rest means.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut file = Self::default();
        let line_at = |offset: usize| {
            let before = text.as_bytes().iter().take(offset);
            before.filter(|&&byte| byte == b'\n').count() + 1
        };
        let line_of = |value: &Value| line_at(value.span().start);
        let (root, errors) = DeTable::parse_recoverable(text);
        for error in &errors {
            let line = line_at(error.span().map_or(0, |span| span.start));
            file.add(line, error.message());
        }
        if !errors.is_empty() {
            return file;
        }
        for (key, value) in root.get_ref() {
            let key = key.get_ref();
            let line = line_of(value);
            if key != "task" {
                file.add(
                    line,
                    format!("unknown key {key:?}; each task is a [[task]]"),
                );
                continue;
            }
            let DeValue::Array(entries) = value.get_ref() else {
                file.add(line, "write [[task]] with two brackets on each side");
                continue;
            };
            for entry in entries {
                match entry.get_ref() {
                    DeValue::Table(entry_table) => {
                        file.read_task(line_of(entry), entry_table, line_of);
                    }
                    _ => file.add(line_of(entry), "a task has to be a table"),
                }
            }
        }
        file
    }

    /// Whether nothing is wrong as far as the file alone tells.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.mistakes.is_empty()
    }

    /// Whether a mistake hides which task an entry is about. Only a name tells that despite a
    /// mistake in the entry.
    #[must_use]
    pub fn is_unclear(&self) -> bool {
        self.in_named != self.mistakes.len()
    }

    /// The mistakes in the file and those that the daemon `found` in its tasks, by line.
    #[must_use]
    pub fn mistakes(&self, found: Vec<Mistake>) -> Vec<FileMistake> {
        let found = found.into_iter().map(|mistake| {
            let line = self.lines.get(mistake.task).map_or(1, |lines| {
                let mut fields = lines.fields.iter();
                let field = fields.find(|(field, _)| *field == mistake.field);
                field.map_or(lines.start, |&(_, line)| line)
            });
            FileMistake {
                line,
                message: mistake.message,
            }
        });
        let mut all: Vec<_> = self.mistakes.iter().cloned().chain(found).collect();
        all.sort_by_key(|mistake| mistake.line);
        all
    }

    fn add(&mut self, line: usize, message: impl Into<String>) {
        self.mistakes.push(FileMistake {
            line,
            message: message.into(),
        });
    }

    fn read_task(&mut self, start: usize, table: &DeTable, line_of: impl Fn(&Value) -> usize) {
        let mut task = PlannedTask::default();
        let mut fields = Vec::new();
        let before = self.mistakes.len();
        for (key, value) in table {
            let key: &str = key.get_ref();
            let line = line_of(value);
            let read = match key {
                "name" => string(value).map(|name| {
                    fields.push((Field::Name, line));
                    task.name = Some(name);
                }),
                "prompt" => string(value).map(|prompt| {
                    fields.push((Field::Prompt, line));
                    task.prompt = Some(prompt);
                }),
                "issue" => number(value).map(|issue| {
                    fields.push((Field::Issue, line));
                    task.issue = Some(issue);
                }),
                "branch" => string(value).map(|branch| {
                    fields.push((Field::Branch, line));
                    task.branch = Some(branch);
                }),
                "agent" => string(value).map(|agent| {
                    fields.push((Field::Agent, line));
                    task.agent = Some(agent);
                }),
                "title" => parsed(value).map(|title| task.title = Some(title)),
                "priority" => string(value)
                    .and_then(|name| {
                        let names = Priority::NAMES.join(", ");
                        let unknown = |_| format!("{name:?} is not one of: {names}");
                        name.parse().map_err(unknown)
                    })
                    .map(|priority| task.priority = priority),
                "after" | "scope" => match value.get_ref() {
                    DeValue::Array(items) => {
                        for item in items {
                            let line = line_of(item);
                            let read = if key == "scope" {
                                parsed(item).map(|pattern| task.scope.push(pattern))
                            } else {
                                needed(item).map(|on| {
                                    fields.push((Field::After(task.after.len()), line));
                                    task.after.push(on);
                                })
                            };
                            if let Err(problem) = read {
                                self.add(line, format!("`{key}`: {problem}"));
                            }
                        }
                        Ok(())
                    }
                    _ => Err("it has to be a list in [ ]".to_owned()),
                },
                _ => {
                    self.add(line, format!("unknown key {key:?}; a task can have {KEYS}"));
                    Ok(())
                }
            };
            if let Err(problem) = read {
                self.add(line, format!("`{key}`: {problem}"));
                if matches!(key, "prompt" | "issue") {
                    // The daemon would say that it is missing. Nothing is created anyway.
                    task.prompt.get_or_insert_with(|| "?".to_owned());
                }
            }
        }
        if task.name.is_some() {
            self.in_named += self.mistakes.len() - before;
        }
        self.tasks.push(task);
        self.lines.push(Lines { start, fields });
    }
}

fn string(value: &Value) -> Result<String, String> {
    match value.get_ref() {
        DeValue::String(text) => Ok(text.to_string()),
        _ => Err("it has to be a text in quotes".to_owned()),
    }
}

fn parsed<T: FromStr<Err: ToString>>(value: &Value) -> Result<T, String> {
    string(value)?
        .parse()
        .map_err(|error: T::Err| error.to_string())
}

fn number(value: &Value) -> Result<u64, String> {
    let number = match value.get_ref() {
        DeValue::Integer(number) => u64::from_str_radix(number.as_str(), number.radix()).ok(),
        _ => None,
    };
    number
        .filter(|&number| number > 0)
        .ok_or_else(|| "it has to be a number from 1, without quotes".to_owned())
}

fn needed(value: &Value) -> Result<Needed, String> {
    if let DeValue::String(name) = value.get_ref() {
        return Ok(Needed::Name(name.to_string()));
    }
    let id = number(value).ok().and_then(TaskId::new);
    id.map(Needed::Task).ok_or_else(|| {
        "it has to be the name of a task in this file, in quotes, or the number of one that \
         exists"
            .to_owned()
    })
}

#[cfg(test)]
mod tests;
