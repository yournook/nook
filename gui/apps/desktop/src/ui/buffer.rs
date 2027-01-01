//! The text of a field and what is selected in it, without anything that draws.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

const MAX_UNDO: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Character,
    Word,
    /// A line of the text, not a row on the screen.
    Line,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toward {
    Start,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    text: String,
    anchor: usize,
    head: usize,
}

/// Offsets are in bytes of UTF-8 and always lie between characters.
#[derive(Debug, Default)]
pub struct Buffer {
    text: String,
    anchor: usize,
    head: usize,
    /// What an input method is still composing.
    marked: Option<Range<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    typing: bool,
}

impl Buffer {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            anchor: text.len(),
            head: text.len(),
            text,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    #[must_use]
    pub fn head(&self) -> usize {
        self.head
    }

    #[must_use]
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    #[must_use]
    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    #[must_use]
    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    #[must_use]
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    pub fn select(&mut self, anchor: usize, head: usize) {
        self.anchor = self.clamp(anchor);
        self.head = self.clamp(head);
        self.typing = false;
    }

    pub fn move_to(&mut self, offset: usize, extend: bool) {
        let anchor = if extend { self.anchor } else { offset };
        self.select(anchor, offset);
    }

    pub fn step(&mut self, toward: Toward, step: Step, extend: bool) {
        let selection = self.selection();
        let collapse = !extend && !selection.is_empty() && step == Step::Character;
        let target = match (collapse, toward) {
            (true, Toward::Start) => selection.start,
            (true, Toward::End) => selection.end,
            (false, _) => self.find(self.head, toward, step),
        };
        self.move_to(target, extend);
    }

    /// Deletes what is selected, or from the cursor as far as `step` goes.
    pub fn delete(&mut self, toward: Toward, step: Step) -> bool {
        let mut range = self.selection();
        if range.is_empty() {
            let mut target = self.find(self.head, toward, step);
            if target == self.head {
                target = self.find(self.head, toward, Step::Character);
            }
            range = self.head.min(target)..self.head.max(target);
        }
        if range.is_empty() {
            return false;
        }
        self.remember(false);
        self.splice(range, "");
        true
    }

    /// Puts `text` in the place of `range`, of what is being composed, or of the selection.
    pub fn insert(&mut self, range: Option<Range<usize>>, text: &str) {
        let composed = self.marked.is_some();
        let range = self.target(range);
        if !composed {
            self.remember(range.is_empty() && text.chars().all(char::is_alphanumeric));
        }
        self.marked = None;
        self.splice(range, text);
    }

    /// Like `insert`, for a text that an input method has not finished. `selection` is relative to it.
    pub fn compose(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
    ) {
        if self.marked.is_none() {
            self.remember(false);
        }
        let range = self.target(range);
        let start = range.start;
        self.splice(range, text);
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        if let Some(selection) = selection {
            self.anchor = self.clamp(start + selection.start.min(text.len()));
            self.head = self.clamp(start + selection.end.min(text.len()));
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(before) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(before);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(after) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(after);
        true
    }

    #[must_use]
    pub fn word_at(&self, offset: usize) -> Range<usize> {
        word_at(&self.text, offset)
    }

    #[must_use]
    pub fn line_at(&self, offset: usize) -> Range<usize> {
        self.find(offset, Toward::Start, Step::Line)..self.find(offset, Toward::End, Step::Line)
    }

    #[must_use]
    pub fn to_utf16(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)].encode_utf16().count()
    }

    #[must_use]
    pub fn from_utf16(&self, offset: usize) -> usize {
        from_utf16(&self.text, offset)
    }

    fn target(&self, range: Option<Range<usize>>) -> Range<usize> {
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let start = self.clamp(range.start);
        start..self.clamp(range.end).max(start)
    }

    fn splice(&mut self, range: Range<usize>, text: &str) {
        let end = range.start + text.len();
        self.text.replace_range(range, text);
        self.anchor = end;
        self.head = end;
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            anchor: self.anchor,
            head: self.head,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.anchor = snapshot.anchor;
        self.head = snapshot.head;
        self.marked = None;
        self.typing = false;
    }

    /// One word that is typed is one step to undo.
    fn remember(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push(self.snapshot());
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
            }
        }
        self.typing = typing;
        self.redo.clear();
    }

    fn clamp(&self, offset: usize) -> usize {
        self.text.floor_char_boundary(offset)
    }

    fn find(&self, from: usize, toward: Toward, step: Step) -> usize {
        let text = &self.text;
        match (step, toward) {
            (Step::Character, Toward::Start) => text[..from]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(at, _)| at),
            (Step::Character, Toward::End) => text[from..]
                .graphemes(true)
                .next()
                .map_or(from, |next| from + next.len()),
            (Step::Word, Toward::Start) => text[..from]
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(at, _)| at),
            (Step::Word, Toward::End) => text[from..]
                .unicode_word_indices()
                .next()
                .map_or(text.len(), |(at, word)| from + at + word.len()),
            (Step::Line, Toward::Start) => text[..from].rfind('\n').map_or(0, |at| at + 1),
            (Step::Line, Toward::End) => text[from..].find('\n').map_or(text.len(), |at| from + at),
            (Step::Text, Toward::Start) => 0,
            (Step::Text, Toward::End) => text.len(),
        }
    }
}

