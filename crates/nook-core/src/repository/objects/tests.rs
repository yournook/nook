use std::fs;

use nook_test_support::TempHome;

use super::*;

#[test]
fn each_directory_is_found_once_also_if_one_names_the_next_and_that_the_first() {
    let home = TempHome::new();
    let [first, second, third] = ["first", "second", "third"].map(|name| {
        let dir = home.path().join(name);
        fs::create_dir_all(dir.join("info")).unwrap();
        dir.canonicalize().unwrap()
    });
    assert_eq!(object_dirs(&first).unwrap(), std::slice::from_ref(&first));

    fs::write(first.join(ALTERNATES), "# a comment\n\n../second\n").unwrap();
    let back = format!("{}\n{}\n", third.display(), first.display());
    fs::write(second.join(ALTERNATES), back).unwrap();
    let all = [first.clone(), second, third.clone()];
    assert_eq!(object_dirs(&first).unwrap(), all);

    fs::write(third.join(ALTERNATES), "\"quo\\164ed\"\n").unwrap();
    let error = object_dirs(&first).unwrap_err().to_string();
    assert!(error.ends_with("has a path in quotes"), "{error}");
    object_dirs(&home.path().join("nothing")).unwrap_err();
}
