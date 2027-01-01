use std::fmt::{Display, Write as _};

/// A piece of a text with values in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Piece<'a> {
    Words(&'a str),
    Value(&'a str),
}

pub(crate) fn pieces(template: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut rest = template;
    while let Some((words, after)) = rest.split_once('{') {
        let Some((name, after)) = after.split_once('}') else {
            break;
        };
        if !words.is_empty() {
            pieces.push(Piece::Words(words));
        }
        pieces.push(Piece::Value(name));
        rest = after;
    }
    if !rest.is_empty() {
        pieces.push(Piece::Words(rest));
    }
    pieces
}

/// Puts the values in. Braces in a value are only text.
#[must_use]
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut said = String::with_capacity(template.len() + 16);
    for piece in pieces(template) {
        match piece {
            Piece::Words(words) => said.push_str(words),
            Piece::Value(name) => {
                if let Some((_, value)) = values.iter().find(|it| it.0 == name) {
                    let _ = write!(said, "{value}");
                }
            }
        }
    }
    said
}

/// What the values are if `text` was made from the template.
pub(crate) fn read<'a, 'b>(
    template: &[Piece<'a>],
    text: &'b str,
) -> Option<Vec<(&'a str, &'b str)>> {
    let mut values = Vec::new();
    let mut rest = text;
    let mut pieces = template.iter().copied().peekable();
    while let Some(piece) = pieces.next() {
        match piece {
            Piece::Words(words) => rest = rest.strip_prefix(words)?,
            Piece::Value(name) => {
                let end = match pieces.peek() {
                    None => rest.len(),
                    Some(Piece::Words(words)) => rest.find(words)?,
                    // Nobody can say where the first one ends.
                    Some(Piece::Value(_)) => return None,
                };
                values.push((name, &rest[..end]));
                rest = &rest[end..];
            }
        }
    }
    let is_whole = rest.is_empty() && values.iter().all(|(_, value)| !value.is_empty());
    is_whole.then_some(values)
}

#[cfg(test)]
mod tests {
    use super::{pieces, read};

    #[test]
    fn a_text_is_from_a_template_only_if_nothing_is_left_and_no_value_is_empty() {
        let values = |template, text| read(&pieces(template), text);
        assert_eq!(
            values("the gate {why}", "the gate x"),
            Some(vec![("why", "x")])
        );
        assert_eq!(values("the gate {why}", "the gate "), None);
        assert_eq!(
            values("run {id} ended", "run 3 ended"),
            Some(vec![("id", "3")])
        );
        assert_eq!(values("run {id} ended", "run 3 ended early"), None);
    }
}
