use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use nook_test_support::{TempHome, TestRepo, isolate_git, kill_process_group, run_until_stopped};
use proptest::collection::{btree_map, vec};
use proptest::option;
use proptest::prelude::*;
use proptest::sample::{Index, select};

use super::*;
use crate::system::supervisor::Joining;
use crate::system::supervisor::git_group::in_group;

/// A repository with the files `code` and `mine`, and a commit on top that changes `code` and
/// adds `new`.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    old: String,
    newer: String,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let old = repo.write("code", "x\n").write("mine", "x\n").commit("old");
        let newer = repo.write("code", "newer\n").write("new", "newer\n");
        let newer = newer.commit("newer");
        repo.git(&["reset", "--quiet", "--hard", &old]);
        Self {
            home,
            repo,
            old,
            newer,
        }
    }

    fn open(&self) -> Result<TaskGit, Error> {
        TaskGit::open(self.repo.path(), self.home.path().join("index"))
    }

    fn in_git_dir(&self, name: &str) -> PathBuf {
        self.repo.path().join(".git").join(name)
    }

    fn status(&self) -> String {
        self.repo.git(&["status", "--porcelain"])
    }

    /// Moves the branch and the files, and not the index, as if the daemon ended there.
    fn move_without_index(&self) {
        // Nook puts the new index here first.
        let in_the_way = self.in_git_dir("nook-index");
        fs::create_dir(&in_the_way).unwrap();
        let error = self.open().unwrap().move_to(&self.newer).unwrap_err();
        assert!(error.to_string().contains("nook-index"), "{error}");
        fs::remove_dir(&in_the_way).unwrap();
        assert_eq!(self.repo.head(), self.newer);
        assert_eq!(self.status(), "MM code\nD  new\n?? new");
    }

    /// Notes a move to `newer`, which has `added` these files, as Nook does before it begins.
    fn note(&self, added: &[&str], mover: Option<Mover>) {
        let note = Note {
            old: self.old.clone(),
            new: self.newer.clone(),
            mover,
            added: { added.iter() }.map(|it| (it.into(), None)).collect(),
        };
        let git = self.open().unwrap();
        git.write_beside(NOTE, &note.content()).unwrap();
    }

    /// What Nook notes before Git begins to move the branch to `newer`, and what came of the move.
    fn noted(&self, args: &[&str]) -> (Vec<u8>, Result<(), Error>) {
        let mut noted = Vec::new();
        let with = |merge: Git| {
            noted = fs::read(self.in_git_dir(NOTE)).unwrap();
            merge.args(args)
        };
        let overwrites = !args.contains(&"--no-overwrite-ignore");
        let git = self.open().unwrap();
        let moved = git.move_with(with, overwrites, &self.newer);
        (noted, moved)
    }

    /// The error of the worktree, which cannot be opened. That changes nothing.
    #[track_caller]
    fn refused(&self) -> String {
        let all = || (self.files(), self.status(), self.repo.head());
        let before = all();
        let error = self.open().unwrap_err();
        assert!(matches!(error, Error::Refused { .. }), "{error}");
        assert_eq!(self.open().unwrap_err().to_string(), error.to_string());
        assert_eq!(all(), before);
        assert!(self.in_git_dir(NOTE).exists());
        error.to_string()
    }

    /// Fails if the worktree cannot be opened, or if something is left of the move then.
    #[track_caller]
    fn goes_on(&self) {
        self.open().unwrap();
        assert!(!self.in_git_dir(NOTE).exists());
        assert!(!self.in_git_dir(NEW_FILES).exists());
    }

    /// Runs `script` in the worktree, as a person does.
    #[track_caller]
    fn run(&self, script: &str) {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).current_dir(self.repo.path());
        // What Git asks for the message of a commit.
        isolate_git(&mut command).env("GIT_EDITOR", "echo kept >");
        let output = crate::system::spawn::output(&mut command).unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{script}: {said}");
    }

    /// Every file of the worktree with its text.
    fn files(&self) -> Vec<(PathBuf, String)> {
        let files = fs::read_dir(self.repo.path()).unwrap();
        let files = files.map(|file| file.unwrap().path());
        let files = files.filter(|file| file.is_file()).map(|file| {
            let text = fs::read_to_string(&file).unwrap();
            (PathBuf::from(file.file_name().unwrap()), text)
        });
        let mut files: Vec<_> = files.collect();
        files.sort();
        files
    }
}