/// What a double click at `offset` selects.
#[must_use]
pub fn word_at(text: &str, offset: usize) -> Range<usize> {
    let mut last = 0..0;
    for (at, part) in text.split_word_bound_indices() {
        last = at..at + part.len();
        if offset < last.end {
            break;
        }
    }
    last
}

#[must_use]
pub fn from_utf16(text: &str, offset: usize) -> usize {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        if units >= offset {
            return at;
        }
        units += character.len_utf16();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composing_replaces_only_what_is_composed() {
        let mut buffer = Buffer::new("直す");
        buffer.move_to(0, false);
        buffer.compose(None, "に", Some(3..3));
        buffer.compose(None, "にほん", Some(9..9));
        assert_eq!((buffer.text(), buffer.marked()), ("にほん直す", Some(0..9)));
        buffer.insert(None, "日本");
        assert_eq!((buffer.text(), buffer.marked()), ("日本直す", None));
        assert_eq!(buffer.head(), "日本".len());
    }

    #[test]
    fn one_composition_is_one_step_to_undo() {
        let mut buffer = Buffer::new("a");
        buffer.compose(None, "か", None);
        buffer.compose(None, "かん", None);
        buffer.insert(None, "漢");
        assert_eq!(buffer.text(), "a漢");
        assert!(buffer.undo());
        assert_eq!(buffer.text(), "a");
        assert!(buffer.redo());
        assert_eq!(buffer.text(), "a漢");
    }

    #[test]
    fn a_composition_that_is_given_up_leaves_nothing() {
        let mut buffer = Buffer::new("a");
        buffer.compose(None, "か", Some(3..3));
        buffer.compose(None, "", Some(0..0));
        assert_eq!((buffer.text(), buffer.marked()), ("a", None));
    }

    #[test]
    fn a_character_of_several_code_points_is_one_step() {
        let mut buffer = Buffer::new("a👩‍👩‍👧が");
        buffer.step(Toward::Start, Step::Character, false);
        buffer.step(Toward::Start, Step::Character, false);
        assert_eq!(buffer.head(), 1);
        assert!(buffer.delete(Toward::End, Step::Character));
        assert_eq!(buffer.text(), "aが");
    }

    #[test]
    fn offsets_of_the_system_are_utf16_and_may_be_wrong() {
        let buffer = Buffer::new("e🙂漢");
        assert_eq!(buffer.to_utf16(5), 3);
        assert_eq!(buffer.from_utf16(3), 5);
        assert_eq!(buffer.from_utf16(2), 5);
        assert_eq!(buffer.from_utf16(99), 8);
    }

    #[test]
    fn lines_and_words_are_found_from_the_cursor() {
        let mut buffer = Buffer::new("one two\nthree");
        buffer.step(Toward::Start, Step::Line, false);
        assert_eq!(buffer.head(), 8);
        buffer.move_to(4, false);
        buffer.step(Toward::End, Step::Word, true);
        assert_eq!(buffer.selected(), "two");
        assert!(buffer.delete(Toward::Start, Step::Word));
        assert_eq!(buffer.text(), "one \nthree");
        assert_eq!(word_at("one two", 5), 4..7);
    }

    #[test]
    fn deleting_to_the_start_of_an_empty_line_joins_it() {
        let mut buffer = Buffer::new("one\n");
        assert!(buffer.delete(Toward::Start, Step::Line));
        assert_eq!(buffer.text(), "one");
    }
}
