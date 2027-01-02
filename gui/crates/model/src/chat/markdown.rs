//! What an agent writes, as blocks that an app can draw one below the other.
//!
//! It is not trusted. Nothing of it is markup for the app, no picture is loaded, and a link is a
//! text with its address, so that everybody sees where it leads.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use unicode_width::UnicodeWidthStr as _;

use crate::clean::{code, lines};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Text {
        look: Look,
        /// How deep it is in lists and quotes.
        depth: usize,
        /// In front of the first line of an item, such as `•` or `2.`.
        marker: Option<String>,
        spans: Vec<Span>,
    },
    /// In letters of the same width, without a break of its lines.
    Code {
        depth: usize,
        text: String,
    },
    Rule,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Body,
    Heading,
    Quote,
}

/// A text that looks the same everywhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub is_strong: bool,
    pub is_emphasized: bool,
    pub is_code: bool,
}

#[must_use]
pub fn blocks(text: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut writer = Writer::default();
    for event in Parser::new_ext(text, options) {
        writer.take(event);
    }
    writer.end_text();
    writer.blocks
}

/// To copy.
#[must_use]
pub fn to_copy(blocks: &[Block]) -> String {
    let parts = blocks.iter().map(|block| match block {
        Block::Text { marker, spans, .. } => {
            let text = spans.iter().map(|span| span.text.as_str());
            let marker = marker.iter().flat_map(|marker| [marker.as_str(), " "]);
            marker.chain(text).collect()
        }
        Block::Code { text, .. } => text.clone(),
        Block::Rule => "---".to_owned(),
    });
    parts.collect::<Vec<_>>().join("\n\n")
}

#[derive(Default)]
struct Writer {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    marker: Option<String>,
    /// For each list around this, the number of its next item.
    lists: Vec<Option<u64>>,
    quotes: usize,
    is_heading: bool,
    strong: usize,
    emphasized: usize,
    /// The addresses of the links and pictures around this, with where their texts begin.
    links: Vec<(String, usize)>,
    code: Option<String>,
    /// The rows of cells, if it is in a table.
    table: Option<Vec<Vec<String>>>,
}

impl Writer {
    fn take(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => match &mut self.code {
                Some(code) => code.push_str(&text),
                None => self.write(&text, false),
            },
            Event::Code(text) => self.write(&text, true),
            // As it is written. The parser gives neither formulas nor notes without their options.
            Event::Html(text)
            | Event::InlineHtml(text)
            | Event::InlineMath(text)
            | Event::DisplayMath(text)
            | Event::FootnoteReference(text) => self.write(&text, false),
            Event::SoftBreak | Event::HardBreak => self.write("\n", false),
            Event::Rule => {
                self.end_text();
                self.blocks.push(Block::Rule);
            }
            Event::TaskListMarker(is_done) => {
                self.marker = Some(if is_done { "☑" } else { "☐" }.to_owned());
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Strong => self.strong += 1,
            Tag::Emphasis => self.emphasized += 1,
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.links.push((dest_url.into_string(), self.length()));
            }
            Tag::TableCell => {}
            Tag::TableHead | Tag::TableRow => {
                if let Some(rows) = &mut self.table {
                    rows.push(Vec::new());
                }
            }
            block => {
                self.end_text();
                match block {
                    Tag::Heading { .. } => self.is_heading = true,
                    Tag::BlockQuote(_) => self.quotes += 1,
                    Tag::CodeBlock(CodeBlockKind::Fenced(_) | CodeBlockKind::Indented) => {
                        self.code = Some(String::new());
                    }
                    Tag::List(first) => self.lists.push(first),
                    Tag::Item => {
                        self.marker = Some(match self.lists.last_mut() {
                            Some(Some(number)) => {
                                *number += 1;
                                format!("{}.", *number - 1)
                            }
                            _ => "•".to_owned(),
                        });
                    }
                    Tag::Table(_) => self.table = Some(Vec::new()),
                    _ => {}
                }
            }
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Strong => self.strong -= 1,
            TagEnd::Emphasis => self.emphasized -= 1,
            TagEnd::Link | TagEnd::Image => self.end_link(),
            TagEnd::TableCell => {
                let cell = self.spans.drain(..).map(|span| span.text).collect();
                if let Some(row) = self.table.as_mut().and_then(|rows| rows.last_mut()) {
                    row.push(cell);
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {}
            TagEnd::Table => {
                let text = aligned(&self.table.take().unwrap_or_default());
                self.put_code(text);
            }
            TagEnd::CodeBlock => {
                let text = self.code.take().unwrap_or_default();
                let lines: Vec<_> = text.trim_end_matches('\n').split('\n').map(code).collect();
                self.put_code(lines.join("\n"));
            }
            block => {
                self.end_text();
                match block {
                    TagEnd::Heading(_) => self.is_heading = false,
                    TagEnd::BlockQuote(_) => self.quotes -= 1,
                    TagEnd::List(_) => drop(self.lists.pop()),
                    TagEnd::Item => self.marker = None,
                    _ => {}
                }
            }
        }
    }

    fn length(&self) -> usize {
        self.spans.iter().map(|span| span.text.len()).sum()
    }

    /// The address goes behind the text, unless it is the text.
    fn end_link(&mut self) {
        let Some((address, from)) = self.links.pop() else {
            return;
        };
        let all: String = self.spans.iter().map(|span| span.text.as_str()).collect();
        let text = &all[from..];
        if text.is_empty() {
            self.write(&address, false);
        } else if !address.is_empty() && lines(&address) != text {
            self.write(&format!(" ({address})"), false);
        }
    }

    fn write(&mut self, text: &str, is_code: bool) {
        let span = Span {
            text: lines(text),
            is_strong: self.strong > 0,
            is_emphasized: self.emphasized > 0,
            is_code,
        };
        let is_like = |last: &&mut Span| {
            (last.is_strong, last.is_emphasized, last.is_code)
                == (span.is_strong, span.is_emphasized, span.is_code)
        };
        match self.spans.last_mut().filter(is_like) {
            Some(last) => last.text.push_str(&span.text),
            None => self.spans.push(span),
        }
    }

    fn depth(&self) -> usize {
        self.lists.len().saturating_sub(1) + self.quotes
    }

    fn end_text(&mut self) {
        if let Some(last) = self.spans.last_mut() {
            last.text.truncate(last.text.trim_end().len());
        }
        if self.length() == 0 {
            self.spans.clear();
            return;
        }
        self.blocks.push(Block::Text {
            look: match (self.is_heading, self.quotes) {
                (true, _) => Look::Heading,
                (false, 0) => Look::Body,
                _ => Look::Quote,
            },
            depth: self.depth(),
            marker: self.marker.take(),
            spans: std::mem::take(&mut self.spans),
        });
    }

    fn put_code(&mut self, text: String) {
        self.blocks.push(Block::Code {
            depth: self.depth(),
            text,
        });
    }
}

/// The first row is the head.
fn aligned(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
    let mut widths = vec![0; columns];
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.width().max(*width);
        }
    }
    let mut shown = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        let cells = row.iter().zip(&widths).map(|(cell, width)| {
            let room = width - cell.width();
            format!("{cell}{}", " ".repeat(room))
        });
        let line = cells.collect::<Vec<_>>().join("  ");
        shown.push(line.trim_end().to_owned());
        if at == 0 {
            let rules = widths.iter().map(|width| "─".repeat(*width));
            shown.push(rules.collect::<Vec<_>>().join("  "));
        }
    }
    shown.join("\n")
}

#[cfg(test)]
mod tests;
