//! Whole runs are in `service/scheduler/follow/tests/take_in.rs` and
//! `service/scheduler/take_in_tests.rs`. See `docs/task-model.md#the-base-branch-before-the-gates`.

use nook_protocol::event::FileChange;
use nook_test_support::{FakeGitHub, TempHome, TestRepo, write_executable};

use super::*;
use crate::run::earlier::event::{Taken, UpdateConflict};
use crate::system::logging::logged;

fn changes(files: &[&str]) -> DiffSummary {
    let files = files.iter().map(|path| FileChange {
        path: (*path).to_owned(),
        is_new: false,
        added: Some(1),
        deleted: Some(0),
    });
    DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: files.collect(),
    }
}

#[test]
fn a_run_takes_the_base_branch_in_if_it_changed_something_that_goes_there() {
    let (some, none) = (changes(&["code"]), changes(&[]));
    for (is_on, changes, goes_into, expected) in [
        (true, &some, Target::NotYet, true),
        (true, &some, Target::Branch("main"), true),
        (true, &some, Target::Branch("release"), false),
        (true, &some, Target::Unknown, false),
        (true, &none, Target::NotYet, false),
        (false, &some, Target::NotYet, false),
    ] {
        let is_wanted = is_wanted(is_on, changes, goes_into, "main");
        assert_eq!(is_wanted, expected, "{is_on} {changes:?} {goes_into:?}");
    }
}

/// `main` has the file `code`, and the commit of task 1 adds `added` on top of that.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    start: String,
    commit: String,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        let start = repo.write("code", "base\n").commit("initial commit");
        FakeGitHub::new(home.path()).be_origin_of(&repo);
        let mut fixture = Self {
            home,
            repo,
            commit: String::new(),
            start,
        };
        fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
        fixture
    }

    fn on_github() -> (Self, FakeGitHub) {
        let fixture = Self::new();
        let github = FakeGitHub::at(fixture.home.path());
        (fixture, github)
    }

    fn pushed(&self) -> Look {
        let remote = self.home.path().join("github/app.git");
        let push = ["push", "-q", "--force", remote.to_str().unwrap(), "main"];
        self.git(&push);
        self.look()
    }

    fn on(&self, branch: &str, from: &str, file: &str, text: &str) -> String {
        self.repo.git(&["checkout", "-q", "-B", branch, from]);
        let commit = self.repo.write(file, text).commit(file);
        self.repo.git(&["checkout", "-q", "main"]);
        commit
    }

    fn on_main_of(&self, github: &FakeGitHub, file: &str, text: &str) -> String {
        let remote = github.repository();
        let remote = remote.to_str().unwrap();
        let clone = TestRepo::init(self.home.path().join("clone"));
        clone.git(&["pull", "-q", remote, "main"]);
        let commit = clone.write(file, text).commit("what others did");
        clone.git(&["push", "-q", remote, "HEAD:main"]);
        commit
    }

    fn look(&self) -> Look {
        let ssh = self.home.path().join("github/bin/ssh");
        let path = std::env::var("PATH").unwrap();
        let environment = [
            ("PATH", path.as_str()),
            ("GIT_SSH_COMMAND", ssh.to_str().unwrap()),
            ("GIT_SSH_VARIANT", "simple"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ];
        Look {
            repo: self.repo.path().join(".git"),
            environment: environment.into_iter().collect(),
            id: TaskId::new(1).unwrap(),
            base: "main".to_owned(),
            named: BTreeSet::new(),
            commit: self.commit.clone(),
            recorded: BuiltOn {
                start: self.start.clone(),
                of: Vec::new(),
                from_github: None,
            },
        }
    }

    fn git(&self, args: &[&str]) -> String {
        self.repo.git(args)
    }
}

fn found(look: &Look) -> Result<Option<Merged>, Error> {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_all().build().unwrap();
    let (over, is_over) = tokio::sync::oneshot::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(|| runtime.block_on(is_over));
        // Ends the thread, also after a panic.
        let _over = over;
        let _runtime = runtime.enter();
        let dir = TempHome::new();
        let newest = look.newest()?;
        newest.map_or(Ok(None), |newest| look.merge(newest, dir.path()))
    })
}

#[track_caller]
fn merged(look: &Look) -> Option<Update> {
    match found(look).unwrap() {
        Some(Merged::To(update)) => Some(update),
        Some(Merged::Nothing) | None => None,
        other => panic!("{other:?}"),
    }
}

async fn asked(look: Look) -> (Option<Update>, String) {
    let asks = spawn_blocking(move || logged(|| merged(&look)));
    asks.await.unwrap()
}

