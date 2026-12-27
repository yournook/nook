use super::Escaper;

#[test]
fn bytes_that_arrive_in_pieces_are_escaped_as_one_text() {
    let bytes = b"a\tb\x1b[2J\xff \xe5\xa4\x89\n\xc2\x9b\xe5\xa4";
    let expected = "a\tb\\u{1b}[2J\u{fffd} \u{5909}\n\\u{9b}\u{fffd}";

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
