use super::{Block, Look, Span, blocks, to_copy};

fn text(look: Look, depth: usize, marker: &str, text: &str) -> Block {
    Block::Text {
        look,
        depth,
        marker: Some(marker.to_owned()).filter(|it| !it.is_empty()),
        spans: vec![Span {
            text: text.to_owned(),
            ..Span::default()
        }],
    }
}

fn code(depth: usize, text: &str) -> Block {
    let text = text.to_owned();
    Block::Code { depth, text }
}

#[test]
fn a_text_becomes_blocks() {
    let written = "# Counts\n\nOne row\nand another\n\n- a\n  more\n  - b\n\n    ```sh\n    ls\n\n    \
                   \tcd\n    ```\n- c\n\n3. d\n4. e\n\n> quoted\n\n---\n- [x] done\n- [ ] open";
    let expected = [
        text(Look::Heading, 0, "", "Counts"),
        text(Look::Body, 0, "", "One row\nand another"),
        text(Look::Body, 0, "•", "a\nmore"),
        text(Look::Body, 1, "•", "b"),
        code(1, "ls\n\n    cd"),
        text(Look::Body, 0, "•", "c"),
        text(Look::Body, 0, "3.", "d"),
        text(Look::Body, 0, "4.", "e"),
        text(Look::Quote, 1, "", "quoted"),
        Block::Rule,
        text(Look::Body, 0, "☑", "done"),
        text(Look::Body, 0, "☐", "open"),
    ];
    assert_eq!(blocks(written), expected);
    assert_eq!(blocks(" \n"), []);
}

#[test]
fn letters_can_look_different() {
    let [Block::Text { spans, .. }] = &blocks("a **b *c*** `d*`")[..] else {
        panic!("it is one text");
    };
    let shown = spans.iter().map(|it| {
        let looks = (it.is_strong, it.is_emphasized, it.is_code);
        (it.text.as_str(), looks)
    });
    let expected = [
        ("a ", (false, false, false)),
        ("b ", (true, false, false)),
        ("c", (true, true, false)),
        (" ", (false, false, false)),
        ("d*", (false, false, true)),
    ];
    assert_eq!(shown.collect::<Vec<_>>(), expected);
}

#[test]
fn a_link_shows_where_it_leads_and_nothing_is_hidden() {
    for (written, shown) in [
        ("[here](http://a.b)", "here (http://a.b)"),
        ("<http://a.b>", "http://a.b"),
        ("![](http://a.b/c.png)", "http://a.b/c.png"),
        ("![cat](http://a.b/c.png)", "cat (http://a.b/c.png)"),
        ("so [*he*re](x) it", "so "),
        ("a <b>c</b>", "a <b>c</b>"),
        ("a\u{202e}b\u{1b}[31m", "a\\u{202e}b\\u{1b}[31m"),
    ] {
        let [Block::Text { spans, .. }] = &blocks(written)[..] else {
            panic!("it is one text: {written}");
        };
        assert_eq!(spans[0].text, shown, "{written}");
    }
    assert_eq!(
        blocks("<script>\nx\n</script>"),
        [text(Look::Body, 0, "", "<script>\nx\n</script>")]
    );
    assert_eq!(blocks("```\na\u{202e}\n```"), [code(0, "a\\u{202e}")]);
}

#[test]
fn the_columns_of_a_table_are_below_each_other() {
    let written = "| Name | n |\n|---|---|\n| 日本 | 1 |\n| b [l](u) | 22 |\n\nAfter";
    let table = "Name     n\n───────  ──\n日本     1\nb l (u)  22";
    let after = text(Look::Body, 0, "", "After");
    assert_eq!(blocks(written), [code(0, table), after]);
}

#[test]
fn a_copy_has_what_is_on_the_screen() {
    let said = "**Two** ways:\n\n1. Run `make`\n2. Wait\n\n---\n\n```\nmake all\n```";
    let copied = "Two ways:\n\n1. Run make\n\n2. Wait\n\n---\n\nmake all";
    assert_eq!(to_copy(&blocks(said)), copied);
}