fn cut_off(fixture: &Fixture) {
    let ssh = fixture.home.path().join("github/bin/ssh");
    write_executable(&ssh, "#!/bin/sh\necho 'no route to host' >&2\nexit 255\n");
}

#[test]
fn the_merge_is_on_top_of_the_commit_of_the_task_and_nothing_has_it_yet() {
    let fixture = Fixture::new();
    assert_eq!(found(&fixture.look()).unwrap(), Some(Merged::Nothing));
    let main = fixture.on("main", "main", "new", "theirs\n");

    let update = merged(&fixture.pushed()).unwrap();

    assert_eq!(update.commit, fixture.commit);
    let show = ["show", "-s", "--format=%P %s", &update.merged];
    let parents = format!("{} {main}", fixture.commit);
    let expected = format!("{parents} Merge main for task 1");
    assert_eq!(fixture.git(&show), expected);
    assert_eq!(fixture.git(&["rev-parse", "nook/1"]), fixture.commit);
}

#[test]
fn nothing_is_taken_in_if_the_repository_is_not_from_github() {
    let fixture = Fixture::new();
    fixture.on("main", "main", "new", "theirs\n");
    let look = fixture.pushed();
    let remote = fixture.home.path().join("github/app.git");
    let elsewhere = ["remote", "set-url", "origin", remote.to_str().unwrap()];
    for change in [&elsewhere[..], &["remote", "remove", "origin"]] {
        assert!(merged(&look).is_some());
        fixture.git(change);
        assert_eq!(found(&look).unwrap(), None, "{change:?}");
        let _ = fixture.git(&["config", "remote.origin.url", FakeGitHub::URL]);
    }

    fixture.repo.write(".git/config", "[broken\n");
    let error = found(&look).unwrap_err().to_string();
    assert!(error.contains("remote get-url origin failed"), "{error}");
}

#[tokio::test]
async fn what_github_has_counts_and_not_the_branch_here() {
    let (fixture, github) = Fixture::on_github();
    fixture.on("main", "main", "hacked", "by the agent\n");
    let refs = fixture.git(&["for-each-ref"]);
    let nothing = (None, String::new());
    assert_eq!(asked(fixture.look()).await, nothing);

    let main = fixture.on_main_of(&github, "new", "theirs\n");
    let update = asked(fixture.look()).await.0.unwrap();

    assert_eq!(update.built_on.start, main);
    assert_eq!(update.built_on.from_github, Some(main));
    assert_eq!(update.base, Some("main".into()));
    let files = fixture.git(&["ls-tree", "--name-only", &update.merged]);
    assert_eq!(files, "added\ncode\nnew");
    assert_eq!(fixture.git(&["for-each-ref"]), refs);
}

#[tokio::test]
async fn if_github_does_not_answer_the_newest_commit_that_it_named_counts() {
    let (fixture, _github) = Fixture::on_github();
    let one = fixture.on("one", "main", "one", "1\n");
    let two = fixture.on("two", "one", "two", "2\n");
    let other = fixture.on("other", "main", "other", "x\n");
    fixture.on("main", "main", "local", "only here\n");
    cut_off(&fixture);
    let gone = "c0de".repeat(10);
    for (named, expected) in [
        (vec![], None),
        (vec![&gone], None),
        (vec![&fixture.start], None),
        (vec![&two, &fixture.start, &one, &gone], Some(&two)),
        (vec![&one, &other], None),
        (vec![&two, &one, &other], None),
    ] {
        let mut look = fixture.look();
        look.named = named.iter().map(|&commit| commit.clone()).collect();

        let (update, log) = asked(look).await;

        let start = update.as_ref().map(|update| &update.built_on.start);
        assert_eq!(start, expected, "{named:?}");
        let from_github = update.as_ref().map(|it| it.built_on.from_github.as_ref());
        assert_eq!(from_github, expected.map(Some), "{named:?}");
        let says = "could not ask GitHub about the base branch";
        assert_eq!(log.matches(says).count(), 1, "{log}");
        assert!(log.contains("no route to host"), "{log}");
    }

    let mut look = fixture.look();
    look.named = BTreeSet::from([fixture.start.clone()]);
    let found = spawn_blocking(move || found(&look)).await.unwrap();
    assert_eq!(found.unwrap(), None);
}

/// Returns what the agent had merged, and whether anybody knows that there is nothing newer.
fn taken_in(look: Look, worktree: &Path) -> (Option<BuiltOn>, bool) {
    let dir = TempHome::new();
    let git = TaskGit::open(worktree, dir.path().join("index")).unwrap();
    let newest = look.newest().unwrap().unwrap();
    let (look, found, merged) = look.take_in(&git, newest, dir.path()).unwrap();
    if let Some(found) = &found {
        assert_eq!(look.recorded, *found);
    }
    (found, matches!(merged.unwrap(), Some(Merged::Nothing)))
}

