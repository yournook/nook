use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use nook_test_support::{TempHome, TestRepo, git};

use super::{BranchName, default_branch, resolve_branch};
use crate::Error;
use crate::issue::Issue;
use crate::task::TaskId;

fn init_repo(dir: &Path) {
    let repo = TestRepo::init(dir);
    repo.write("README.md", "hello\n");
    repo.commit("initial commit");
}

#[test]
fn a_branch_is_not_found_only_if_there_is_none() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = repo.write("file", "x\n").commit("one");
    let is_missing = || {
        let error = resolve_branch(repo.path(), "a/b").unwrap_err();
        let is_missing = matches!(error, Error::BranchNotFound { .. });
        (is_missing, error.to_string())
    };
    assert!(is_missing().0);
    // Nobody can have a branch of such a name, and that is as certain.
    for name in ["main/x", "a..b", "no such", "main^"] {
        let error = resolve_branch(repo.path(), name).unwrap_err();
        let is_missing = matches!(error, Error::BranchNotFound { .. });
        assert!(is_missing, "{name}: {error}");
    }
    repo.git(&["branch", "a/b"]);
    let found = resolve_branch(repo.path(), "a/b").unwrap();
    assert_eq!(found, commit);

    // A link to itself cannot be read, also by root.
    let name = repo.path().join(".git/refs/heads/a/b");
    fs::remove_file(&name).unwrap();
    symlink("b", &name).unwrap();
    let (is_gone, why) = is_missing();
    assert!(!is_gone && why.contains("show-ref"), "{why}");

    fs::remove_file(&name).unwrap();
    fs::write(&name, repo.git(&["rev-parse", "HEAD^{tree}"]) + "\n").unwrap();
    let (is_gone, why) = is_missing();
    assert!(!is_gone && why.contains("cannot read its commit"), "{why}");
}

#[test]
fn parse_accepts_a_slashed_name() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let branch = BranchName::parse(repo.path(), "feature/login").unwrap();
    assert_eq!(branch.as_str(), "feature/login");
    assert_eq!(branch.dir_name(), "feature-login");
}

#[test]
fn parse_rejects_names_git_would_not_keep() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    for name in ["-x", "a..b", "@{-1}", "foo.lock", "", "a b"] {
        let error = BranchName::parse(repo.path(), name).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("{name:?} is not a valid branch name")
        );
    }
}

#[test]
fn the_default_name_uses_the_task_id() {
    let branch = BranchName::for_task(TaskId::new(7).unwrap());
    assert_eq!(branch.as_str(), "nook/7");
    assert_eq!(branch.dir_name(), "nook-7");
}

fn for_title(title: &str) -> String {
    let issue = Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: title.to_owned(),
        body: String::new(),
    };
    BranchName::for_issue(&issue).0
}

#[test]
fn the_name_for_an_issue_has_the_words_of_its_title() {
    let like_a_hash = "a word that is as long as a hash of a co";
    for (title, name) in [
        ("Fix the login", "fix-the-login"),
        ("Test the heading of a step", "test-the-heading-of-a-step"),
        ("Añadir el menú", "anadir-el-menu"),
        // The accents are code points of their own.
        ("An\u{303}adir el menu\u{301}", "anadir-el-menu"),
        ("Use `src/**` in \"nook.toml\"", "use-src-in-nook-toml"),
        ("Don't say 'it’s done'", "dont-say-its-done"),
        ("  --force: `-x`...  ", "force-x"),
        ("refs/heads/a..b@{-1}~^:?*[\\.lock", "refs-heads-a-b-1-lock"),
        ("Ship it 🚀 — now", "ship-it-now"),
        ("Return 404", "return-404"),
        ("Nook crashes", "nook-crashes"),
        // A branch with one of these names would be in the way of others.
        ("Nook", "issue-52"),
        ("HEAD", "issue-52"),
        ("0123456789abcdef0123456789ABCDEF01234567", "issue-52"),
        ("0123456789abcdef", "0123456789abcdef"),
        (like_a_hash, "a-word-that-is-as-long-as-a-hash-of-a-co"),
    ] {
        assert_eq!(for_title(title), name, "{title:?}");
    }
}

#[test]
fn a_title_that_is_not_only_latin_letters_gives_the_number_of_the_issue() {
    for title in [
        "ログインを直す",
        "OAuthのログインを直す",
        "로그인 수정",
        "Исправить login",
        "ＣＳＶ export",
        "Łatwy login",
        "",
        "???",
        "🚀",
    ] {
        assert_eq!(for_title(title), "issue-52", "{title:?}");
    }
}

#[test]
fn a_long_title_is_cut_at_the_end_of_a_word() {
    let (long, short) = ("a".repeat(50), "b".repeat(4));
    let exact = format!("{long} {short}");
    assert_eq!(for_title(&exact), format!("{long}-{short}"));
    assert_eq!(for_title(&format!("{exact} c")), format!("{long}-{short}"));
    assert_eq!(for_title(&format!("{exact}b c")), long);
    // There is no end of a word to cut it at.
    assert_eq!(for_title(&"a".repeat(80)), "a".repeat(55));
}

