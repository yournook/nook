use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::ops::ControlFlow;

use super::{Copier, Escaper, write};

/// Gives these one after the other, and then the end.
struct Answers(VecDeque<Result<&'static [u8], ErrorKind>>);

impl Read for Answers {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.pop_front() {
            Some(Ok(mut bytes)) => bytes.read(buffer),
            Some(Err(kind)) => Err(kind.into()),
            None => Ok(0),
        }
    }
}

struct Fails(ErrorKind);

impl Write for Fails {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(self.0.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn only_a_reader_that_has_seen_enough_ends_the_output_without_an_error() {
    let enough = write(&mut Fails(ErrorKind::BrokenPipe), b"text").unwrap();
    assert_eq!(enough, ControlFlow::Break(()));
    let error = write(&mut Fails(ErrorKind::StorageFull), b"text").unwrap_err();
    assert_eq!(error.to_string(), "could not write to the standard output");
}

#[test]
fn a_signal_does_not_end_a_copy_and_another_error_does() {
    let copy = |answers: Vec<Result<&'static [u8], ErrorKind>>| {
        let (mut out, escaper) = (Vec::new(), None);
        let mut copier = Copier {
            out: &mut out,
            escaper,
        };
        let result = copier.copy(Answers(answers.into()));
        (result.is_ok(), String::from_utf8(out).unwrap())
    };
    let signal = Err(ErrorKind::Interrupted);
    let after_signals = copy(vec![signal, Ok(b"one "), signal, Ok(b"two")]);
    assert_eq!(after_signals, (true, "one two".to_owned()));
    let after_error = copy(vec![Ok(b"one "), Err(ErrorKind::TimedOut), Ok(b"two")]);
    assert_eq!(after_error, (false, "one ".to_owned()));
}

#[test]
fn a_copy_to_a_terminal_ends_with_a_mark_for_a_character_that_is_not_complete() {
    let mut out = Vec::new();
    let mut copier = Copier {
        out: &mut out,
        escaper: Some(Escaper::default()),
    };
    assert!(copier.copy(&b"a\xe5\xa4"[..]).unwrap().is_continue());
    copier.finish().unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "a\u{fffd}");
}

#[test]
fn bytes_that_arrive_in_pieces_are_escaped_as_one_text() {
    // One character is not complete in the middle, and one at the end.
    let bytes = b"a\tb\x1b[2J\xff \xe5\xa4\x89\n\xe5\xa4 \xc2\x9b\xe5\xa4";
    let expected = "a\tb\\u{1b}[2J\u{fffd} \u{5909}\n\u{fffd} \\u{9b}\u{fffd}";

    for size in 1..=bytes.len() {
        let mut escaper = Escaper::default();
        let mut text: String = bytes
            .chunks(size)
            .map(|piece| escaper.escape(piece))
            .collect();
        text += escaper.finish();
        assert_eq!(text, expected, "in pieces of {size}");
    }
}