#[tokio::test]
async fn what_the_agent_merged_counts_as_the_start_also_if_github_does_not_answer() {
    for is_cut_off in [false, true] {
        let (mut fixture, github) = Fixture::on_github();
        let main = fixture.on_main_of(&github, "new", "theirs\n");
        let remote = github.repository();
        fixture.git(&["fetch", "-q", remote.to_str().unwrap(), "main"]);
        fixture.git(&["checkout", "-q", "nook/1"]);
        fixture.git(&["merge", "-q", "--no-edit", &main]);
        fixture.commit = fixture.repo.head();
        if is_cut_off {
            cut_off(&fixture);
        }
        let mut look = fixture.look();
        look.named = BTreeSet::from([main.clone()]);
        let worktree = fixture.repo.path().to_owned();

        let taken = spawn_blocking(move || taken_in(look, &worktree));

        let expected = BuiltOn {
            start: main.clone(),
            of: Vec::new(),
            from_github: Some(main),
        };
        assert_eq!(taken.await.unwrap(), (Some(expected), !is_cut_off));
    }
}

/// The base branch has no commit that has both the start and what others did.
#[tokio::test]
async fn a_start_that_github_does_not_have_stays_if_the_agent_merged_the_base_branch() {
    let (mut fixture, github) = Fixture::on_github();
    fixture.start = fixture.on("earlier", "main", "earlier", "not merged yet\n");
    fixture.on("nook/1", "earlier", "added", "mine\n");
    let main = fixture.on_main_of(&github, "new", "theirs\n");
    let remote = github.repository();
    fixture.git(&["fetch", "-q", remote.to_str().unwrap(), "main"]);
    fixture.git(&["checkout", "-q", "nook/1"]);
    fixture.git(&["merge", "-q", "--no-edit", &main]);
    fixture.commit = fixture.repo.head();
    let (look, worktree) = (fixture.look(), fixture.repo.path().to_owned());

    let taken = spawn_blocking(move || taken_in(look, &worktree));

    assert_eq!(taken.await.unwrap(), (None, true));
}

#[tokio::test]
async fn a_branch_that_github_does_not_have_is_no_answer() {
    let (fixture, _github) = Fixture::on_github();
    let look = Look {
        base: "release".to_owned(),
        ..fixture.look()
    };
    fixture.on("release", "main", "local", "only here\n");
    let (update, log) = asked(look).await;
    assert_eq!(update, None);
    assert!(log.contains("origin has no branch"), "{log}");
}

/// The merge would have the files of the base branch alone, without these commits.
#[tokio::test]
async fn commits_that_nobody_has_pushed_stay_in_the_task() {
    let (mut fixture, github) = Fixture::on_github();
    let main = fixture.on_main_of(&github, "new", "theirs\n");
    let unpushed = fixture.on("main", "main", "local", "only here\n");
    fixture.commit = fixture.on("nook/1", "main", "added", "mine\n");
    fixture.start = unpushed;
    assert_eq!(asked(fixture.look()).await.0, None);

    let squashed = fixture.on_main_of(&github, "local", "only here\n");
    let update = asked(fixture.look()).await.0.unwrap();
    assert_ne!(main, squashed);
    assert_eq!(update.built_on.from_github, Some(squashed));
    let files = fixture.git(&["ls-tree", "--name-only", &update.merged]);
    assert_eq!(files, "added\ncode\nlocal\nnew");
}

#[test]
fn a_conflict_names_the_base_branch_and_the_files() {
    let fixture = Fixture::new();
    let main = fixture.on("main", "main", "added", "theirs\n");
    let mut look = fixture.pushed();
    let of = vec![Taken {
        task: TaskId::new(5).unwrap(),
        commit: None,
    }];
    look.recorded.of.clone_from(&of);

    let found = found(&look).unwrap();

    let conflict = UpdateConflict {
        commit: fixture.commit.clone(),
        built_on: BuiltOn {
            start: main.clone(),
            of,
            from_github: Some(main),
        },
        files: vec!["added".to_owned()],
        base: Some("main".into()),
        left_in: None,
        not_asked: None,
    };
    let says = "the last changes of main conflict in added";
    assert_eq!(conflict.describe(), says);
    assert_eq!(found, Some(Merged::Conflict(conflict)));
}

