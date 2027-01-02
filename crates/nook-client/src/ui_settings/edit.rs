//! Changes one value in a text of TOML, and leaves every other byte as it is: the comments, the
//! order, and the ends of the lines. `toml_edit` would write the file anew.
//!
//! A value can stand in many forms, so each place where it could go is tried, and only one counts
//! after which the text says exactly what it should.

use std::ops::Range;

use toml::de::{DeTable, DeValue};
use toml::{Spanned, Table, Value};

/// The tables, and the key in the last one.
pub(super) type Path<'a> = [&'a str];

/// The `value` is as the text has it, and `None` takes the line away. It returns `None` if the text
/// is no TOML, or has the table in a form into which nothing fits.
pub(super) fn with(text: &str, path: &Path<'_>, value: Option<&str>) -> Option<String> {
    let wanted = wanted(text, path, value)?;
    let root = DeTable::parse(text).ok()?;
    let places = match value {
        Some(value) => places_for(text, root.get_ref(), path, value),
        None => without(text, root.get_ref(), path),
    };
    let is_right = |text: &String| text.parse().ok().map(pruned).as_ref() == Some(&wanted);
    let text = places.into_iter().find(is_right)?;
    Some(match value {
        Some(_) => text,
        None => without_empty(text, &path[..path.len() - 1]),
    })
}

pub(super) fn has(text: &str, path: &Path<'_>) -> bool {
    DeTable::parse(text).is_ok_and(|root| find(root.get_ref(), path).is_some())
}

fn wanted(text: &str, path: &Path<'_>, value: Option<&str>) -> Option<Table> {
    let mut root: Table = text.parse().ok()?;
    let (key, tables) = path.split_last()?;
    let mut table = &mut root;
    for &name in tables {
        let inner = table.entry(name).or_insert(Value::Table(Table::new()));
        table = inner.as_table_mut()?;
    }
    match value {
        Some(value) => table.insert(key.to_string(), only_value(value)?),
        None => table.remove(*key),
    };
    Some(pruned(root))
}

fn only_value(written: &str) -> Option<Value> {
    format!("it = {written}")
        .parse::<Table>()
        .ok()?
        .remove("it")
}

/// An empty table says nothing.
fn pruned(table: Table) -> Table {
    let entries = table.into_iter().filter_map(|(name, value)| match value {
        Value::Table(inner) => {
            let inner = pruned(inner);
            (!inner.is_empty()).then_some((name, Value::Table(inner)))
        }
        value => Some((name, value)),
    });
    entries.collect()
}

/// Where its name is, and its value.
fn find<'a, 'i>(
    root: &'a DeTable<'i>,
    path: &Path<'_>,
) -> Option<(Range<usize>, &'a Spanned<DeValue<'i>>)> {
    let (key, tables) = path.split_last()?;
    let mut table = root;
    for &name in tables {
        table = table.get(name)?.get_ref().as_table()?;
    }
    let (name, value) = table.get_key_value(*key)?;
    Some((name.span(), value))
}

fn places_for(text: &str, root: &DeTable<'_>, path: &Path<'_>, value: &str) -> Vec<String> {
    if let Some((_, old)) = find(root, path) {
        return vec![replaced(text, old.span(), value)];
    }
    let Some((key, tables)) = path.split_last() else {
        return Vec::new();
    };
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line = format!("{key} = {value}");
    let mut places = Vec::new();
    if let Some((_, table)) = find(root, tables) {
        let entries = table.get_ref().as_table().into_iter().flatten();
        let values = entries.filter(|(_, value)| !value.get_ref().is_table());
        if let Some((name, last)) = values.max_by_key(|(name, _)| name.span().start) {
            let (name, last) = (name.span().start, last.span().end);
            // Its tables can stand before the name, and so does what moves it in.
            let before = &text[line_start(text, name)..name];
            places.push(after_line(text, last, &format!("{before}{line}"), end));
            places.push(replaced(text, last..last, &format!(", {line}")));
        }
        places.push(after_line(text, table.span().end, &line, end));
    }
    let header = format!("[{}]{end}{line}", tables.join("."));
    let gap = if text.trim().is_empty() { "" } else { end };
    places.push(after_line(text, text.len(), &format!("{gap}{header}"), end));
    places
}

fn without(text: &str, root: &DeTable<'_>, path: &Path<'_>) -> Vec<String> {
    let Some((name, value)) = find(root, path) else {
        return vec![text.to_owned()];
    };
    let (start, end) = (name.start, value.span().end);
    let (before, after) = (text[..start].trim_end(), text[end..].trim_start());
    let mut places = vec![replaced(
        text,
        line_start(text, start)..line_end(text, end),
        "",
    )];
    if let Some(after) = after.strip_prefix(',') {
        places.push(format!("{}{}", &text[..start], after.trim_start()));
    }
    if let Some(before) = before.strip_suffix(',') {
        places.push(format!("{before}{}", &text[end..]));
    }
    places.push(replaced(text, start..end, ""));
    places
}

/// Without the header of `table`, if nothing stands below it.
fn without_empty(text: String, table: &Path<'_>) -> String {
    let header = DeTable::parse(&text).ok().and_then(|root| {
        let (_, value) = find(root.get_ref(), table)?;
        let is_empty = value.get_ref().as_table()?.is_empty();
        (is_empty && text[value.span()].starts_with('[')).then(|| value.span())
    });
    let Some(header) = header else {
        return text;
    };
    let (start, end) = (line_start(&text, header.start), line_end(&text, header.end));
    let (before, after) = (&text[..start], &text[end..]);
    let next = after.trim_start();
    let above = before.lines().next_back().unwrap_or_default().trim();
    // A comment there may be about this table.
    let has_words = above.starts_with('#') || text[header.end..end].contains('#');
    if has_words || !(next.is_empty() || next.starts_with('[')) {
        return text;
    }
    if next.is_empty() && above.is_empty() {
        // The empty line before the header was for it.
        let before = before.strip_suffix('\n').unwrap_or(before);
        return before.strip_suffix('\r').unwrap_or(before).to_owned();
    }
    format!("{before}{next}")
}

fn replaced(text: &str, place: Range<usize>, new: &str) -> String {
    format!("{}{new}{}", &text[..place.start], &text[place.end..])
}

/// Below the line in which `at` is.
fn after_line(text: &str, at: usize, line: &str, end: &str) -> String {
    let (before, after) = text.split_at(line_end(text, at));
    let gap = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        end
    };
    format!("{before}{gap}{line}{end}{after}")
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |it| it + 1)
}

/// With its end.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |it| at + it + 1)
}

#[cfg(test)]
mod tests;
