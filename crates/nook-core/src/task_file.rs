//! A TOML file that describes several tasks, which `nook run --file` creates.
//!
//! This module has no I/O. It turns the text into the [`PlannedTask`]s of
//! [`Request::RunAll`](crate::protocol::Request::RunAll) and knows the line of everything in
//! them, so that a [`Mistake`] that the daemon finds can be shown with its line.
//! `docs/task-files.md` describes the format.

use std::str::FromStr;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::queue::Priority;
use crate::scheduler::{Field, Mistake, Needed, PlannedTask};
use crate::task::TaskId;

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
mod tests {
    use super::TaskFile;
    use crate::queue::Priority;
    use crate::scheduler::{Field, Mistake, Needed, PlannedTask};
    use crate::task::TaskId;

    /// The line and the message of each mistake.
    fn mistakes(file: &TaskFile, found: Vec<Mistake>) -> Vec<String> {
        let mistakes = file.mistakes(found).into_iter();
        mistakes
            .map(|mistake| format!("{}: {}", mistake.line, mistake.message))
            .collect()
    }

    #[test]
    fn an_entry_can_have_everything_that_a_task_can_be_created_with() {
        let file = TaskFile::parse(
            r#"
            [[task]]
            prompt = "Add the table"

            [[task]]
            name = "api"
            prompt = """
            Use the table
            """
            issue = 1_061
            after = ["table", 5]
            priority = "urgent"
            agent = "plain"
            scope = ["src/**", "*.md"]
            branch = "feature/x"
            title = "Use it"
            "#,
        );

        assert_eq!(mistakes(&file, Vec::new()), [""; 0]);
        assert!(file.is_valid());
        let first = PlannedTask {
            prompt: Some("Add the table".to_owned()),
            ..PlannedTask::default()
        };
        let second = PlannedTask {
            name: Some("api".to_owned()),
            prompt: Some("            Use the table\n            ".to_owned()),
            issue: Some(1061),
            read: None,
            after: vec![
                Needed::Name("table".to_owned()),
                Needed::Task(TaskId::new(5).unwrap()),
            ],
            branch: Some("feature/x".to_owned()),
            agent: Some("plain".to_owned()),
            scope: ["src/**", "*.md"].map(|text| text.parse().unwrap()).into(),
            title: Some("Use it".parse().unwrap()),
            priority: Priority::Urgent,
        };
        assert_eq!(file.tasks, [first, second]);
    }

    #[test]
    fn every_mistake_has_its_line_also_those_that_the_daemon_finds() {
        let file = TaskFile::parse(
            r#"color = "red"
[[task]]
name = "a"
prompt = 5
promt = "x"
after = [
  "b",
  0,
  "c",
]

[[task]]
issue = "61"
priority = "high"
scope = ["/src", 1]
title = " "
branch = "x"
agent = true
after = "a"
[[task]]
prompt = "x"
issue = 0
"#,
        );
        assert!(!file.is_valid());
        let found = |task, field| Mistake {
            task,
            field,
            message: format!("found {field:?}"),
        };
        let found = vec![
            found(1, Field::Branch),
            found(1, Field::Name),
            found(0, Field::After(1)),
        ];
        let expected = "\
1: unknown key \"color\"; each task is a [[task]]
4: `prompt`: it has to be a text in quotes
5: unknown key \"promt\"; a task can have name, prompt, issue, after, priority, agent, scope, branch, title
8: `after`: it has to be the name of a task in this file, in quotes, or the number of one that exists
9: found After(1)
12: found Name
13: `issue`: it has to be a number from 1, without quotes
14: `priority`: \"high\" is not one of: low, normal, urgent
15: `scope`: PATTERN
15: `scope`: it has to be a text in quotes
16: `title`: invalid task title \"\": it is blank
17: found Branch
18: `agent`: it has to be a text in quotes
19: `after`: it has to be a list in [ ]
22: `issue`: it has to be a number from 1, without quotes
";
        let pattern = "/src".parse::<crate::pattern::PathPattern>().unwrap_err();
        let expected = expected.replace("PATTERN", &pattern.to_string());
        assert_eq!(mistakes(&file, found), expected.lines().collect::<Vec<_>>());
        // The daemon does not say again that they have no prompt.
        assert!(file.tasks.iter().all(|task| task.prompt.is_some()));
    }

    #[test]
    fn only_a_mistake_outside_of_an_entry_with_a_name_hides_which_task_it_is_about() {
        let named = "[[task]]\nname = \"a\"\nprompt = 5\npriority = 5\n";
        for (text, is_unclear) in [
            ("[[task]]\nprompt = \"a\"\n".to_owned(), false),
            (named.to_owned(), false),
            (named.repeat(2), false),
            (format!("color = 5\n{named}"), true),
            (format!("{named}[[task]]\nprompt = 5\n"), true),
            ("[[task]]\nname = 5\nprompt = \"a\"\n".to_owned(), true),
            ("task = [5]\n".to_owned(), true),
        ] {
            assert_eq!(TaskFile::parse(&text).is_unclear(), is_unclear, "{text}");
        }
    }

    #[test]
    fn a_file_that_is_not_toml_or_not_a_list_of_tasks_has_no_tasks() {
        let lines = |text: &str| -> Vec<usize> {
            let file = TaskFile::parse(text);
            assert_eq!(file.tasks, [], "{text}");
            let mistakes = file.mistakes(Vec::new()).into_iter();
            mistakes.map(|mistake| mistake.line).collect()
        };
        assert_eq!(
            lines("[[task]]\nname = \nprompt = \"a\"\nbranch = @\n"),
            [2, 4]
        );
        assert_eq!(lines("\n[task]\nprompt = \"a\"\n"), [2]);
        assert_eq!(lines("task = [\n1]\n"), [2]);
        assert_eq!(lines("# nothing\n"), [0; 0]);
    }
}
