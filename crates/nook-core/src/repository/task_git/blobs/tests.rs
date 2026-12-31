use std::fs;

use nook_test_support::{TempHome, TestRepo};

use crate::repository::task_git::TaskGit;

#[test]
fn a_blob_that_cannot_be_read_does_not_keep_the_next_one_from_it() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    // More than fits into a pipe.
    let long = "a line\n".repeat(100_000);
    repo.write("long", &long).write("empty", "");
    let numbers: Vec<String> = (0..20_000).map(|number| number.to_string()).collect();
    repo.write("broken", numbers.join("\n")).commit("files");
    let id = |name: &str| repo.git(&["rev-parse", &format!("HEAD:{name}")]);
    let broken = id("broken");
    let object = repo.path().join(".git/objects").join(&broken[..2]);
    let object = object.join(&broken[2..]);
    // Git reads how large it is, and dies in the middle of the content.
    let whole = fs::read(&object).unwrap();
    fs::remove_file(&object).unwrap();
    fs::write(&object, &whole[..whole.len() / 2]).unwrap();
    let missing = "0123456789012345678901234567890123456789";
    let commit = repo.git(&["rev-parse", "HEAD"]);
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let mut blobs = git.blobs();
    let mut read = |id: &str, limit| {
        let read = blobs.read(id, limit);
        let text = |content: Vec<u8>| String::from_utf8(content).unwrap();
        read.map(|content| content.map(text))
            .map_err(|error| error.to_string())
    };

    for (unreadable, said) in [
        (missing, "missing"),
        (&*broken, &*broken),
        (&*commit, "commit"),
    ] {
        let error = read(unreadable, 700_000).unwrap_err();
        assert!(error.contains(said), "{error}");
        assert_eq!(read(&id("long"), 700_000), Ok(Some(long.clone())));
        assert_eq!(read(&id("long"), 699_999), Ok(None));
        assert_eq!(read(&id("empty"), 0), Ok(Some(String::new())));
    }
}