#[test]
fn a_move_brings_the_index_of_the_worktree_along() {
    let fixture = Fixture::new();
    fixture.open().unwrap().move_to(&fixture.newer).unwrap();

    assert_eq!(fixture.repo.head(), fixture.newer);
    assert_eq!(fixture.status(), "");
    assert!(!fixture.in_git_dir(NOTE).exists());

    // What somebody stages now is not from before the move, also if it looks like that.
    fixture.repo.git(&["rm", "--quiet", "--cached", "new"]);
    fixture.open().unwrap();
    assert_eq!(fixture.status(), "D  new\n?? new");
}

#[test]
fn whoever_opens_the_worktree_after_a_move_without_the_index_brings_it_up_to_date() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    fixture.repo.write("mine", "mine\n").git(&["add", "mine"]);

    fixture.goes_on();

    assert_eq!(fixture.status(), "M  mine", "what is staged stays");
    assert!(!fixture.home.path().join("index.own").exists());

    // The daemon can also end between the index and the note.
    fixture.note(&[], None);
    fixture.goes_on();
    assert_eq!(fixture.status(), "M  mine");
}

#[test]
fn the_index_is_also_brought_up_to_date_after_a_commit_of_a_single_file() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    fixture.repo.set_user().write("mine", "mine\n");
    let commit = ["commit", "--quiet", "--message", "by a person", "mine"];
    fixture.repo.git(&commit);

    fixture.open().unwrap();

    assert_eq!(fixture.status(), "");
}

#[test]
fn a_worktree_whose_index_cannot_be_brought_up_to_date_is_not_opened() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    fixture.repo.write("code", "mine\n").git(&["add", "code"]);
    let index = fixture.in_git_dir("index");
    let before = fs::read(&index).unwrap();

    for _ in 0..2 {
        let error = fixture.open().unwrap_err().to_string();
        let says = "a commit in the worktree would take back what nook has merged into its branch";
        assert!(error.starts_with(says), "{error}");
        assert!(fs::read(&index).unwrap() == before);
    }

    // As the error says.
    fixture.repo.git(&["reset", "--quiet"]);
    fixture.open().unwrap();
    let staged = fixture.repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!((&*fixture.status(), &*staged), ("M code", ""));
}

/// Git writes nothing then, whatever else is in the worktree.
#[test]
fn a_move_that_git_refuses_leaves_no_note_and_says_why() {
    let fixture = Fixture::new();
    // The merge would overwrite this.
    fixture.repo.write("new", "mine\n").write("mine", "more\n");
    let files = fixture.files();

    let error = fixture.open().unwrap().move_to(&fixture.newer).unwrap_err();

    let error = error.to_string();
    assert!(error.contains("would be overwritten by merge"), "{error}");
    assert_eq!(fixture.repo.head(), fixture.old);
    assert_eq!(fixture.files(), files);
    assert!(!fixture.in_git_dir(NOTE).exists());
}

/// Somebody can change a file right before the move. If Git put that away, nobody would look for it.
#[test]
fn a_change_that_is_in_the_way_is_not_stashed() {
    let fixture = Fixture::new();
    fixture.repo.set_user();
    fixture.repo.git(&["config", "merge.autoStash", "true"]);
    fixture.repo.write("code", "mine\n");
    let files = fixture.files();

    let error = fixture.open().unwrap().move_to(&fixture.newer).unwrap_err();

    let error = error.to_string();
    assert!(error.contains("would be overwritten by merge"), "{error}");
    assert_eq!(fixture.files(), files);
    assert_eq!(fixture.repo.git(&["stash", "list"]), "");
    assert_eq!(fixture.repo.head(), fixture.old);
}

