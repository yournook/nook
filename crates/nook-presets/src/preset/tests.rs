use super::Preset;

#[test]
fn a_kind_is_found_by_a_file_in_the_top_directory_only() {
    let dir = tempfile::tempdir().unwrap();
    let found = || {
        let found = Preset::found_in(dir.path());
        found.iter().map(|preset| preset.name).collect::<Vec<_>>()
    };
    std::fs::create_dir(dir.path().join("below")).unwrap();
    std::fs::write(dir.path().join("below/Cargo.toml"), "").unwrap();
    std::fs::create_dir(dir.path().join("Cargo.toml")).unwrap();
    assert_eq!(found(), ["none"]);

    std::fs::remove_dir(dir.path().join("Cargo.toml")).unwrap();
    std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    assert_eq!(found(), ["rust"]);

    std::fs::write(dir.path().join("package.json"), "").unwrap();
    std::fs::write(dir.path().join("go.mod"), "").unwrap();
    std::fs::write(dir.path().join("requirements.txt"), "").unwrap();
    std::fs::write(dir.path().join("Gemfile"), "").unwrap();
    assert_eq!(found(), ["rust", "go", "ruby", "python", "javascript"]);
}

#[test]
fn every_kind_can_be_named_and_an_unknown_name_lists_them() {
    for name in ["rust", "go", "ruby", "python", "javascript", "none"] {
        assert_eq!(Preset::named(name).unwrap().name, name);
    }
    assert_eq!(
        Preset::named("Rust").unwrap_err().to_string(),
        "unknown kind of project \"Rust\", expected one of: rust, go, ruby, python, \
         javascript, none"
    );
}
