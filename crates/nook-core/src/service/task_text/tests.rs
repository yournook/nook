use std::fs;

use nook_test_support::TempHome;

use super::{PIECE, Text};
use crate::service::protocol::Response;

/// The pieces that are left of `text`: whether it restarts, and how long it is.
fn pieces(mut text: Text) -> Vec<(bool, usize)> {
    let mut pieces = Vec::new();
    loop {
        let (Response::TaskText(piece), is_last) = text.next() else {
            panic!("the text could not be read");
        };
        assert_eq!(piece.is_last, is_last);
        pieces.push((piece.restarts, piece.bytes.len()));
        if is_last {
            return pieces;
        }
    }
}

#[test]
fn a_long_text_comes_in_pieces_and_the_last_one_is_shorter() {
    let home = TempHome::new();
    let path = home.path().join("log");
    fs::write(&path, vec![b'x'; 2 * PIECE + 10]).unwrap();
    let of = |from, limit| pieces(Text::of_file(&path, from, limit).unwrap());
    let whole = PIECE as u64;

    assert_eq!(
        of(0, u64::MAX),
        [(false, PIECE), (false, PIECE), (false, 10)]
    );
    assert_eq!(of(whole + 10, u64::MAX), [(false, PIECE), (false, 0)]);
    assert_eq!(of(2 * whole, 2 * whole + 3), [(false, 3)]);
    assert_eq!(of(2 * whole, whole), [(false, 0)], "it is over the limit");
    assert_eq!(of(2 * whole + 10, u64::MAX), [(false, 0)]);
    // The client has more than there is.
    assert_eq!(of(2 * whole + 11, whole + 1), [(true, PIECE), (false, 1)]);
}

#[test]
fn a_text_that_is_not_there_is_an_error_with_its_path() {
    let home = TempHome::new();
    let path = home.path().join("log");

    let error = Text::of_file(&path, 0, u64::MAX).unwrap_err().to_string();

    assert_eq!(error, format!("could not read {}", path.display()));
}