/// Git moves the branch last. The disk can also be full just then.
#[test]
fn files_that_git_wrote_before_it_could_not_move_the_branch_are_not_forgotten() {
    let fixture = Fixture::new();
    let lock = fixture.in_git_dir("refs/heads/main.lock");
    fs::write(&lock, "").unwrap();

    let error = fixture.open().unwrap().move_to(&fixture.newer).unwrap_err();

    assert!(error.to_string().contains("main.lock"), "{error}");
    fs::remove_file(&lock).unwrap();
    assert_eq!(fixture.repo.head(), fixture.old);
    let error = fixture.refused();
    let says = "among these:\n M code\n?? new\n";
    assert!(error.contains(says), "{error}");
}

/// No branch has the merge that the daemon was to move to, so Git removes it after some time.
#[test]
fn a_worktree_can_be_opened_after_the_commit_that_it_did_not_get_is_gone() {
    let mut fixture = Fixture::new();
    fixture.newer = "c0de".repeat(10);
    fixture.note(&["new"], None);
    fixture.goes_on();
}

#[test]
fn a_note_that_nook_did_not_write_to_its_end_says_nothing() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    let stale = fixture.status();
    let Fixture { old, newer, .. } = &fixture;
    for content in [
        "",
        &format!("{old}\0\0end"),
        &format!("{old} \0\0end"),
        &format!(" {newer}\0\0end"),
        &format!("{old} {newer}"),
        // The path goes on after the line break.
        &format!("{old} {newer}\0\0\0new\n"),
        &format!("--help {newer}\0\0end"),
        &format!("{old} HEAD\0\0end"),
        &format!("{old} {newer} \u{e9}\0\0end"),
    ] {
        fs::write(fixture.in_git_dir(NOTE), content).unwrap();
        fixture.goes_on();
        assert_eq!(fixture.status(), stale, "{content:?}");
    }
}

/// Any name that a file can have. Many have a part of what is around it in a note.
fn path() -> impl Strategy<Value = PathBuf> {
    let of_a_note = select(vec!["\n", "end", " ", "1 2 3"]);
    let part = prop_oneof![
        of_a_note.prop_map(|part| part.as_bytes().to_vec()),
        vec(1..=u8::MAX, 1..3),
    ];
    vec(part, 1..4).prop_map(|parts| OsString::from_vec(parts.concat()).into())
}

prop_compose! {
    fn note()(
        [old, new] in ["[0-9a-f]{1,3}", "[0-9a-f]{1,3}"],
        mover in option::of((any::<u32>(), "[0-9A-F-]{1,3}", option::of("[A-Z0-9: ]{1,3}"))),
        added in btree_map(path(), option::of(any::<Written>()), 0..3),
    ) -> Note {
        let mover = mover.map(|(group, boot, started)| Mover { group, boot, started });
        Note { old, new, mover, added }
    }
}

proptest! {
    #[test]
    fn a_note_is_read_as_it_was_written_and_only_if_it_is_whole(
        note in note(),
        at in any::<Index>(),
        other in vec(any::<u8>(), 0..5),
    ) {
        let mut content = note.content();
        for cut in 0..content.len() {
            prop_assert_eq!(Note::read(&content[..cut]), None);
        }
        prop_assert_eq!(Note::read(&content), Some(note));
        // An agent can write anything there, and that must not stop the daemon.
        content.splice(at.index(content.len()).., other);
        Note::read(&content);
    }
}

#[test]
fn a_branch_does_not_move_if_nobody_could_tell_later() {
    let fixture = Fixture::new();
    let git = fixture.open().unwrap();
    let note = fixture.in_git_dir(NOTE);
    fs::create_dir(&note).unwrap();
    let error = git.move_to(&fixture.newer).unwrap_err().to_string();
    assert!(error.contains(NOTE), "{error}");
    assert_eq!(fixture.repo.head(), fixture.old);
    fs::remove_dir(&note).unwrap();

    // A link that an agent left is not followed.
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::write(&elsewhere, "precious\n").unwrap();
    symlink(&elsewhere, &note).unwrap();
    git.move_to(&fixture.newer).unwrap();
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "precious\n");
    assert!(fs::symlink_metadata(&note).is_err());
}

