use nook_protocol::commits::TaskCommit;

use super::{commit, readable};

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

#[test]
fn the_header_of_a_file_is_its_name_and_what_happened_to_it() {
    let patch = "diff --git a/src/a b.rs b/src/a b.rs\nindex 1..2 100644\n\
                 --- a/src/a b.rs\n+++ b/src/a b.rs\n@@ -1,2 +1,2 @@ fn a\n\
                 --- a comment\n+++ b\n index \n\
                 diff --git \"a/q\\\"x\" \"b/q\\\"x\"\ndeleted file mode 100644\nindex 1..0\n\
                 Binary files a/x and /dev/null differ\n";

    assert_eq!(
        text(&readable(patch.as_bytes())),
        "file src/a b.rs\n@@ -1,2 +1,2 @@ fn a\n--- a comment\n+++ b\n index \n\n\
         file q\\\"x\ndeleted file mode 100644\nBinary files a/x and /dev/null differ\n"
    );
    assert_eq!(readable(b""), b"");
}

#[test]
fn a_commit_shows_its_message_its_files_and_their_lines() {
    let made = TaskCommit {
        hash: "c0de".to_owned(),
        message: "Say hello\n\n- in a file".to_owned(),
    };
    let patch = "1\t0\ta.txt\n-\t-\tb.png\n\ndiff --git a/a.txt b/a.txt\n\
                 index 1..2\n--- a/a.txt\n+++ b/a.txt\n@@ -0,0 +1 @@\n+hello\n";

    assert_eq!(
        text(&commit(&made, patch.as_bytes())),
        "    commit c0de\n\n    Say hello\n    \n    - in a file\n\n    \
         +1 -0       a.txt\n    binary      b.png\n\n\
         file a.txt\n@@ -0,0 +1 @@\n+hello\n"
    );
    assert!(text(&commit(&made, b"")).ends_with("This commit changed no file.\n"));
}
