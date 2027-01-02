//! An update after one that stopped halfway.

use super::*;

const NOTHING: [&str; 0] = [];

impl Fixture {
    /// The `script` is what Git or somebody else did before the update.
    fn after(ours: &str, theirs: &str, script: &str) -> Self {
        let fixture = Self::with(ours, theirs);
        fixture.does(script);
        fixture
    }

    fn does(&self, script: &str) {
        let script = format!("alias.does=!set -e\n{script}");
        self.repo.git(&["-c", &script, "does"]);
    }

    /// Runs the `script` before the second Git that has this `word` among its arguments. The first
    /// merge is the one that finds the files in the way, and nook changes the index before the second.
    fn before_the_second(&self, word: &str, script: &str) {
        let bin = self.home.path().join("bin");
        fs::create_dir(&bin).unwrap();
        let (first, repo) = (self.home.path().join("first"), self.repo.path());
        let text = format!(
            "#!/bin/sh\nPATH=${{PATH#*:}}\ncase \" $* \" in\n*' {word} '*)\n\
             if test -e '{first}'\nthen (cd '{repo}'; {script}) > /dev/null 2>&1\nfi\n\
             : > '{first}';;\nesac\nexec git \"$@\"\n",
            first = first.display(),
            repo = repo.display(),
        );
        write_executable(&bin.join("git"), &text);
    }

    /// The files that are in the way.
    async fn refused(&self) -> Vec<String> {
        let why = self.moves(LIMIT).await;
        let Some(WhyNotUpdated::InTheWay { files }) = why else {
            panic!("{why:?}");
        };
        assert_eq!(self.main(), self.from);
        files
    }

    async fn why(&self) -> String {
        let why = self.moves(LIMIT).await;
        let Some(WhyNotUpdated::Git { said }) = why else {
            panic!("{why:?}");
        };
        assert_eq!(self.main(), self.from);
        said
    }

    async fn updated(&self) {
        assert_eq!(self.moves(LIMIT).await, None);
        assert_eq!(
            (self.main(), self.status()),
            (self.to.clone(), String::new())
        );
    }

    fn staged(&self) -> Vec<String> {
        let staged = self.repo.git(&["diff", "--cached", "--name-only"]);
        staged.lines().map(str::to_owned).collect()
    }
}

#[tokio::test]
async fn files_that_are_as_in_the_new_commit_already_are_not_in_the_way() {
    for (ours, theirs, halfway) in [
        // A changed file, a new one, a deleted one, and one that Git was about to write.
        (
            "echo ours > gone; echo ours > z",
            "rm gone; for it in code new dir/new z; do mkdir -p dir; echo theirs > $it; done",
            "rm gone z; mkdir dir; for it in code new dir/new; do echo theirs > $it; done",
        ),
        // Only the mode, and a link that leads elsewhere.
        (
            "ln -s other link",
            "chmod +x code; ln -sfn code link; echo theirs > z",
            "chmod +x code; ln -sfn code link",
        ),
        // A directory in the place of a file.
        (
            "echo ours > a",
            "rm a; mkdir a; echo theirs > a/file; echo theirs > z",
            "rm a; mkdir a; echo theirs > a/file",
        ),
        // Git reads the line ends as the new `.gitattributes` say, which it has not written yet.
        (
            "printf 'ours\\n' > text",
            "echo '* text eol=crlf' > .gitattributes; echo theirs > text",
            "printf 'theirs\\r\\n' > text",
        ),
        // A submodule that nobody has filled in.
        (
            "mkdir sub; git update-index --add --cacheinfo 160000,$(git rev-parse HEAD),sub",
            "git update-index --cacheinfo 160000,$(git rev-parse HEAD),sub; echo theirs > code",
            "echo theirs > code",
        ),
        // Not every file is on the disk.
        (
            "for it in in out; do mkdir $it; echo ours > $it/file; done",
            "for it in in out; do echo theirs > $it/file; echo theirs > $it/new; done",
            "git sparse-checkout set in; echo theirs > in/file",
        ),
    ] {
        let fixture = Fixture::after(ours, theirs, halfway);
        fixture.updated().await;
        assert!(!fixture.dir().exists());
    }
}