#[test]
fn an_ignored_file_is_overwritten_only_by_a_move_that_may_do_that() {
    let fixture = Fixture::new();
    fixture.repo.write(".git/info/exclude", "new\n");
    fixture.repo.write("new", "mine\n");
    let new = || fs::read_to_string(fixture.repo.path().join("new")).unwrap();
    let git = fixture.open().unwrap();

    let error = git.move_beside_ignored(&fixture.newer).unwrap_err();
    assert!(error.to_string().contains("new"), "{error}");
    assert_eq!(
        (fixture.repo.head(), new()),
        (fixture.old.clone(), "mine\n".to_owned())
    );

    git.move_to(&fixture.newer).unwrap();
    assert_eq!(
        (fixture.repo.head(), new()),
        (fixture.newer.clone(), "newer\n".to_owned())
    );
}

/// A filter could hang, and only the files of the commit were looked at for one.
#[test]
fn a_move_that_may_not_overwrite_what_is_ignored_runs_no_filter_of_an_ignored_file() {
    let fixture = Fixture::new();
    let ran = fixture.home.path().join("ran");
    let filter = format!("touch '{}'; cat", ran.display());
    fixture.repo.git(&["config", "filter.mine.smudge", &filter]);
    fixture.repo.write(".git/info/exclude", ".gitattributes\n");
    fixture.repo.write(".gitattributes", "new filter=mine\n");

    let git = fixture.open().unwrap();
    git.move_beside_ignored(&fixture.newer).unwrap();

    assert!(!ran.exists());
    assert_eq!(fixture.repo.head(), fixture.newer);
    assert_eq!(fixture.status(), "");
    assert!(!fixture.in_git_dir(NOTE).exists());
}

/// Git leaves it if it is killed while it writes the index, and then refuses to write another one.
#[test]
fn the_lock_of_an_index_that_git_never_finished_is_removed() {
    let fixture = Fixture::new();
    fs::write(fixture.home.path().join("index.lock"), "").unwrap();
    fixture.open().unwrap().move_to(&fixture.newer).unwrap();
    assert_eq!(fixture.repo.head(), fixture.newer);
}

/// Somebody else has deleted it, and no other one is made of nothing.
#[test]
fn an_index_that_is_gone_is_not_brought_up_to_date() {
    let fixture = Fixture::new();
    fixture.move_without_index();
    let index = fixture.in_git_dir("index");
    fs::remove_file(&index).unwrap();
    fixture.goes_on();
    assert!(!Path::new(&index).exists());
}

/// The daemon was killed before Git wrote a file, or a person has cleaned up or committed all of it.
#[test]
fn a_worktree_that_is_as_its_commit_goes_on() {
    type Does = fn(&Fixture);
    let cases: [(&str, Does); 5] = [
        ("nothing", |_| {}),
        // Nook copies some, and none of them is from the merge.
        ("another new file", |fixture| {
            fixture.repo.write("other", "mine\n");
        }),
        ("a new directory in the place of a file", |fixture| {
            fixture.repo.write("new/of/mine", "mine\n");
        }),
        ("cleaned up", |fixture| {
            fixture
                .repo
                .write("code", "newer\n")
                .write("new", "newer\n");
            fixture.refused();
            fixture.run("git reset --hard && git clean -f");
        }),
        ("committed", |fixture| {
            fixture
                .repo
                .write("code", "newer\n")
                .write("new", "newer\n");
            fixture.refused();
            fixture.run("git add . && git commit");
        }),
    ];
    for (what, does) in cases {
        let fixture = Fixture::new();
        fixture.repo.set_user();
        fixture.note(&["new"], None);
        does(&fixture);
        let (status, head) = (fixture.status(), fixture.repo.head());
        fixture.open().unwrap_or_else(|why| panic!("{what}: {why}"));
        assert!(!fixture.in_git_dir(NOTE).exists(), "{what}");
        assert_eq!((fixture.status(), fixture.repo.head()), (status, head));
    }
}

