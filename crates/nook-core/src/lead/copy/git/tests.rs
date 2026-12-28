use super::*;

#[test]
fn a_path_is_written_as_git_reads_it() {
    let path = Path::new("/a line\nbreak/\"quotes\"/back\\slash");
    let expected = br#""/a line\nbreak/\"quotes\"/back\\slash""#;
    assert_eq!(quoted(path), expected);
}
