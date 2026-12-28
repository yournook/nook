use std::cell::Cell;

use nook_test_support::{TempHome, TestRepo};

use super::*;

#[test]
fn a_worktree_that_is_half_made_is_looked_at_again_until_it_is_whole() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x").commit("a commit");
    let tree = home.path().canonicalize().unwrap().join("tree");
    let add = ["worktree", "add", "-q", "--detach", tree.to_str().unwrap()];
    repo.git(&add);
    // As if Git had just created this file, and wrote into it next.
    let half_made = repo.path().join(".git/worktrees/tree/commondir");
    let whole = fs::read(&half_made).unwrap();
    fs::write(&half_made, "").unwrap();

    let mut pauses = 0;
    let look = || Ok(worktree_around(repo.path(), &tree)?);
    let found = look_again(look, || {
        pauses += 1;
        if pauses == 3 {
            fs::write(&half_made, &whole).unwrap();
        }
    });
    assert_eq!(found.unwrap().as_ref(), Some(&tree));
    assert_eq!(pauses, 3);
}

#[test]
fn what_stays_broken_is_the_last_error_after_twenty_more_tries() {
    let (looks, mut pauses) = (Cell::new(0), 0);
    let look = || -> anyhow::Result<()> {
        looks.set(looks.get() + 1);
        bail!("look {}", looks.get())
    };
    let error = look_again(look, || pauses += 1).unwrap_err();
    assert_eq!(error.to_string(), "look 21");
    assert_eq!((looks.get(), pauses), (21, 20));
}