/// Each file that Git writes can be the last one. What a person has changed is no other case.
#[test]
fn one_file_that_differs_is_enough_to_refuse_the_worktree() {
    for (file, text, says) in [
        ("code", Some("newer\n"), " M code"),
        // Git deletes it before it writes it.
        ("code", None, " D code"),
        ("new", Some("newer\n"), "?? new"),
        ("mine", Some("by a person\n"), " M mine"),
    ] {
        let fixture = Fixture::new();
        fixture.note(&["new"], None);
        match text {
            Some(text) => fixture.repo.write(file, text),
            None => fixture.repo.delete(file),
        };
        let error = fixture.refused();
        assert!(
            error.contains(&format!("among these:\n{says}\n")),
            "{error}"
        );
    }
}

/// The rest would be taken for the work of the task.
#[test]
fn a_commit_of_only_some_of_the_files_does_not_end_it() {
    let fixture = Fixture::new();
    fixture.repo.set_user();
    fixture.repo.write(".git/info/exclude", "new\n");
    fixture.note(&["new"], None);
    fixture
        .repo
        .write("code", "newer\n")
        .write("new", "newer\n");
    fixture.run("git commit code");

    let error = fixture.refused();
    assert!(error.contains("among these:\n?? new\nLook"), "{error}");

    // It is not one of the new files anymore.
    fixture.run("git add --force new && git commit new && rm new");
    let error = fixture.refused();
    assert!(error.contains("among these:\n D new\nLook"), "{error}");
}

/// The daemon can be killed after the note and before Git refuses the move because of an ignored
/// file. That can have a password, so nobody may be told to delete or to commit it.
#[test]
fn a_file_that_was_there_before_the_move_does_not_count_unless_git_may_have_written_it() {
    for overwrites in [false, true] {
        let fixture = Fixture::new();
        fixture.repo.write(".git/info/exclude", "new\n");
        fixture.repo.write("new", "secret\n");
        let args: &[_] = if overwrites {
            // Git has not begun then either.
            &["--no-such-option"]
        } else {
            &["--no-overwrite-ignore"]
        };
        let (noted, moved) = fixture.noted(args);
        moved.unwrap_err();
        let begun = || fs::write(fixture.in_git_dir(NOTE), &noted).unwrap();

        begun();
        fixture.goes_on();
        begun();
        fixture.repo.write("code", "newer\n");
        let error = fixture.refused();
        assert!(error.contains("among these:\n M code\nLook"), "{error}");
        assert!(!error.contains("new'"), "{error}");
        let nothing_new = "git reset --hard\nto keep all of it: git commit --all\n";
        assert!(error.contains(nothing_new), "{error}");
        fixture.repo.write("code", "x\n");
        fixture.goes_on();
        let new = || fs::read_to_string(fixture.repo.path().join("new")).unwrap();
        assert_eq!(new(), "secret\n");

        // It has changed since. That can be Git, if it may do that.
        begun();
        fixture.repo.write("new", "another\n");
        if overwrites {
            let error = fixture.refused();
            assert!(error.contains("among these:\n?? new\nLook"), "{error}");
        } else {
            fixture.goes_on();
        }
        assert_eq!(new(), "another\n");
    }
}

#[test]
fn an_ignored_file_that_git_has_overwritten_is_from_the_move() {
    let fixture = Fixture::new();
    fixture.repo.write(".git/info/exclude", "new\n");
    fixture.repo.write("new", "mine\n");
    // Git cannot move the branch after it has written the files.
    let lock = fixture.in_git_dir("refs/heads/main.lock");
    fs::write(&lock, "").unwrap();
    fixture.open().unwrap().move_to(&fixture.newer).unwrap_err();
    fs::remove_file(&lock).unwrap();

    let error = fixture.refused();

    let says = "among these:\n M code\n?? new\nLook";
    assert!(error.contains(says), "{error}");
}

