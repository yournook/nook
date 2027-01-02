use nook_test_support::{TempHome, TestRepo, git as run};

use super::*;
use crate::repository::git::STARTS;

/// `repo` borrows the commit from `lender`.
struct Fixture {
    home: TempHome,
    repo: PathBuf,
    commit: String,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let lender = TestRepo::init(home.path().join("lender"));
        let commit = lender.write("file", "").commit("first");
        run(home.path(), &["clone", "-q", "--shared", "lender", "repo"]);
        let repo = home.path().join("repo/.git");
        Self { home, repo, commit }
    }

    /// Whether the commit is there, and how often Git was started to find out.
    fn look(&self) -> (bool, u32) {
        let before = STARTS.get();
        let is_there = has_commit_still(&self.repo, &self.commit).unwrap();
        (is_there, STARTS.get() - before)
    }

    fn borrows(&self, text: &str) {
        fs::write(self.repo.join("objects/info/alternates"), text).unwrap();
    }

    fn stores(&self) -> Option<Vec<PathBuf>> {
        stores_of(self.repo.join("objects")).unwrap()
    }
}

#[test]
fn a_commit_that_is_borrowed_is_looked_for_only_once() {
    let fixture = Fixture::new();
    assert_eq!(fixture.look(), (true, 1));
    assert_eq!(fixture.look(), (true, 0));

    let objects = fixture.home.path().join("lender/.git/objects");
    fs::remove_dir_all(objects.join(&fixture.commit[..2])).unwrap();
    assert_eq!(fixture.look(), (false, 1));
    assert_eq!(fixture.look(), (false, 1), "it can come at any time");
}

#[test]
fn only_what_nook_reads_as_git_does_is_kept() {
    let fixture = Fixture::new();
    let objects = fixture.repo.join("objects");
    let lender = fixture.home.path().join("lender/.git/objects");
    let text = lender.display().to_string();
    assert_eq!(
        fixture.stores(),
        Some(vec![objects.clone(), lender.clone()])
    );

    // One that borrows itself, and a path from there.
    let third = fixture.home.path().join("third");
    fs::create_dir_all(third.join("info")).unwrap();
    fs::write(lender.join("info/alternates"), third.to_str().unwrap()).unwrap();
    fixture.borrows(&format!("# a comment\n\n{text}\n{text}\n"));
    assert_eq!(fixture.stores(), Some(vec![objects, lender, third]));
    assert_eq!(fixture.look(), (true, 1));
    assert_eq!(fixture.look(), (true, 0));

    fixture.borrows(&format!("\"{text}\"\n"));
    assert_eq!(fixture.stores(), None);
    assert_eq!(fixture.look(), (true, 1));
    assert_eq!(fixture.look(), (true, 1));

    let borrows = |count: usize| {
        let lines: Vec<_> = (0..count).map(|number| number.to_string()).collect();
        fixture.borrows(&lines.join("\n"));
        fixture.stores().map(|stores| stores.len())
    };
    assert_eq!(borrows(MANY - 1), Some(MANY));
    assert_eq!(borrows(MANY), None);
    fixture.borrows("info/..\n");
    assert_eq!(fixture.stores(), None, "it goes round in a circle");
}
