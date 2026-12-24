//! Reads the syntax of the shell and finds the simple commands in it.
//!
//! It does not check the grammar. It goes through the text once and follows where a
//! command can start. So it also finds the commands in a line that is not complete.

use std::mem::{replace, take};
use std::str::Chars;

use crate::programs::{self, Reader};
use crate::{Part, Reason, Word, is_assignment};

/// Adds everything that the script runs.
pub fn read(script: &str, levels: usize, parts: &mut Vec<Part>) {
    let mut scanner = Scanner::new(script, levels);
    scanner.list(Vec::new());
    parts.append(&mut scanner.into_parts());
}

struct Scanner<'a> {
    text: &'a str,
    /// What is not read yet.
    rest: Chars<'a>,
    /// How many levels deeper it can go.
    levels: usize,
    /// The here-documents that start after the next line break.
    documents: Vec<Document<'a>>,
    /// Whether the parts already say that not all of the text is understood.
    is_broken: bool,
    parts: Vec<Part>,
}

struct Document<'a> {
    /// How much of the text was left where it is named, which is another number for each.
    id: usize,
    end: Token<'a>,
    /// The tabs at the start of its lines do not count.
    has_tabs: bool,
    /// What reads it as a script.
    reader: Option<Reader>,
}

/// A word, and how it is written.
struct Token<'a> {
    written: &'a str,
    word: Word,
}

/// What was read of a word.
#[derive(Default)]
struct Piece {
    text: String,
    /// What is not in quotes.
    bare: String,
    in_quotes: bool,
    is_unknown: bool,
}

/// A list of commands while it is read.
struct List<'a> {
    /// The words of the current command.
    words: Vec<Token<'a>>,
    /// The here-document that is the standard input of the current command.
    input: Option<usize>,
    /// Whether a number is in front of the next redirection, as in `3<<EOF`.
    has_number: bool,
    open: Vec<Block>,
}

/// Something with an end of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Substitution,
    Subshell,
    Group,
    If,
    Loop,
    Case,
}

/// What a word means where a command can start.
#[derive(Clone, Copy)]
enum Keyword {
    /// A command follows.
    Skip,
    Open(Block),
    Close(Block),
    For,
    Case,
    Function,
    Test,
    Time,
}

const KEYWORDS: &[(&str, Keyword)] = &[
    ("!", Keyword::Skip),
    ("then", Keyword::Skip),
    ("elif", Keyword::Skip),
    ("else", Keyword::Skip),
    ("do", Keyword::Skip),
    ("coproc", Keyword::Skip),
    ("{", Keyword::Open(Block::Group)),
    ("}", Keyword::Close(Block::Group)),
    ("if", Keyword::Open(Block::If)),
    ("fi", Keyword::Close(Block::If)),
    ("while", Keyword::Open(Block::Loop)),
    ("until", Keyword::Open(Block::Loop)),
    ("done", Keyword::Close(Block::Loop)),
    ("esac", Keyword::Close(Block::Case)),
    ("for", Keyword::For),
    ("select", Keyword::For),
    ("case", Keyword::Case),
    ("function", Keyword::Function),
    ("[[", Keyword::Test),
    ("time", Keyword::Time),
];

/// What the name of a file or the end of a here-document follows. One that starts with
/// another comes first, here and below.
const REDIRECTIONS: &[&str] = &[
    "&>>", "&>", "<<<", "<<-", "<<", "<>", "<&", ">>", ">&", ">|", "<", ">",
];

/// What ends a command.
const OPERATORS: &[&str] = &["&&", "||", ";;&", ";;", ";&", ";", "|&", "|", "&", "\n"];

/// What ends a word.
const BETWEEN_WORDS: &str = " \t\n;&|<>()";

impl<'a> Scanner<'a> {
    fn new(text: &'a str, levels: usize) -> Self {
        Self {
            text,
            rest: text.chars(),
            levels,
            documents: Vec::new(),
            is_broken: false,
            parts: Vec::new(),
        }
    }

