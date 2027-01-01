//! Which words of a line changed. A removed line goes with the added one that is most like it.

use std::ops::Range;

use super::Line;

/// Up to so many pairs of a block are compared. In a larger one, the lines go together in order.
const MOST_PAIRS: usize = 400;

/// What is left of two lines after their common beginning and end is compared word by word up to so
/// many pairs of words, so that a long patch stays fast.
const MOST_WORDS: usize = 2_500;

/// In percent. With less in common, marks say nothing.
const LEAST_IN_COMMON: usize = 35;

pub(super) fn mark(removed: &mut [Line], added: &mut [Line]) {
    let mut first_free = 0;
    let has_few = removed.len() * added.len() <= MOST_PAIRS;
    for (at, removed) in removed.iter_mut().enumerate() {
        let old = &removed.text;
        let chosen = if has_few {
            let free = added.iter().enumerate().skip(first_free);
            let likeness = free.map(|(at, line)| (ends_in_common(old, &line.text), at));
            // The first one of those that are equally like it.
            let best = likeness.max_by_key(|&(likeness, at)| (likeness, std::cmp::Reverse(at)));
            best.filter(|&(likeness, _)| likeness > 0).map(|(_, at)| at)
        } else {
            (at < added.len()).then_some(at)
        };
        let Some(chosen) = chosen else { continue };
        if let Some([before, after]) = changed(old, &added[chosen].text) {
            removed.marks = before;
            added[chosen].marks = after;
            first_free = chosen + 1;
        }
    }
}

/// In percent of the longer line, without the space at the beginning.
fn ends_in_common(old: &str, new: &str) -> usize {
    let (old, new) = (old.trim_start().as_bytes(), new.trim_start().as_bytes());
    let longer = old.len().max(new.len());
    let same = |(a, b): &(&u8, &u8)| a == b;
    let start = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = { old.iter().rev() }.zip(new.iter().rev());
    (start + end.take_while(same).count()) * 100 / longer.max(1)
}

/// A name or a number, or else one character. Languages without spaces are compared character by
/// character.
fn words(text: &str) -> Vec<&str> {
    let is_in_word = |it: char| (it.is_alphanumeric() || it == '_') && it < '\u{2e80}';
    let mut words = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let end = if is_in_word(first) {
            rest.find(|it| !is_in_word(it)).unwrap_or(rest.len())
        } else {
            first.len_utf8()
        };
        let (word, after) = rest.split_at(end);
        words.push(word);
        rest = after;
    }
    words
}

/// The bytes that changed in each. `None` if the lines have too little in common.
fn changed(old: &str, new: &str) -> Option<[Vec<Range<usize>>; 2]> {
    let (old_words, new_words) = (words(old), words(new));
    let same = |(a, b): &(&&str, &&str)| a == b;
    let start = old_words.iter().zip(&new_words).take_while(same).count();
    let (old_rest, new_rest) = (&old_words[start..], &new_words[start..]);
    let ends = old_rest.iter().rev().zip(new_rest.iter().rev());
    let end = ends.take_while(same).count();
    let old_middle = &old_rest[..old_rest.len() - end];
    let new_middle = &new_rest[..new_rest.len() - end];
    let (mut old_keeps, mut new_keeps) = common(old_middle, new_middle);

    let whole = |keeps: &mut Vec<bool>| {
        let middle = std::mem::take(keeps);
        keeps.extend(std::iter::repeat_n(true, start));
        keeps.extend(middle);
        keeps.extend(std::iter::repeat_n(true, end));
    };
    whole(&mut old_keeps);
    whole(&mut new_keeps);
    // Spaces alone are nothing in common.
    let size = |word: &&str| word.trim().len();
    let kept = old_words
        .iter()
        .zip(&old_keeps)
        .filter(|(_, keeps)| **keeps);
    let kept: usize = kept.map(|(word, _)| size(word)).sum();
    let all: usize = old_words.iter().chain(&new_words).map(size).sum();
    let is_alike = kept * 200 >= all * LEAST_IN_COMMON;
    is_alike.then(|| [marks(&old_words, &old_keeps), marks(&new_words, &new_keeps)])
}

/// Whether each word is in the longest sequence that both have.
fn common(old: &[&str], new: &[&str]) -> (Vec<bool>, Vec<bool>) {
    let (mut old_keeps, mut new_keeps) = (vec![false; old.len()], vec![false; new.len()]);
    if old.len() * new.len() > MOST_WORDS {
        return (old_keeps, new_keeps);
    }
    let width = new.len() + 1;
    // The length of that of everything from each pair on.
    let mut lengths = vec![0_u16; (old.len() + 1) * width];
    for (i, old_word) in old.iter().enumerate().rev() {
        for (j, new_word) in new.iter().enumerate().rev() {
            lengths[i * width + j] = if old_word == new_word {
                lengths[(i + 1) * width + j + 1] + 1
            } else {
                lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            (old_keeps[i], new_keeps[j]) = (true, true);
            (i, j) = (i + 1, j + 1);
        } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    (old_keeps, new_keeps)
}

fn marks(words: &[&str], keeps: &[bool]) -> Vec<Range<usize>> {
    let mut marks: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    for (word, keeps) in words.iter().zip(keeps) {
        let end = at + word.len();
        if !keeps {
            match marks.last_mut() {
                Some(last) if last.end == at => last.end = end,
                _ => marks.push(at..end),
            }
        }
        at = end;
    }
    marks
}