#[test]
fn git_accepts_the_names_from_titles() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    for title in [
        "--force", "a..b", "x.lock", "@{-1}", "a/", "HEAD", "@", "直す",
    ] {
        let name = for_title(title);
        assert!(BranchName::parse(repo.path(), &name).is_ok(), "{name:?}");
    }
}

proptest::proptest! {
    #[test]
    fn the_name_for_any_title_has_only_words_with_hyphens_between(title in ".{0,80}") {
        let name = for_title(&title);
        let is_plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let is_word = |part: &str| !part.is_empty() && part.bytes().all(is_plain);
        proptest::prop_assert!(name.split('-').all(is_word), "{name:?}");
        proptest::prop_assert!(name.len() <= 55, "{name:?}");
    }
}

#[test]
fn the_first_free_name_is_not_used_in_any_case_or_as_a_directory() {
    let first_free = |used: &[&str], in_the_way: &str| {
        let used: Vec<String> = used.iter().map(|&name| name.to_owned()).collect();
        let name = BranchName("fix".to_owned());
        name.first_free(&used, |name| name.0 == in_the_way).0
    };
    assert_eq!(first_free(&[], ""), "fix");
    assert_eq!(first_free(&["fixes", "a/fix", "fix-2"], ""), "fix");
    assert_eq!(first_free(&["fix"], ""), "fix-2");
    assert_eq!(first_free(&["FIX"], ""), "fix-2");
    assert_eq!(first_free(&["fix/login"], ""), "fix-2");
    assert_eq!(first_free(&["fix", "fix-2"], "fix-3"), "fix-4");
}

#[test]
fn the_first_free_name_leaves_its_directory_if_a_used_name_is_above_it() {
    let first_free = |name: &str, used: &[&str], in_the_way: &str| {
        let used: Vec<String> = used.iter().map(|&name| name.to_owned()).collect();
        let name = BranchName(name.to_owned());
        name.first_free(&used, |name| name.0 == in_the_way).0
    };
    // Each candidate `nook/7`, `nook/7-2`, and so on is below `nook`.
    assert_eq!(first_free("nook/7", &["nook"], ""), "nook-7");
    assert_eq!(first_free("nook/7", &["main", "NOOK"], ""), "nook-7");
    let used = ["nook", "Nook-7", "nook-7-2/x"];
    assert_eq!(first_free("nook/7", &used, "nook-7-3"), "nook-7-4");
    // No directory of the name is left, so nothing can be above it.
    assert_eq!(first_free("a/b/c", &["a"], ""), "a-b-c");
    assert_eq!(first_free("a/b/c", &["a/b"], ""), "a-b-c");
    assert_eq!(first_free("a/b/c", &["a", "a-b", "a-b-c"], ""), "a-b-c-2");

    // Git can have each of these next to a branch in `nook/`.
    let beside = ["nook/6", "nook-7", "nook2", "noo", "x/nook", "nook/7x"];
    assert_eq!(first_free("nook/7", &beside, ""), "nook/7");
    assert_eq!(first_free("nook/7", &["nook/7"], ""), "nook/7-2");
    assert_eq!(first_free("nook/7", &["nook/7/x"], "nook/7-2"), "nook/7-3");
}

#[test]
fn a_name_excludes_itself_in_any_case_and_what_is_above_or_below_it() {
    let name = BranchName("fix/Login".to_owned());
    for other in ["fix/login", "fix", "FIX/login/form"] {
        assert!(name.excludes(other), "{other}");
    }
    for other in ["fix/log", "fix/login-2", "fi", "login", "fix/other"] {
        assert!(!name.excludes(other), "{other}");
    }
}

#[test]
fn default_branch_prefers_main_and_falls_back_to_master() {
    let dir = TempHome::new();
    init_repo(dir.path());
    assert_eq!(default_branch(dir.path()).unwrap(), "main");

    git(dir.path(), &["branch", "-m", "main", "master"]);
    assert_eq!(default_branch(dir.path()).unwrap(), "master");

    git(dir.path(), &["branch", "-m", "master", "trunk"]);
    assert!(matches!(
        default_branch(dir.path()),
        Err(Error::DefaultBranchNotFound)
    ));
    git(dir.path(), &["config", "init.defaultBranch", "trunk"]);
    assert_eq!(default_branch(dir.path()).unwrap(), "trunk");
}

#[test]
fn default_branch_follows_origin_head_only_when_the_local_branch_exists() {
    let dir = TempHome::new();
    init_repo(dir.path());
    git(dir.path(), &["branch", "develop"]);

    git(
        dir.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
        ],
    );
    assert_eq!(default_branch(dir.path()).unwrap(), "develop");

    git(
        dir.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/gone",
        ],
    );
    assert_eq!(default_branch(dir.path()).unwrap(), "main");
}
