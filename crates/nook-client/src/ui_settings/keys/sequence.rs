use std::fmt;

use nook_words::say;

use super::{Key, Reader, is_kept_by_macos, parse};

/// With a second key, the first one only waits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sequence {
    pub first: Key,
    pub then: Option<Key>,
}

impl From<Key> for Sequence {
    fn from(first: Key) -> Self {
        Self { first, then: None }
    }
}

/// As the file has it.
impl fmt::Display for Sequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.first.fmt(f)?;
        self.then.map_or(Ok(()), |then| write!(f, " {then}"))
    }
}

impl Sequence {
    pub(super) fn read(text: &str, reader: Reader) -> Result<Self, String> {
        let keys: Vec<_> = text.split_whitespace().collect();
        match keys[..] {
            [first, then] => Ok(Self {
                first: parse(first, reader)?,
                then: Some(parse(then, reader)?),
            }),
            [_, _, ..] => Err(say!(
                "`{text}`: an action has one key, or two one after the other",
                text,
            )),
            _ => parse(text, reader).map(Self::from),
        }
    }

    /// Whether `other` cannot be pressed without this.
    pub(super) fn begins(self, other: Self) -> bool {
        self.first == other.first && (self.then.is_none() || self.then == other.then)
    }

    /// Which no terminal sends.
    pub(in crate::ui_settings) fn has_cmd(&self) -> bool {
        self.first.cmd || self.then.is_some_and(|then| then.cmd)
    }

    pub(super) fn is_kept_by_macos(&self) -> bool {
        is_kept_by_macos(self.first) || self.then.is_some_and(is_kept_by_macos)
    }
}
