//! Finds the command of Git behind its options and aliases.

use std::collections::BTreeMap;

use crate::{Part, Word, take_apart};

/// The options in front of the command that take the next word as their value.
const VALUES: &[&str] = &[
    "-C",
    "-c",
    "--attr-source",
    "--config-env",
    "--git-dir",
    "--namespace",
    "--super-prefix",
    "--work-tree",
];

/// A call of Git.
pub struct Command<'a> {
    program: &'a Word,
    /// The options in front of the command, with their values.
    options: &'a [Word],
    /// The command and its arguments.
    rest: &'a [Word],
}

impl<'a> Command<'a> {
    /// `None` if the words call another program.
    pub fn read(words: &'a [Word]) -> Option<Self> {
        let (program, words) = words.split_first()?;
        if program.text().rsplit('/').next() != Some("git") {
            return None;
        }
        let mut end = 0;
        while let Some(option) = words.get(end).filter(|word| word.text().starts_with('-')) {
            end += if VALUES.contains(&option.text()) {
                2
            } else {
                1
            };
        }
        let (options, rest) = words.split_at(end.min(words.len()));
        Some(Self {
            program,
            options,
            rest,
        })
    }

    /// The command and its arguments, or `None` if there are only options.
    pub fn command(&self) -> Option<(&'a Word, &'a [Word])> {
        self.rest.split_first()
    }

    /// Whether an option names the directory or the repository.
    pub fn names_place(&self) -> bool {
        let mut options = self.options.iter().map(Word::text);
        options.any(|option| option == "-C" || option.starts_with("--git-dir"))
    }

    pub fn without_options(self) -> Vec<Word> {
        let mut words = vec![self.program.clone()];
        words.extend_from_slice(self.rest);
        words
    }

    /// What an alias stands for, or what `git submodule foreach` runs. `None` if the
    /// command is neither.
    pub fn runs(&self, aliases: &BTreeMap<String, String>) -> Option<Vec<Part>> {
        let (Word::Known(name), arguments) = self.rest.split_first()? else {
            return None;
        };
        if name == "submodule" {
            let foreach = arguments.iter().position(|word| word.text() == "foreach")?;
            let script = arguments[foreach + 1..]
                .iter()
                .map(Word::text)
                .skip_while(|word| word.starts_with('-'));
            return Some(take_apart(&script.collect::<Vec<_>>().join(" ")));
        }
        let alias = self.option_alias(name).or_else(|| {
            let mut aliases = aliases.iter();
            let (_, alias) = aliases.find(|(other, _)| other.eq_ignore_ascii_case(name))?;
            Some(alias)
        })?;
        // The arguments go to the end of an alias, also of one that is a script.
        let script = alias.trim_start().strip_prefix('!');
        let mut parts = match script {
            Some(script) => take_apart(script),
            None => take_apart(&format!("git {alias}")),
        };
        if let Some(Part::Command(words)) = parts.last_mut() {
            words.extend_from_slice(arguments);
            if script.is_none() {
                // They can have a further alias.
                words.splice(1..1, self.options.iter().cloned());
            }
        }
        Some(parts)
    }

    /// The alias that an option sets, as in `git -c alias.p=push p`.
    fn option_alias(&self, name: &str) -> Option<&str> {
        self.options.windows(2).rev().find_map(|pair| {
            let (key, value) = pair[1].text().split_once('=')?;
            let alias = key.strip_prefix("alias.")?;
            (pair[0].text() == "-c" && alias.eq_ignore_ascii_case(name)).then_some(value)
        })
    }
}
