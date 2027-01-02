use nook_test_support::{TempHome, TestRepo};

use super::{Most, tells_to_skip_ci};
use crate::repository::task_git::TaskGit;

struct Fixture {
    repo: TestRepo,
    git: TaskGit,
    _home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write("a", "1\n").commit("Begin");
        let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
        Self {
            repo,
            git,
            _home: home,
        }
    }

    /// A commit after the last one, with these `headers` and this `message` as its bytes.
    fn commit(&self, headers: &str, message: &[u8]) -> String {
        let (tree, parent) = (
            self.repo.git(&["rev-parse", "HEAD^{tree}"]),
            self.repo.head(),
        );
        let who = "A <a@example.com> 1700000000 +0000";
        let head =
            format!("tree {tree}\nparent {parent}\nauthor {who}\ncommitter {who}\n{headers}\n");
        let file = self.repo.path().join("raw");
        std::fs::write(&file, [head.as_bytes(), message].concat()).unwrap();
        let write = ["hash-object", "-t", "commit", "-w", "--literally", "raw"];
        self.repo.git(&write)
    }

    fn says(&self, commit: &str) -> Option<bool> {
        let start = self.repo.head();
        tells_to_skip_ci(&self.git, &start, commit, Most::default()).unwrap()
    }
}

#[test]
fn only_what_the_task_brings_can_keep_github_from_checking_it() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let before = repo.head();
    let start = repo.write("a", "2\n").commit("Of somebody else [skip ci]");
    let commit = repo.write("a", "3\n").commit("Fix it");
    let says = |since: &str, until: &str| {
        tells_to_skip_ci(&fixture.git, since, until, Most::default()).unwrap()
    };
    assert_eq!(says(&start, &commit), Some(false));
    assert_eq!(says(&before, &commit), Some(true));
    assert_eq!(says(&commit, &commit), Some(false));
}

/// Git itself prints none of these words.
#[test]
fn the_words_are_found_where_git_does_not_print_them() {
    let fixture = Fixture::new();
    let signed =
        "gpgsig -----BEGIN PGP SIGNATURE-----\n \n [skip ci]\n -----END PGP SIGNATURE-----\n";
    for (headers, message, says) in [
        ("", b"Fix it\0\n[skip ci]\n".as_slice(), Some(true)),
        ("encoding UTF-7\n", b"Fix it [skip ci]\n", Some(true)),
        ("", b"\n\n\nFix it [skip ci]", Some(true)),
        (signed, b"Fix it\n", Some(false)),
        ("encoding UTF-8\n", b"Fix it\n", Some(false)),
        ("", b"", Some(false)),
    ] {
        let commit = fixture.commit(headers, message);
        assert_eq!(fixture.says(&commit), says, "{headers:?} {message:?}");
    }
}

#[test]
fn a_message_that_programs_can_read_in_two_ways_says_nothing() {
    let fixture = Fixture::new();
    for (headers, message) in [
        // The same words in UTF-7, and in UTF-16.
        ("encoding UTF-7\n", b"Fix it +AFs-skip ci+AF0-\n".as_slice()),
        ("encoding UTF-16\n", b"[\0s\0k\0i\0p\0 \0c\0i\0]\0"),
        ("", b"Fix it\0 and more\n"),
        ("", b"Fix it \xff\n"),
    ] {
        let commit = fixture.commit(headers, message);
        assert_eq!(fixture.says(&commit), None, "{headers:?} {message:?}");
    }
}

#[test]
fn what_is_too_much_to_read_says_nothing() {
    let fixture = Fixture::new();
    let start = fixture.repo.head();
    fixture.repo.write("a", "2\n").commit("Fix it");
    let commit = fixture.repo.write("a", "3\n").commit("Fix it again");
    let says = |most| tells_to_skip_ci(&fixture.git, &start, &commit, most).unwrap();
    let all = Most::default();
    assert_eq!(says(all), Some(false));
    assert_eq!(says(Most { commits: 2, ..all }), Some(false));
    assert_eq!(says(Most { commits: 1, ..all }), None);
    assert_eq!(says(Most { bytes: 300, ..all }), None);
}