#[tokio::test]
async fn any_known_conflict_stays_if_the_start_is_found_later() {
    use crate::records::store::fixture::{Fixture as Records, created};
    let fixture = Fixture::new();
    let git = TaskGit::open(fixture.repo.path(), fixture.home.path().join("index"));
    let git = Arc::new(git.unwrap());
    let diff = fixture.home.path().join("diff");
    let built_on = BuiltOn {
        start: fixture.start.clone(),
        of: Vec::new(),
        from_github: Some(fixture.start.clone()),
    };
    for base in [None, Some("main".into())] {
        let records = Records::new();
        let mut store = records.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let conflict = Box::new(UpdateConflict {
            commit: fixture.commit.clone(),
            built_on: built_on.clone(),
            files: vec!["code".to_owned()],
            base,
            left_in: None,
            not_asked: None,
        });
        let known = Event::UpdateConflicted(conflict.clone());
        store.record(id, known).unwrap();

        let found = (built_on.clone(), &*fixture.commit);
        let summary = compare_with(&mut store, id, &git, found, &diff).await;

        assert_eq!(summary.unwrap().base_commit, fixture.start);
        let task = store.task(id).unwrap();
        assert_eq!(task.update_conflict, Some(conflict));
    }
}

/// The cases are in `plain/tests.rs`.
#[test]
fn a_merge_that_needs_more_than_writing_files_is_left_out() {
    let mut fixture = Fixture::new();
    fixture.on("main", "main", ".gitattributes", "added filter=lfs\n");
    let error = found(&fixture.pushed()).unwrap_err().to_string();
    assert_eq!(error, "the merge changes a .gitattributes");

    fixture.start = fixture.repo.head();
    fixture.commit = fixture.on("nook/1", "main", "other", "mine\n");
    fixture.on("main", "main", "added", "theirs\n");
    let error = found(&fixture.pushed()).unwrap_err().to_string();
    let says = "the merge has \"added\", which needs the filter \"lfs\"";
    assert_eq!(error, says);
}

/// The move would end in the middle if the network does.
#[test]
fn a_partial_clone_has_the_files_of_the_merge_before_the_branch_moves() {
    let mut fixture = Fixture::new();
    let main = fixture.on("main", "main", "new", "theirs\n");
    let new = fixture.git(&["rev-parse", "main:new"]);
    let github = fixture.home.path().join("github");
    let remote = TestRepo::at(github.join("app.git"));
    for allowed in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
        remote.git(&["config", allowed, "true"]);
    }
    let push = ["push", "-q", remote.path().to_str().unwrap()];
    fixture.git(&[&push[..], &["main", "nook/1"]].concat());
    let clone = fixture.home.path().join("clone");
    let from = format!("file://{}", remote.path().display());
    let to = clone.to_str().unwrap();
    let args = ["clone", "-q", "--no-checkout", "--filter=blob:none"];
    fixture.git(&[&args[..], &[&from, to]].concat());
    fixture.repo = TestRepo::at(clone);
    fixture.repo.set_user();
    for (name, value) in [
        ("remote.origin.url", FakeGitHub::URL),
        ("core.sshCommand", github.join("bin/ssh").to_str().unwrap()),
        ("ssh.variant", "simple"),
    ] {
        fixture.git(&["config", name, value]);
    }
    let is_missing = |commit: &str| {
        let list = ["rev-list", "--objects", "--missing=print", "--no-walk"];
        let list = fixture.git(&[&list[..], &[commit]].concat());
        list.contains(&format!("?{new}"))
    };
    assert!(is_missing(&main));

    let update = merged(&fixture.look()).unwrap();

    assert!(!is_missing(&update.merged));
}

/// An agent can write in the Git directory. The configuration there is compared with the one before
/// the run, but attributes are not.
#[test]
fn only_the_base_branch_can_say_how_to_merge() {
    for is_selected in [false, true] {
        let mut fixture = Fixture::new();
        let ran = fixture.home.path().join("ran");
        let driver = format!("touch '{}'", ran.display());
        fixture.git(&["config", "merge.mine.driver", &driver]);
        let attributes = "added merge=mine\n";
        fixture.repo.write(".git/.gitattributes", attributes);
        if is_selected {
            fixture.on("main", "main", ".gitattributes", attributes);
        }
        fixture.start = fixture.on("local", "main", "added", "unpushed\n");
        fixture.commit = fixture.on("nook/1", "local", "code", "mine\n");
        fixture.on("main", "main", "added", "theirs\n");

        let found = found(&fixture.pushed()).unwrap();

        assert_eq!(ran.exists(), is_selected);
        // Only the driver can say that the base branch has the start.
        assert_eq!(found.is_some(), is_selected, "{found:?}");
    }
}