/// Git itself refuses it, whatever the index says, unless the case of names does not matter.
#[tokio::test]
async fn a_file_in_the_place_of_a_directory_is_in_the_way_until_it_is_deleted() {
    let fixture = Fixture::with(
        "mkdir it; echo ours > it/file",
        "rm -r it; for file in code it z; do echo theirs > $file; done",
    );
    fixture.repo.git(&["config", "core.ignorecase", "false"]);
    fixture.does("rm -r it; echo theirs > code; echo theirs > it");
    assert_eq!(fixture.refused().await, ["it"]);
    assert_eq!(
        (fixture.read("it").as_str(), fixture.staged()),
        ("theirs\n", vec![])
    );
    fs::remove_file(fixture.path("it")).unwrap();
    fixture.updated().await;
}

/// On a Mac, the new name also finds the old file.
#[tokio::test]
async fn a_name_that_differs_only_in_case_is_not_in_the_way() {
    for theirs in ["echo ours > name", "echo theirs > name"] {
        let fixture = Fixture::after(
            "echo ours > Name",
            &format!("git rm -q Name; {theirs}; echo theirs > code"),
            &format!("rm Name; {theirs}; echo theirs > code"),
        );
        fixture.updated().await;
        let names = fs::read_dir(fixture.repo.path()).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name());
        assert_eq!(
            names.filter(|it| it.eq_ignore_ascii_case("name")).count(),
            1
        );
        assert!(
            fs::read_dir(fixture.repo.path())
                .unwrap()
                .any(|it| it.unwrap().file_name() == "name")
        );
    }
}

#[tokio::test]
async fn an_update_goes_on_once_a_filter_works_again() {
    for filtered in ["a", "c", "e"] {
        let ours = format!("echo '{filtered} filter=big' > .gitattributes; echo ours > a");
        let fixture = Fixture::with(&ours, "for it in a b c d e; do echo theirs > $it; done");
        let sets = |name: &str, to: &str| {
            fixture
                .repo
                .git(&["config", &format!("filter.big.{name}"), to]);
        };
        sets("clean", "cat");
        sets("smudge", "false");
        sets("required", "true");
        let said = fixture.why().await;
        assert!(said.contains("external filter 'false' failed"), "{said}");
        assert_ne!(fixture.status(), "", "Git has written the others");
        assert_eq!(fixture.staged(), NOTHING);
        let said = fixture.why().await;
        assert!(said.contains("external filter 'false' failed"), "{said}");
        assert_eq!(fixture.staged(), NOTHING);
        sets("smudge", "cat");
        fixture.updated().await;
    }
}

/// What Git itself leaves then is the message of the next one.
#[tokio::test]
async fn an_update_goes_on_after_somebody_has_killed_git() {
    let fixture = Fixture::with(
        "echo 'c filter=big' > .gitattributes",
        "for it in a b c d; do echo theirs > $it; done",
    );
    let sets = |to: &str| fixture.repo.git(&["config", "filter.big.smudge", to]);
    sets("kill -9 $PPID");
    fixture.why().await;
    sets("cat");
    let said = fixture.why().await;
    assert!(said.contains("index.lock': File exists"), "{said}");
    fs::remove_file(fixture.path(".git/index.lock")).unwrap();

    // It was writing this one.
    fixture.repo.write("c", "the");
    assert_eq!(fixture.refused().await, ["c"]);
    assert_eq!(fixture.read("c"), "the");
    assert_eq!(fixture.staged(), NOTHING);
    fs::remove_file(fixture.path("c")).unwrap();
    fixture.updated().await;
}

/// The next one finds the index as nook has left it.
#[tokio::test]
async fn an_update_goes_on_after_nook_was_killed_between_the_index_and_git() {
    let fixture = Fixture::after(
        "true",
        "for it in code new z; do echo theirs > $it; done",
        "echo theirs > code; echo theirs > new; git add code new",
    );
    fixture.updated().await;
}

