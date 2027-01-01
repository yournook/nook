use super::Version;

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

#[test]
fn the_first_release_does_not_know_that_its_data_can_be_elsewhere() {
    assert!(!version("0.1.0").knows_data_dir());
    assert!(version("0.1.1").knows_data_dir());
    assert!(version("1.0.0").knows_data_dir());
}

#[test]
fn versions_are_compared_by_their_numbers() {
    let mut versions = ["0.10.0", "1.0.0", "0.9.1", "0.9.0"].map(version);
    versions.sort();
    let sorted = versions.map(|version| version.to_string());
    assert_eq!(sorted, ["0.9.0", "0.9.1", "0.10.0", "1.0.0"]);
    for wrong in ["", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-rc.1"] {
        let error = wrong.parse::<Version>().unwrap_err().to_string();
        assert!(error.contains("is not a version"), "{error}");
    }
}
