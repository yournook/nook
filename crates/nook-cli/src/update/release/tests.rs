use super::Source;

#[test]
fn the_files_come_from_github_or_over_an_encrypted_address_or_from_a_file() {
    assert_eq!(Source::at("").unwrap(), Source::GitHub);
    for url in ["https://example.com/nook", "file:///tmp/files"] {
        let directory = Source::Directory(url.to_owned());
        assert_eq!(Source::at(url).unwrap(), directory);
        assert_eq!(Source::at(&format!("{url}/")).unwrap(), directory);
    }
    for url in ["http://example.com", "file://host/files", "/tmp/files"] {
        let error = Source::at(url).unwrap_err().to_string();
        assert!(error.ends_with(&format!("but it is {url}")), "{error}");
    }
}