/// The file and the index are as they were, also for what the person has staged of other files.
#[tokio::test]
async fn what_the_person_has_changed_stays_in_the_way() {
    let theirs = "rm gone; for it in code new z; do echo theirs > $it; done";
    for (mine, in_the_way, staged) in [
        ("echo mine > z", "z", &["other"][..]),
        ("echo mine > z; rm code new", "z", &["other"]),
        (
            "echo mine > z; git add z; echo theirs > z",
            "code new z",
            &["other", "z"],
        ),
        (
            "git update-index --assume-unchanged z; echo mine > z",
            "z",
            &["other"],
        ),
    ] {
        let fixture = Fixture::after(
            "echo ours > gone; echo ours > z",
            theirs,
            &format!(
                "rm gone; echo theirs > code; echo theirs > new; echo staged > other; git add other; \
                 echo mine > other; {mine}"
            ),
        );
        let before = (fixture.status(), fixture.read("z"));
        let mut files = fixture.refused().await;
        files.sort_unstable();
        assert_eq!(files.join(" "), in_the_way, "{mine}");
        assert_eq!((fixture.status(), fixture.read("z")), before, "{mine}");
        assert_eq!(fixture.staged(), staged);
        assert_eq!(fixture.repo.git(&["show", ":other"]), "staged");
        assert_eq!(fixture.read("other"), "mine\n");
    }
}

#[tokio::test]
async fn what_the_person_has_staged_of_another_file_stays_staged() {
    let fixture = Fixture::after(
        "true",
        "echo theirs > code; echo theirs > new",
        "echo theirs > code; echo staged > other; git add other; echo mine > other",
    );
    assert_eq!(fixture.moves(LIMIT).await, None);
    assert_eq!(fixture.status(), "MM other");
    assert_eq!(fixture.repo.git(&["show", ":other"]), "staged");
}

/// Here, all that the person does is between two steps of nook.
#[tokio::test]
async fn what_the_person_does_meanwhile_is_theirs() {
    let halfway = || {
        Fixture::after(
            "echo ours > z",
            "for it in code new z; do echo theirs > $it; done",
            "echo theirs > code; echo theirs > new",
        )
    };
    let fixture = halfway();
    fixture.before_the_second("merge", "echo mine > code");
    assert_eq!(fixture.moves(LIMIT).await, None);
    assert_eq!(
        (fixture.main(), fixture.status()),
        (fixture.to.clone(), "M code".to_owned())
    );
    assert_eq!(fixture.read("code"), "mine\n");

    let fixture = halfway();
    fixture.before_the_second("merge", "echo mine > z");
    assert_eq!(fixture.refused().await, ["z"]);
    assert_eq!(
        (fixture.read("z").as_str(), fixture.staged()),
        ("mine\n", vec![])
    );

    let fixture = halfway();
    fixture.before_the_second(
        "merge",
        "echo staged > code; git add code; echo mine > code",
    );
    assert_eq!(fixture.refused().await, ["code"]);
    assert_eq!(fixture.repo.git(&["show", ":code"]), "staged");
    assert_eq!(fixture.read("code"), "mine\n");

    let fixture = halfway();
    fixture.before_the_second("read-tree", "git checkout -q -b mine");
    assert_eq!(
        fixture.why().await,
        "another branch has just been checked out"
    );
    assert_eq!(fixture.repo.git(&["rev-parse", "mine"]), fixture.from);
    assert_eq!(
        (fixture.read("code").as_str(), fixture.staged()),
        ("theirs\n", vec![])
    );

    // Too late for nook to see it. Git then moves that branch, which had the same commit.
    let fixture = halfway();
    fixture.before_the_second("merge", "git checkout -q -b mine");
    fixture.moves(LIMIT).await.unwrap();
    assert_eq!(
        (fixture.main(), fixture.status()),
        (fixture.from.clone(), String::new())
    );
}

/// A `git pull` between two steps of nook has the index for itself.
#[tokio::test]
async fn a_pull_of_the_person_meanwhile_stays_as_it_is() {
    let mut fixture = Fixture::after(
        "echo ours > z",
        "for it in code new z; do echo theirs > $it; done",
        "echo theirs > code; echo theirs > new",
    );
    fixture.does("git checkout -q -f theirs; echo newer > z; git commit -q -a -m newer");
    fixture.does("git checkout -q main; echo theirs > code; echo theirs > new");
    let newer = fixture.repo.git(&["rev-parse", "theirs"]);
    fixture.to = fixture.repo.git(&["rev-parse", "theirs~1"]);
    fixture.before_the_second("merge", "git merge -q --ff-only theirs");
    fixture.moves(LIMIT).await.unwrap();
    assert_eq!((fixture.main(), fixture.status()), (newer, String::new()));
}