    /// The parts of the text, all of which was read.
    fn into_parts(mut self) -> Vec<Part> {
        // Those that are named in the last line are empty.
        self.read_documents();
        self.parts
    }

    /// Reads the text if it is next.
    fn eat(&mut self, expected: &str) -> bool {
        let rest = self.rest.as_str().strip_prefix(expected);
        self.rest = rest.map_or(self.rest.clone(), str::chars);
        rest.is_some()
    }

    /// Reads the first of the texts that is next.
    fn eat_one(&mut self, of: &[&'static str]) -> Option<&'static str> {
        of.iter().copied().find(|expected| self.eat(expected))
    }

    /// Says once why not all of the text is understood.
    fn not_understood(&mut self, reason: Reason) {
        if !replace(&mut self.is_broken, true) {
            self.parts.push(Part::Unknown {
                reason,
                text: self.text.to_owned(),
            });
        }
    }

    /// Reads something one level deeper, or gives up on the rest of the text if that is
    /// too deep.
    fn deeper(&mut self, read: impl FnOnce(&mut Self)) {
        if let Some(levels) = self.levels.checked_sub(1) {
            let before = replace(&mut self.levels, levels);
            read(self);
            self.levels = before;
        } else {
            self.rest = "".chars();
            self.not_understood(Reason::TooDeep);
        }
    }

    /// Skips what can be between words, and also line breaks if `lines` is set.
    fn skip(&mut self, lines: bool) {
        loop {
            let mut rest = self.rest.as_str().trim_start_matches([' ', '\t']);
            if rest.starts_with('#') {
                rest = rest.trim_start_matches(|char| char != '\n');
            }
            self.rest = rest.chars();
            if lines && self.eat("\n") {
                self.read_documents();
            } else if !self.eat("\\\n") {
                return;
            }
        }
    }

    /// Reads commands up to the end of the text, or up to the end of a substitution if that
    /// is what is open.
    fn list(&mut self, open: Vec<Block>) {
        let mut list = List {
            words: Vec::new(),
            input: None,
            has_number: false,
            open,
        };
        self.deeper(|scanner| scanner.commands(&mut list));
    }

    fn commands(&mut self, list: &mut List<'a>) {
        loop {
            self.skip(false);
            if let Some(token) = self.word() {
                self.take_word(token, list);
            } else if let Some(redirection) = self.eat_one(REDIRECTIONS) {
                self.redirect(redirection, list);
            } else if let Some(operator) = self.eat_one(OPERATORS) {
                self.finish(list);
                match operator {
                    "\n" => self.read_documents(),
                    ";;" | ";&" | ";;&" => self.patterns(list),
                    _ => {}
                }
            } else if self.eat("(") {
                self.parenthesis(list);
            } else if self.eat(")") {
                self.finish(list);
                match list.open.pop() {
                    Some(Block::Subshell) => {}
                    Some(Block::Substitution) => return,
                    other => {
                        list.open.extend(other);
                        self.not_understood(Reason::Syntax);
                    }
                }
            } else {
                self.finish(list);
                if !list.open.is_empty() {
                    self.not_understood(Reason::Syntax);
                }
                return;
            }
        }
    }

    /// Ends the current command, and adds what it runs.
    fn finish(&mut self, list: &mut List) {
        let words: Vec<Word> = take(&mut list.words)
            .into_iter()
            .skip_while(|token| is_assignment(token.written))
            .map(|token| token.word)
            .collect();
        let input = list.input.take();
        let Some(reader) = programs::run(&words, self.levels, &mut self.parts) else {
            return;
        };
        let mut documents = self.documents.iter_mut();
        if let Some(document) = documents.find(|document| Some(document.id) == input) {
            document.reader = Some(reader);
        } else if let Reader::Shell(part) = reader {
            self.parts.push(part);
        }
    }

    fn close(&mut self, list: &mut List, block: Block) {
        if list.open.last() == Some(&block) {
            list.open.pop();
        } else {
            self.not_understood(Reason::Syntax);
        }
    }

    fn redirect(&mut self, redirection: &str, list: &mut List) {
        let has_number = take(&mut list.has_number);
        if redirection.starts_with('<') {
            // The last one counts.
            list.input = None;
        }
        self.skip(false);
        let Some(end) = self.word() else {
            return self.not_understood(Reason::Syntax);
        };
        if ["<<", "<<-"].contains(&redirection) {
            let id = self.rest.as_str().len();
            list.input = (!has_number).then_some(id);
            self.documents.push(Document {
                id,
                end,
                has_tabs: redirection == "<<-",
                reader: None,
            });
        }
    }

    /// Reads the here-documents that start here, after a line break.
    fn read_documents(&mut self) {
        for document in take(&mut self.documents) {
            let end = document.end.word.text();
            let mut body = String::new();
            while let Some(line) = self.rest.as_str().split_inclusive('\n').next() {
                self.eat(line);
                let mut start = line.trim_end_matches('\n');
                if document.has_tabs {
                    start = start.trim_start_matches('\t');
                }
                if start == end {
                    break;
                }
                body.push_str(line);
            }
            // With quotes around its end, a here-document is plain text.
            let text = if document.end.written == end {
                let mut piece = Piece::default();
                let mut scanner = Scanner::new(&body, self.levels);
                scanner.quoted(None, &mut piece);
                self.parts.append(&mut scanner.into_parts());
                if piece.is_unknown {
                    Word::Unknown(body)
                } else {
                    Word::Known(piece.text)
                }
            } else {
                Word::Known(body)
            };
            match (document.reader, text) {
                (None, _) => {}
                (Some(Reader::Other), text) => self.parts.push(Part::Code(text)),
                (Some(Reader::Shell(_)), Word::Known(script)) => {
                    read(&script, self.levels, &mut self.parts);
                }
                (Some(Reader::Shell(part)), Word::Unknown(_)) => self.parts.push(part),
            }
        }
    }

    /// Reads what follows a `(` between commands.
    fn parenthesis(&mut self, list: &mut List) {
        if list.words.is_empty() {
            if self.eat("(") {
                self.arithmetic(&mut Piece::default());
            } else {
                list.open.push(Block::Subshell);
            }
            return;
        }
        self.skip(false);
        if list.words.len() == 1 && self.eat(")") {
            // The name of a function, and its body follows.
            list.words.clear();
        } else {
            self.not_understood(Reason::Syntax);
            self.finish(list);
            list.open.push(Block::Subshell);
        }
    }

    /// Reads the rest of `((…))` or `$((…))`.
    fn arithmetic(&mut self, piece: &mut Piece) {
        self.until(Some(')'), piece);
        if !self.eat(")") {
            self.not_understood(Reason::Syntax);
        }
    }

    fn take_word(&mut self, token: Token<'a>, list: &mut List<'a>) {
        let is_number = token.written.bytes().all(|byte| byte.is_ascii_digit());
        if is_number && self.rest.as_str().starts_with(['<', '>']) {
            // It says what is redirected, as in `2>&1`.
            list.has_number = true;
            return;
        }
        let mut keywords = KEYWORDS.iter().filter(|_| list.words.is_empty());
        if let Some((_, keyword)) = keywords.find(|(name, _)| *name == token.written) {
            self.follow(*keyword, token, list);
        } else {
            list.words.push(token);
        }
    }

    /// Reads what belongs to a keyword.
    fn follow(&mut self, keyword: Keyword, token: Token<'a>, list: &mut List<'a>) {
        self.skip(false);
        match keyword {
            Keyword::Skip => {}
            Keyword::Open(block) => list.open.push(block),
            Keyword::Close(block) => self.close(list, block),
            Keyword::For => {
                list.open.push(Block::Loop);
                if self.eat("((") {
                    return self.arithmetic(&mut Piece::default());
                }
                self.word();
                self.skip(true);
                if self.eat("in") {
                    self.words();
                }
            }
            Keyword::Case => {
                self.word();
                self.skip(true);
                if self.eat("in") {
                    list.open.push(Block::Case);
                    self.patterns(list);
                } else {
                    self.not_understood(Reason::Syntax);
                }
            }
            Keyword::Function => {
                self.word();
                self.skip(false);
                if self.eat("(") {
                    self.skip(false);
                    self.eat(")");
                }
            }
            Keyword::Test => loop {
                self.skip(true);
                if self.eat("]]") {
                    return;
                }
                // Between the words are operators, such as `&&` and `<`.
                if self.word().is_none() && self.rest.next().is_none() {
                    return self.not_understood(Reason::Syntax);
                }
            },
            Keyword::Time => {
                self.eat("-p ");
                if self.rest.as_str().starts_with('-') {
                    // In a shell without this keyword, it is a program with options.
                    list.words.push(token);
                }
            }
        }
    }

    /// Reads the patterns in front of the next commands of a `case`, or its end.
    fn patterns(&mut self, list: &mut List) {
        self.skip(true);
        if self.eat("esac") {
            return self.close(list, Block::Case);
        }
        if list.open.last() != Some(&Block::Case) {
            return self.not_understood(Reason::Syntax);
        }
        self.eat("(");
        loop {
            self.words();
            if self.eat(")") {
                return;
            }
            if !self.eat("|") {
                return self.not_understood(Reason::Syntax);
            }
        }
    }

    /// Reads words that are no command.
    fn words(&mut self) {
        loop {
            self.skip(false);
            if self.word().is_none() {
                return;
            }
        }
    }

    /// Reads a word. `None` if none starts here.
    fn word(&mut self) -> Option<Token<'a>> {
        let before = self.rest.as_str();
        let mut piece = Piece::default();
        loop {
            if self.eat("<(") || self.eat(">(") {
                piece.is_unknown = true;
                self.list(vec![Block::Substitution]);
            } else if piece.bare.ends_with('=') && self.eat("(") {
                piece.is_unknown = true;
                self.deeper(Self::array);
            } else if self
                .rest
                .as_str()
                .starts_with(|next| BETWEEN_WORDS.contains(next))
            {
                break;
            } else if let Some(next) = self.rest.next() {
                match next {
                    '\\' => match self.rest.next() {
                        Some('\n') => {}
                        escaped => piece.text.push(escaped.unwrap_or('\\')),
                    },
                    '\'' => self.literal(&mut piece),
                    '"' => self.quoted(Some('"'), &mut piece),
                    bare => {
                        piece.bare.push(bare);
                        self.expand(bare, &mut piece);
                    }
                }
            } else {
                break;
            }
        }
        let written = &before[..before.len() - self.rest.as_str().len()];
        let word = if piece.is_unknown || is_pattern(&piece.bare) {
            Word::Unknown(written.to_owned())
        } else {
            Word::Known(piece.text)
        };
        (!written.is_empty()).then_some(Token { written, word })
    }

    /// Reads the rest of the values of an array, as in `x=(a b)`.
    fn array(&mut self) {
        self.skip(true);
        while self.word().is_some() {
            self.skip(true);
        }
        if !self.eat(")") {
            self.not_understood(Reason::Syntax);
        }
    }

    /// Reads the rest of a text in single quotes.
    fn literal(&mut self, piece: &mut Piece) {
        let rest = self.rest.as_str();
        let (text, rest) = rest.split_once('\'').unwrap_or_else(|| {
            self.not_understood(Reason::Syntax);
            (rest, "")
        });
        piece.text.push_str(text);
        self.rest = rest.chars();
    }

    /// Reads the rest of a text in double quotes, or a here-document, which has no `end`.
    fn quoted(&mut self, end: Option<char>, piece: &mut Piece) {
        let before = replace(&mut piece.in_quotes, true);
        self.until(end, piece);
        piece.in_quotes = before;
    }

    /// Reads up to `end` a text in which only expansions and quotes mean something, such as
    /// the inside of double quotes, `${…}`, and `$((…))`.
    fn until(&mut self, end: Option<char>, piece: &mut Piece) {
        self.deeper(|scanner| {
            loop {
                let next = scanner.rest.next();
                if next == end {
                    return;
                }
                match (next, end) {
                    (None, _) => return scanner.not_understood(Reason::Syntax),
                    (Some('\\'), _) => match scanner.rest.next() {
                        Some('\n') => {}
                        Some(escaped @ ('$' | '`' | '"' | '\\')) => piece.text.push(escaped),
                        other => {
                            piece.text.push('\\');
                            piece.text.extend(other);
                        }
                    },
                    (Some('"'), Some(_)) => scanner.quoted(Some('"'), piece),
                    (Some('\''), Some(_)) if !piece.in_quotes => scanner.literal(piece),
                    (Some('('), Some(')')) => scanner.until(end, piece),
                    (Some(char), _) => scanner.expand(char, piece),
                }
            }
        });
    }

    /// Takes a character that is no quote, and what it starts.
    fn expand(&mut self, char: char, piece: &mut Piece) {
        match char {
            '$' => self.dollar(piece),
            '`' => self.backquotes(piece),
            other => piece.text.push(other),
        }
    }

    /// Reads what follows a `$`.
    fn dollar(&mut self, piece: &mut Piece) {
        let is_name = |next: char| next.is_ascii_alphanumeric() || "_@*#?$!-".contains(next);
        if self.eat("((") {
            self.arithmetic(piece);
        } else if self.eat("(") {
            self.list(vec![Block::Substitution]);
        } else if self.eat("{") {
            // `${ command; }` is a substitution in new versions of bash.
            if self.rest.as_str().starts_with([' ', '\t', '\n', '|']) {
                self.not_understood(Reason::Syntax);
            }
            self.until(Some('}'), piece);
        } else if !piece.in_quotes && self.rest.as_str().starts_with(['\'', '"']) {
            if self.eat("'") {
                self.escaped();
            }
        } else if self.rest.as_str().starts_with(is_name) {
            self.rest.next();
        } else {
            return piece.text.push('$');
        }
        piece.is_unknown = true;
    }

    /// Reads the rest of `$'…'`, which can have escapes such as `\x41`.
    fn escaped(&mut self) {
        while let Some(next) = self.rest.next() {
            if next == '\'' {
                return;
            }
            if next == '\\' {
                self.rest.next();
            }
        }
        self.not_understood(Reason::Syntax);
    }

    /// Reads the rest of a command in backquotes.
    fn backquotes(&mut self, piece: &mut Piece) {
        piece.is_unknown = true;
        let escapes = if piece.in_quotes { "$`\\\"" } else { "$`\\" };
        let mut script = String::new();
        loop {
            match self.rest.next() {
                Some('\\')
                    if self
                        .rest
                        .as_str()
                        .starts_with(|next| escapes.contains(next)) =>
                {
                    script.extend(self.rest.next());
                }
                Some('`') => break,
                Some(next) => script.push(next),
                None => {
                    self.not_understood(Reason::Syntax);
                    break;
                }
            }
        }
        read(&script, self.levels, &mut self.parts);
    }
}

/// Whether the shell puts something else in place of a word with this text outside of
/// quotes: a home directory, the names of files, or the texts in braces.
fn is_pattern(bare: &str) -> bool {
    let between = |open, close| {
        let (_, rest) = bare.split_once(open)?;
        rest.rsplit_once(close).map(|(inside, _)| inside)
    };
    bare.starts_with('~')
        || bare.contains(['*', '?'])
        || between('[', ']').is_some()
        || between('{', '}').is_some_and(|inside| inside.contains(',') || inside.contains(".."))
}
