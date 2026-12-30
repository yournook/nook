//! Whether two patterns can match the same file, without looking at any file.
//!
//! A glob is a sequence of the parts of a path, and a part is a sequence of characters. In
//! both, one piece can stand for any number of them. So the same comparison of two sequences
//! works for both levels.

use glob::Pattern;

use super::OPTIONS;

/// Whether one of the globs in `ours` and one of those in `theirs` can match the same path.
pub(super) fn may_overlap(ours: &[Pattern], theirs: &[Pattern]) -> bool {
    let theirs: Vec<_> = theirs.iter().map(parts_of).collect();
    let mut ours = ours.iter().map(parts_of);
    ours.any(|one| theirs.iter().any(|two| can_be_equal(&one, two)))
}

/// A piece of a sequence.
#[derive(Debug)]
enum Piece<T> {
    /// Any number of them, also none: `**` for the parts of a path, and `*` for the
    /// characters of a part.
    Any,
    One(T),
}

/// The characters of one part of a path.
type Name = Vec<Piece<Character>>;

#[derive(Debug)]
enum Character {
    Is(char),
    /// `?`, or a class such as `[ab]`.
    OneOf(Pattern),
}

/// Whether two of them can stand for the same thing.
trait Meets {
    fn meets(&self, other: &Self) -> bool;
}

impl Meets for Character {
    fn meets(&self, other: &Self) -> bool {
        match (self, other) {
            // Not only the letters A to Z, because file systems differ in what is equal.
            (Self::Is(one), Self::Is(two)) => one.to_lowercase().eq(two.to_lowercase()),
            (Self::Is(char), Self::OneOf(class)) | (Self::OneOf(class), Self::Is(char)) => {
                class.matches_with(char.encode_utf8(&mut [0; 4]), OPTIONS)
            }
            // Not compared, so it is not sure.
            (Self::OneOf(_), Self::OneOf(_)) => true,
        }
    }
}

impl Meets for Name {
    fn meets(&self, other: &Self) -> bool {
        can_be_equal(self, other)
    }
}

/// Whether two sequences can stand for the same one. It starts at the end of both: `row[j]`
/// says it for the pieces of `one` that were looked at so far and `two[j..]`.
fn can_be_equal<T: Meets>(one: &[Piece<T>], two: &[Piece<T>]) -> bool {
    let end = two.len();
    let mut row = vec![true; end + 1];
    for (j, piece) in two.iter().enumerate().rev() {
        row[j] = matches!(piece, Piece::Any) && row[j + 1];
    }
    for piece in one.iter().rev() {
        let shorter = row.clone();
        row[end] = matches!(piece, Piece::Any) && shorter[end];
        for (j, other) in two.iter().enumerate().rev() {
            row[j] = match (piece, other) {
                (Piece::One(one), Piece::One(two)) => shorter[j + 1] && one.meets(two),
                // The piece that stands for any number ends here, or takes one more.
                _ => shorter[j] || row[j + 1],
            };
        }
    }
    row[0]
}

/// The parts of the paths that `glob` matches.
fn parts_of(glob: &Pattern) -> Vec<Piece<Name>> {
    let mut names = vec![Name::new()];
    let mut rest = glob.as_str();
    while let Some(char) = rest.chars().next() {
        let length = match char {
            '[' => class_length(rest),
            _ => char.len_utf8(),
        };
        let (text, after) = rest.split_at(length);
        rest = after;
        let piece = match (char, Pattern::new(text)) {
            ('/', _) => {
                names.push(Name::new());
                continue;
            }
            ('*', _) => Piece::Any,
            ('?' | '[', Ok(class)) => Piece::One(Character::OneOf(class)),
            _ => Piece::One(Character::Is(char)),
        };
        names.last_mut().expect("there is one").push(piece);
    }
    let parts = names.into_iter().map(|name| match name.as_slice() {
        // Only a whole part can be `**`.
        [Piece::Any, Piece::Any] => Piece::Any,
        _ => Piece::One(name),
    });
    let mut parts: Vec<_> = parts.collect();
    // `docs/**` matches only what is below `docs`.
    if matches!(parts.last(), Some(Piece::Any)) {
        parts.push(Piece::One(vec![Piece::Any]));
    }
    parts
}

/// The length of the class such as `[ab]` that `text` starts with. A `]` right at its start
/// is one of its characters.
fn class_length(text: &str) -> usize {
    let start = if text.starts_with("[!") { 2 } else { 1 };
    let first = text[start..].chars().next().map_or(0, char::len_utf8);
    let end = text[start + first..].find(']');
    end.map_or(text.len(), |end| start + first + end + 1)
}

#[cfg(test)]
mod tests;
