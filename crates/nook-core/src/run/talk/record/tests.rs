use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::Path;

use nook_test_support::TempHome;

use super::{END, LINE_LIMIT, News, PART, Tail};

fn texts(news: &News) -> Vec<&str> {
    let texts = news.lines.iter().map(|line| line.text.as_ref().unwrap());
    texts.map(|it| std::str::from_utf8(it).unwrap()).collect()
}

fn append(path: &Path, text: &[u8]) {
    let mut options = OpenOptions::new();
    let file = options.append(true).create(true).open(path);
    file.unwrap().write_all(text).unwrap();
}

fn file() -> (TempHome, std::path::PathBuf) {
    let dir = TempHome::new();
    let path = dir.path().join("record");
    (dir, path)
}

#[tokio::test]
async fn a_line_counts_once_it_is_whole() {
    let (_dir, path) = file();
    let mut tail = Tail::new(path.clone());
    assert_eq!(tail.read_new().await.lines, []);
    append(&path, b"one\ntw");
    let news = tail.read_new().await;
    assert_eq!(texts(&news), ["one"]);
    assert!(!news.is_cut && !news.is_other && !news.goes_on);
    append(&path, b"o\n\nthree\n");
    let news = tail.read_new().await;
    assert_eq!(texts(&news), ["two", "", "three"]);
    assert_eq!(
        news.lines.iter().map(|it| it.end).collect::<Vec<_>>(),
        [8, 9, 15]
    );
    assert_eq!(tail.read_new().await.lines, []);

    fs::write(&path, b"other\n").unwrap();
    let news = tail.read_new().await;
    assert_eq!((texts(&news), news.is_other), (vec!["other"], true));
}

#[tokio::test]
async fn a_long_record_is_read_from_near_its_end_and_in_parts() {
    let (_dir, path) = file();
    let row = [vec![b'x'; 1023], vec![b'\n']].concat();
    let rows = usize::try_from(END).unwrap() / row.len();
    append(&path, b"first\n");
    append(&path, &row.repeat(rows));
    append(&path, b"last\n");

    let mut tail = Tail::new(path.clone());
    let mut news = tail.read_new().await;
    assert!(news.is_cut && news.goes_on);
    let mut lines = std::mem::take(&mut news.lines);
    while news.goes_on {
        news = tail.read_new().await;
        assert!(!news.is_cut);
        lines.append(&mut news.lines);
    }
    // The start of a line that is not read does not count.
    assert_eq!(lines.len(), rows);
    assert_eq!(lines.pop().unwrap().text.unwrap(), b"last");

    let news = Tail::around(path.clone(), 6).read_new().await;
    assert_eq!(texts(&news)[0], "first");
    let end = path.metadata().unwrap().len();
    let news = Tail::around(path, end).read_new().await;
    assert_eq!(news.lines.len() as u64, PART / 1024);
}

#[tokio::test]
async fn a_line_that_is_too_long_is_left_out_and_said() {
    let (_dir, path) = file();
    let mut tail = Tail::around(path.clone(), 0);
    append(&path, &vec![b'x'; LINE_LIMIT + 1]);
    append(&path, b"\nnext\n");
    let mut lines = Vec::new();
    loop {
        let news = tail.read_new().await;
        lines.extend(news.lines);
        if !news.goes_on {
            break;
        }
    }
    let texts: Vec<_> = lines.into_iter().map(|line| line.text).collect();
    assert_eq!(texts, [None, Some(b"next".to_vec())]);
}