/// Both commands are used as the error has them.
#[test]
fn a_person_can_give_up_or_keep_what_an_interrupted_move_left() {
    let many: Vec<_> = (0..=MAX_LISTED).map(|it| format!("new {it}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    let cases: [(&[&str], &str, &str); 7] = [
        (&["new"], "", "?? new"),
        (&["new"], "new\n", "?? new"),
        (&["-f", "it's $HOME", ":!x"], "", "?? it's $HOME"),
        (&["two\nlines", ":!x", "new"], "", "?? two?lines"),
        (&many, "new*\n", "and 2 more"),
        // With `code`, that is as many as fit.
        (&many[..MAX_LISTED - 1], "", "?? new 8\nLook"),
        // Git shows `crlf` as changed with it, which nobody has touched.
        (&[".gitattributes", "new"], "", "?? .gitattributes"),
    ];
    for (added, ignored, says) in cases {
        for way in ["to give all of it up: ", "to keep all of it: "] {
            let mut fixture = Fixture::new();
            let repo = &fixture.repo;
            repo.set_user().write("crlf", "x\r\n");
            repo.git(&["config", "core.autocrlf", "false"]);
            fixture.old = repo.commit("crlf");
            repo.write("code", "newer\n");
            for file in added {
                repo.write(file, "* text\n");
            }
            // One that Git had not written yet.
            fixture.newer = repo.write("not there", "newer\n").commit("newer");
            repo.git(&["reset", "--quiet", "--hard", &fixture.old]);
            repo.write(".git/info/exclude", ignored);
            let before = fixture.files();
            // No branch has it, so Git removes it after some time.
            fixture.newer = "c0de".repeat(10);
            let all = [added, &["not there"]].concat();
            fixture.note(&all, None);
            repo.write("code", "newer\n");
            for file in added {
                repo.write(file, "* text\n");
            }
            let half = fixture.files();

            let error = fixture.refused();
            assert!(error.contains(says), "{error}");
            assert!(!error.contains("crlf"), "{error}");
            let commands = error.lines().find_map(|line| line.strip_prefix(way));
            fixture.run(commands.unwrap());

            fixture.goes_on();
            let kept = way.contains("keep");
            assert_eq!(fixture.files(), if kept { half } else { before });
            assert_eq!(fixture.repo.head() != fixture.old, kept);
            let status = ["status", "--porcelain", "--ignored"];
            assert_eq!(fixture.repo.git(&status), "", "{way}{added:?}");
        }
    }
}

/// It stays so whatever the person does, except for a commit that stores it in another way.
#[test]
fn a_file_that_git_shows_as_changed_and_nobody_has_touched_does_not_keep_the_task_waiting() {
    let mut fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.git(&["config", "core.autocrlf", "false"]);
    let crlf = repo.path().join("crlf");
    repo.write("crlf", "x\r\n");
    // Otherwise the next commit reads the file again, because it can have changed in the same
    // second, and stores it as a text.
    let file = fs::File::options().write(true).open(&crlf).unwrap();
    file.set_modified(UNIX_EPOCH).unwrap();
    repo.commit("crlf");
    fixture.old = repo.write(".gitattributes", "* text\n").commit("text");
    // No branch has it, so Git removes it after some time.
    fixture.newer = "c0de".repeat(10);
    let mode = |mode| fs::set_permissions(&crlf, fs::Permissions::from_mode(mode)).unwrap();

    fixture.note(&[], None);
    fixture.repo.write("code", "newer\n");
    let error = fixture.refused();
    assert!(error.contains("among these:\n M code\nLook"), "{error}");
    fixture.repo.git(&["reset", "--quiet", "--hard"]);
    fixture.goes_on();

    // It can be from the move after all.
    fixture.note(&[], None);
    mode(0o755);
    let error = fixture.refused();
    assert!(error.contains("among these:\n M crlf\nLook"), "{error}");
    mode(0o644);
    fixture.repo.write("crlf", "newer\r\n");
    let error = fixture.refused();
    assert!(error.contains("among these:\n M crlf\nLook"), "{error}");
    fixture.repo.write("crlf", "x\r\n");
    fixture.goes_on();
}

/// The commands would read an old one, or none.
#[test]
fn a_list_of_new_files_that_cannot_be_written_is_no_reason_to_go_on() {
    let fixture = Fixture::new();
    fixture.note(&["two\nlines"], None);
    fixture.repo.write("two\nlines", "newer\n");
    let list = fixture.in_git_dir(NEW_FILES);
    fs::create_dir(&list).unwrap();
    let error = fixture.open().unwrap_err().to_string();
    assert!(error.contains(NEW_FILES), "{error}");
    fs::remove_dir(&list).unwrap();
    let error = fixture.refused();
    assert!(error.contains("?? two?lines"), "{error}");
}

/// Git takes brackets for a pattern otherwise.
#[test]
fn who_keeps_the_new_files_adds_no_ignored_one() {
    let fixture = Fixture::new();
    fixture.repo.set_user();
    fixture.repo.write(".git/info/exclude", "i\n");
    fixture.note(&["[id]"], None);
    fixture.repo.write("i", "secret\n").write("[id]", "newer\n");

    let error = fixture.refused();
    let way = "to keep all of it: ";
    let commands = error.lines().find_map(|line| line.strip_prefix(way));
    fixture.run(commands.unwrap());

    fixture.goes_on();
    assert_eq!(fixture.repo.git(&["ls-files"]), "[id]\ncode\nmine");
}

/// It would go on to write files beside whoever works there.
#[test]
fn a_worktree_waits_for_a_git_that_may_still_write() {
    let fixture = Fixture::new();
    let mut writes = Command::new("/bin/sh");
    writes.args(["-c", &format!("exec {}", run_until_stopped())]);
    let mut writes = crate::system::spawn::spawn_blocking(writes.process_group(0)).unwrap();
    let (group, boot) = (writes.id(), this_boot().unwrap());
    let begun = |boot: &str, started: Option<&str>| {
        let mover = Mover {
            group,
            boot: boot.to_owned(),
            started: started.map(str::to_owned),
        };
        fixture.note(&[], Some(mover));
    };
    let started = started_now(group).unwrap();

    begun("another boot", Some(&started));
    fixture.goes_on();
    // Another program has got the ID since.
    begun(&boot, Some("long ago"));
    fixture.goes_on();
    let errors = [Some(&*started), None].map(|started| {
        begun(&boot, started);
        let error = fixture.open().unwrap_err();
        fs::remove_file(fixture.in_git_dir(NOTE)).unwrap();
        error
    });
    begun(&boot, Some(&started));

    kill_process_group(group);
    writes.wait().unwrap();
    for error in errors {
        assert!(error.to_string().contains("may still run"), "{error}");
        // A person has nothing to decide.
        assert!(!matches!(error, Error::Refused { .. }), "{error}");
    }
    fixture.goes_on();
}

#[test]
fn the_note_names_the_process_group_of_git_and_when_that_started() {
    let fixture = Fixture::new();
    let mut leader = Command::new("/bin/sh");
    leader.args(["-c", &format!("exec {}", run_until_stopped())]);
    let mut leader = crate::system::spawn::spawn_blocking(leader.process_group(0)).unwrap();
    let group = leader.id();
    let started = started_now(group);
    let joins = (Joining::of(group), group);
    let (noted, result) = in_group(joins, fixture.home.path(), || fixture.noted(&[]));
    kill_process_group(group);
    leader.wait().unwrap();
    result.unwrap();
    assert!(started.is_some());
    let mover = Mover {
        group,
        boot: boot_id().unwrap(),
        started,
    };
    assert_eq!(Note::read(&noted).unwrap().mover, Some(mover));
}
