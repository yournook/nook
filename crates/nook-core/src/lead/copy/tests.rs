//! What becomes of the private copy of a lead, also after a daemon that was killed.
//!
//! Each step reads the record from the disk, as a new daemon does. The state that a killed one
//! leaves is made by hand.

mod changed;
mod killed;
mod update;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use nook_test_support::{TempHome, TestRepo, git as run_git};

use super::*;

/// The conversation that gets the changes.
const CONVERSATION: u32 = 1;

/// Changes something in the directory of the lead.
type Step = fn(&Fixture);

struct Fixture {
    home: TempHome,
    nook: NookDir,
    lead: LeadKey,
    project: ProjectName,
    repo: TestRepo,
    environment: Environment,
    /// The first commit, and one that changes, deletes, and adds a file.
    one: String,
    two: String,
}

impl Fixture {
    /// A project with two commits, and no lead yet.
    fn new() -> Self {
        let mut fixture = Self::empty();
        let repo = &fixture.repo;
        repo.write(".gitignore", "ignored\nbuild/\n");
        repo.write("readme", "one\n").write("src/main", "main\n");
        repo.write("gone/last", "last\n");
        symlink("readme", repo.path().join("link")).unwrap();
        fixture.one = repo.commit("one");
        repo.write("readme", "two\n").delete("gone/last");
        repo.write("new/file", "new\n");
        fixture.two = repo.commit("two");
        fixture
    }

    /// A project without a commit.
    fn empty() -> Self {
        let home = TempHome::new();
        let at = |name: &str| home.path().join(name).into_os_string();
        let variables = [
            ("PATH", std::env::var_os("PATH").unwrap()),
            ("HOME", home.path().into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_CONFIG_GLOBAL", at("gitconfig")),
        ];
        Self {
            nook: NookDir::new(home.nook_dir()),
            lead: LeadKey::Project("app".parse().unwrap()),
            project: "app".parse().unwrap(),
            repo: TestRepo::init(home.path().join("repo")),
            environment: variables.into_iter().collect(),
            one: String::new(),
            two: String::new(),
            home,
        }
    }

    /// One whose lead has read the first commit.
    fn at_one() -> Self {
        let fixture = Self::new();
        let settled = fixture.settle(Some(&fixture.one)).unwrap();
        assert_eq!(settled, fixture.quiet(&fixture.one));
        fixture
    }

    fn copy(&self) -> PrivateCopy<'_> {
        PrivateCopy {
            nook: &self.nook,
            lead: &self.lead,
            project: &self.project,
            environment: &self.environment,
        }
    }

    /// The path `name` in the copy.
    fn at(&self, name: &str) -> PathBuf {
        self.nook.lead_copy(&self.lead, &self.project).join(name)
    }

    /// The path `name` in the directory of the lead.
    fn of_lead(&self, name: &str) -> PathBuf {
        self.nook.lead(&self.lead).join(name)
    }

    /// The path `name` in Nook's own Git directory of the copy.
    fn of_git(&self, name: &str) -> PathBuf {
        self.nook.lead_git(&self.lead, &self.project).join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.at(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// What Git prints in `dir` for the lead, or for whoever else trusts what is there. It has the
    /// settings of the person, and nothing of Nook. `None` if it fails.
    fn trusting_git(&self, dir: &Path, args: &[&str]) -> Option<String> {
        let mut git = std::process::Command::new("git");
        self.environment.apply_alone(&mut git);
        let output = crate::spawn::output(git.arg("-C").arg(dir).args(args)).unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        output.status.success().then_some(printed)
    }

    fn record(&self) -> Record {
        Record::read(&self.nook.lead_record(&self.lead)).unwrap()
    }

    /// What the record says of the copy.
    fn state(&self) -> Option<State> {
        self.record().state(&self.project).cloned()
    }

    /// Lets the record say what a killed daemon had written.
    fn killed_at(&self, state: State) {
        let mut record = self.record();
        self.copy().note(&mut record, Some(state)).unwrap();
    }

    fn settle(&self, to: Option<&str>) -> Result<Settled, Error> {
        let repo = self.repo.path();
        let mut record = self.record();
        let settled = self.copy().settle(&mut record, CONVERSATION, repo, to);
        // What is in memory never says something else than the file.
        assert_eq!(record.copies, self.record().copies);
        settled
    }

    fn remove(&self) -> Result<Vec<Change>, Error> {
        self.copy().remove(&mut self.record(), CONVERSATION)
    }

    fn changes(&self) -> Vec<Change> {
        super::changes(&self.nook, &self.lead, CONVERSATION).unwrap()
    }

    /// What [`settle`](Self::settle) returns if nobody has to hear of anything.
    #[expect(clippy::unused_self, reason = "it reads like the other ones")]
    fn quiet(&self, commit: &str) -> Settled {
        Settled {
            commit: Some(commit.to_owned()),
            ..Settled::default()
        }
    }

    /// Settles the copy as it is, and returns the one change that this has caught. The copy has to
    /// be at `commit` then.
    #[track_caller]
    fn catch(&self, commit: &str) -> Change {
        let mut settled = self.settle(None).unwrap();
        self.assert_at(commit);
        assert_eq!(settled.commit.as_deref(), Some(commit));
        assert_eq!(settled.said, Vec::<String>::new());
        assert_eq!(settled.caught.len(), 1, "{settled:?}");
        settled.caught.remove(0)
    }

    /// Fails unless the copy has the files of `commit` and nothing else, for Nook, for the Git of
    /// the lead, and on the disk.
    #[track_caller]
    fn assert_at(&self, commit: &str) {
        let settled = self.settle(None).unwrap();
        assert_eq!(settled, self.quiet(commit), "another look finds nothing");
        let copy = self.at("");
        assert_eq!(run_git(&copy, &["rev-parse", "HEAD"]), commit);
        let all = ["status", "--porcelain", "--ignored", "-uall"];
        assert_eq!(run_git(&copy, &all), "");
        let names = run_git(
            self.repo.path(),
            &["ls-tree", "-r", "--name-only", "--full-tree", commit],
        );
        let names: Vec<_> = names.lines().map(str::to_owned).collect();
        let there: Vec<_> = tree(&copy).into_keys().collect();
        assert_eq!(there, names);
    }
}

/// Everything below `dir` except for its `.git`, with what is in the files. A link is its target.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(next) = dirs.pop() {
        for entry in fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(dir).unwrap().to_str().unwrap().to_owned();
            let kind = path.symlink_metadata().unwrap().file_type();
            if name == ".git" {
                continue;
            }
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_symlink() {
                let target = fs::read_link(&path).unwrap().into_os_string();
                files.insert(name, target.into_encoded_bytes());
            } else {
                files.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    files
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap()
}

/// Lets Git find the repository in the directory `files` of a change again, as a person can.
fn unhide(files: &Path) {
    let git = files.join(".git");
    fs::rename(files.join(".git.kept"), &git).unwrap();
    fs::rename(git.join("HEAD.kept"), git.join("HEAD")).unwrap();
}

/// Makes `file` older than every index, so that Git sees that its time is another one.
fn put_back(file: &Path) {
    let opened = fs::File::options().write(true).open(file).unwrap();
    opened.set_modified(std::time::UNIX_EPOCH).unwrap();
}

#[test]
fn the_first_talk_makes_the_copy_and_leaves_the_repository_as_it_was() {
    let fixture = Fixture::new();
    let repo = fixture.repo.path();
    // The person works on another branch, and has something that is not committed.
    fixture.repo.git(&["switch", "--quiet", "--create", "mine"]);
    fixture.repo.write("readme", "not committed\n");
    let git_dir = || {
        let mut files = tree(&repo.join(".git"));
        // Only what this test looks with can write it.
        files.remove("index");
        files
    };
    let seen = || {
        let status = fixture.repo.git(&["status", "--porcelain"]);
        (status, tree(repo), git_dir())
    };
    let before = seen();

    assert_eq!(fixture.settle(None).unwrap(), Settled::default());
    assert_eq!(fixture.remove().unwrap(), []);
    assert!(!fixture.nook.root().exists(), "nobody has talked yet");

    let settled = fixture.settle(Some(&fixture.one)).unwrap();
    assert_eq!(settled, fixture.quiet(&fixture.one));
    fixture.assert_at(&fixture.one);
    assert_eq!(read(fixture.at("readme")), "one\n");
    assert_eq!(seen(), before);

    // The lead sees the history, and no branch of the person.
    let copy = fixture.at("");
    assert_eq!(run_git(&copy, &["log", "--format=%H"]), fixture.one);
    assert_eq!(run_git(&copy, &["for-each-ref"]), "");
    assert_eq!(run_git(&copy, &["remote"]), "");
    let mode = fixture.nook.lead(&fixture.lead).metadata().unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o700);
}

#[test]
fn the_files_are_as_in_the_commit_whatever_git_is_to_convert() {
    let fixture = Fixture::empty();
    let text = "$Id$\nx\n";
    fixture.repo.write("a.txt", text).commit("a file");
    let attributes = "*.txt text eol=crlf ident working-tree-encoding=UTF-16LE\n";
    fixture.repo.write(".gitattributes", attributes);
    fixture.repo.git(&["add", ".gitattributes"]);
    let message = ["commit", "--quiet", "--message=its attributes"];
    fixture.repo.git(&message);
    let commit = fixture.repo.head();
    fixture.settle(Some(&commit)).unwrap();
    assert_eq!(read(fixture.at("a.txt")), text);
    // Git has to read it again.
    fixture.write("a.txt", text);
    put_back(&fixture.at("a.txt"));
    fixture.assert_at(&commit);
}

#[test]
fn a_repository_of_any_kind_lends_its_objects() {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    let url = format!("file://{}", fixture.repo.path().display());
    // Git reads these characters in another way where it borrows objects.
    let strange = home.join("#a \"strange\"\n\\name");
    let strange = strange.to_str().unwrap();
    let sha256 = home.join("sha256");
    fs::create_dir(&sha256).unwrap();
    run_git(&sha256, &["init", "--quiet", "--object-format=sha256"]);
    fs::write(sha256.join("a"), "a\n").unwrap();
    run_git(&sha256, &["add", "a"]);
    run_git(&sha256, &["commit", "--quiet", "--message=one"]);
    run_git(home, &["clone", "--quiet", "--depth=1", &url, "shallow"]);
    run_git(home, &["clone", "--quiet", &url, strange]);
    let worktree = home.join("worktree");
    let add = ["worktree", "add", "--quiet", "--detach"];
    fixture
        .repo
        .git(&[&add[..], &[worktree.to_str().unwrap()]].concat());

    let shallow = home.join("shallow");
    // Nook borrows from its own directory too.
    let nook = NookDir::new(home.join("\"nook\":\n\\name"));
    for (index, repo) in [&shallow, Path::new(strange), &sha256, &worktree]
        .into_iter()
        .enumerate()
    {
        let project: ProjectName = format!("app-{index}").parse().unwrap();
        let lead = LeadKey::Project(project.clone());
        let copy = PrivateCopy {
            nook: &nook,
            lead: &lead,
            project: &project,
            environment: &fixture.environment,
        };
        let commit = run_git(repo, &["rev-parse", "HEAD"]);
        let settled = copy.settle(&mut Record::default(), 1, repo, Some(&commit));
        assert_eq!(settled.unwrap(), fixture.quiet(&commit), "{repo:?}");
        let copy = nook.lead_copy(&lead, &project);
        let log = ["log", "--format=%H"];
        assert_eq!(run_git(&copy, &log), run_git(repo, &log), "{repo:?}");
        assert_eq!(run_git(&copy, &["status", "--porcelain"]), "", "{repo:?}");
    }
}

/// Git has settings for what counts as a change and for how it makes a repository.
#[test]
fn settings_of_the_person_change_nothing() {
    let fixture = Fixture::new();
    let settings = "[core]\n\ttrustctime = false\n\tcheckStat = minimal\n\tsplitIndex = true\n\
                    \tignoreStat = true\n\
                    \tfileMode = false\n\tautocrlf = true\n\
                    [init]\n\tdefaultRefFormat = reftable\n\ttemplateDir = ~/template\n";
    fs::write(fixture.home.path().join("gitconfig"), settings).unwrap();
    let hooks = fixture.home.path().join("template/hooks");
    fs::create_dir_all(&hooks).unwrap();
    fs::write(hooks.join("a-hook"), "").unwrap();
    fixture.settle(Some(&fixture.one)).unwrap();
    assert!(!fixture.at(".git/hooks").exists());
    fixture.assert_at(&fixture.one);

    // A file of the same length whose time was put back. Git compares the seconds of the other
    // time, and takes nothing for unchanged that is as new as its index.
    let file = fixture.at("readme");
    put_back(&file);
    fixture.assert_at(&fixture.one);
    let wait = nook_test_support::wait_for_a_new_second();
    let mut shell = std::process::Command::new("sh");
    let waited = crate::spawn::output(shell.args(["-c", &wait])).unwrap();
    assert!(waited.status.success());
    fs::write(&file, "One\n").unwrap();
    put_back(&file);
    assert_eq!(fixture.catch(&fixture.one).paths, ["readme"]);
}

#[test]
fn a_link_in_the_place_of_a_directory_of_nook_is_refused() {
    let fixture = Fixture::at_one();
    let person = fixture.home.path().join("person");
    let changes = changes_of(&fixture);
    fs::create_dir_all(changes.parent().unwrap()).unwrap();
    // The directories above a copy are such places too.
    for place in [
        fixture.at(""),
        fixture.of_git(""),
        fixture.of_lead("copies"),
        fixture.of_lead("git"),
        changes,
    ] {
        // Without the slash at the end, which would follow the link.
        let place: PathBuf = place.components().collect();
        let away = fixture.home.path().join("away");
        fixture.write("readme", "of the lead\n");
        let was_there = place.exists();
        if was_there {
            fs::rename(&place, &away).unwrap();
        }
        fs::create_dir(&person).unwrap();
        fs::write(person.join("work"), "work\n").unwrap();
        symlink(&person, &place).unwrap();

        let error = fixture.settle(None).unwrap_err().to_string();
        assert!(error.contains(place.to_str().unwrap()), "{error}");
        assert!(error.contains("not a link"), "{error}");
        if was_there {
            let error = fixture.remove().unwrap_err().to_string();
            assert!(error.contains("not a link"), "{error}");
        }
        let left = [("work".to_owned(), b"work\n".to_vec())];
        assert_eq!(tree(&person), BTreeMap::from(left), "{place:?}");

        fs::remove_file(&place).unwrap();
        fs::remove_dir_all(&person).unwrap();
        if was_there {
            fs::rename(&away, &place).unwrap();
        }
        // Nothing was lost by that, and the next call goes on.
        let change = fixture.catch(&fixture.one);
        assert_eq!(change.paths, ["readme"]);
        assert_eq!(read(change.files.join("readme")), "of the lead\n");
        let _ = fs::remove_dir_all(changes_of(&fixture));
    }
}

/// Nook empties that directory before each use, so it would delete at the other end.
#[test]
fn nothing_is_deleted_behind_a_link_in_the_place_of_the_directory_for_new_files() {
    let fixture = Fixture::at_one();
    let person = fixture.home.path().join("person");
    // It is called like the project.
    fs::create_dir_all(person.join("app")).unwrap();
    fs::write(person.join("app/work"), "work\n").unwrap();
    let place = fixture.of_lead("new");
    fs::remove_dir_all(&place).unwrap();
    symlink(&person, &place).unwrap();
    for error in [fixture.settle(None).err(), fixture.remove().err()] {
        assert_eq!(read(person.join("app/work")), "work\n");
        let error = error.unwrap().to_string();
        assert!(error.contains("not a link"), "{error}");
    }
    fs::remove_file(&place).unwrap();
    assert_eq!(fixture.settle(None).unwrap(), fixture.quiet(&fixture.one));
}

fn changes_of(fixture: &Fixture) -> PathBuf {
    fixture.nook.lead_changes(&fixture.lead, CONVERSATION)
}

#[test]
fn nothing_is_put_back_if_a_change_cannot_be_kept() {
    let fixture = Fixture::at_one();
    fixture.write("readme", "of the lead\n");
    let in_the_way = fixture.of_lead("conversations");
    fs::write(&in_the_way, "").unwrap();
    let is_as_the_lead_left_it = |error: Error| {
        let error = describe(&error);
        assert!(error.contains(in_the_way.to_str().unwrap()), "{error}");
        assert_eq!(read(fixture.at("readme")), "of the lead\n");
        assert_eq!(read(fixture.at("src/main")), "main\n");
        assert!(fixture.at(".git").exists());
    };
    is_as_the_lead_left_it(fixture.settle(None).unwrap_err());
    is_as_the_lead_left_it(fixture.settle(Some(&fixture.two)).unwrap_err());
    is_as_the_lead_left_it(fixture.remove().unwrap_err());
    // The same if it has begun already.
    fixture.killed_at(State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Paths(vec!["readme".to_owned()]),
        to: Some(fixture.one.clone()),
        stuck: None,
    });
    is_as_the_lead_left_it(fixture.settle(None).unwrap_err());

    fs::remove_file(&in_the_way).unwrap();
    let change = fixture.catch(&fixture.one);
    assert_eq!(change.paths, ["readme"]);
    assert_eq!(read(change.files.join("readme")), "of the lead\n");
}

#[test]
fn a_directory_that_the_lead_has_closed_is_kept() {
    let fixture = Fixture::at_one();
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for of_copy in [0, 0o500] {
        // Nobody can move it to another directory like this, except for the superuser.
        fixture.write("locked/file", "of the lead\n");
        mode(&fixture.at("locked"), 0o500);
        mode(&fixture.at(""), of_copy);
        let change = fixture.catch(&fixture.one);
        assert_eq!(change.paths, ["locked/"]);
        assert_eq!(change.problems, [""; 0]);
        assert_eq!(read(change.files.join("locked/file")), "of the lead\n");
        assert_eq!(read(change.files.join("readme")), "one\n");
    }
}

/// Such as a directory of another user. Here, its name is taken and cannot get a number.
#[test]
fn if_something_cannot_be_moved_by_itself_the_whole_copy_is_kept() {
    let long = "n".repeat(255);
    let moving = |fixture: &Fixture, stuck: Option<&str>| {
        fixture.killed_at(State::Moving {
            conversation: CONVERSATION,
            change: 1,
            found: Found::Paths(vec![long.clone()]),
            to: Some(fixture.one.clone()),
            stuck: stuck.map(str::to_owned),
        });
    };
    let files_of = |fixture: &Fixture| {
        let files = fixture.of_lead("conversations/1/changes/1/files");
        fs::create_dir_all(&files).unwrap();
        files
    };

    let fixture = Fixture::at_one();
    let files = files_of(&fixture);
    fs::write(files.join(&long), "first\n").unwrap();
    fixture.write(&long, "of the lead\n");
    moving(&fixture, None);
    let mut settled = fixture.settle(None).unwrap();
    fixture.assert_at(&fixture.one);
    let expected = "Nook had to take its whole copy away to keep what it changed";
    assert_eq!(settled.replaced, Some(expected));
    let change = settled.caught.remove(0);
    let begins = format!(
        "Nook could not move {} by itself, so all that was left in the copy is in {}: ",
        fixture.at(&long).display(),
        files.join("copy").display()
    );
    assert_eq!(change.problems.len(), 1, "{change:?}");
    assert!(change.problems[0].starts_with(&begins), "{change:?}");
    assert_eq!(read(files.join(&long)), "first\n");
    assert_eq!(read(files.join("copy").join(&long)), "of the lead\n");
    assert_eq!(fixture.changes(), [change]);

    // A daemon was killed right before the move, or right after it.
    for is_moved in [false, true] {
        let fixture = Fixture::at_one();
        let files = files_of(&fixture);
        fixture.write("notes", "of the lead\n");
        moving(&fixture, Some("It was stuck."));
        if is_moved {
            fs::rename(fixture.at(""), files.join("copy")).unwrap();
        }
        let settled = fixture.settle(None).unwrap();
        fixture.assert_at(&fixture.one);
        assert_eq!(settled.caught[0].problems, ["It was stuck."]);
        assert_eq!(settled.replaced.is_some(), !is_moved);
        assert_eq!(read(files.join("copy/notes")), "of the lead\n");
    }
}

/// Else a daemon that is killed right after the move leaves nobody who knows it.
#[test]
fn why_the_copy_is_moved_as_a_whole_is_written_down() {
    let fixture = Fixture::at_one();
    let moving = |stuck: Option<&str>| State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Paths(vec!["notes".to_owned()]),
        to: Some(fixture.one.clone()),
        stuck: stuck.map(str::to_owned),
    };
    fixture.killed_at(moving(None));
    let mut record = fixture.record();
    let copy = fixture.copy();
    copy.note_stuck(&mut record, "It was stuck.").unwrap();
    assert_eq!(fixture.state(), Some(moving(Some("It was stuck."))));
    assert_eq!(fixture.record().copies, record.copies);
}

/// Such as if the copy itself is of another user now. Here, the change cannot take it in.
#[test]
fn a_copy_that_cannot_be_moved_into_the_change_is_put_aside() {
    let fixture = Fixture::at_one();
    fixture.write("notes", "of the lead\n");
    fixture.killed_at(State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Paths(vec!["notes".to_owned()]),
        to: Some(fixture.one.clone()),
        stuck: None,
    });
    let files = fixture.of_lead("conversations/1/changes/1/files");
    fs::create_dir_all(&files).unwrap();
    let mode = |mode| fs::set_permissions(&files, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o500);
    if fs::write(files.join("probe"), "").is_ok() {
        // This is the superuser, for whom that is no obstacle.
        return;
    }
    // The name is taken.
    fs::write(fixture.of_lead("copies/app.kept"), "").unwrap();
    let settled = fixture.settle(None).unwrap();
    fixture.assert_at(&fixture.one);
    assert!(settled.replaced.is_some());
    let change = &settled.caught[0];
    assert_eq!(change.paths, ["notes"]);
    let aside = fixture.of_lead("copies/app.kept.2");
    let ends = format!(
        " It could not be moved there, so it is in {}, and Git can find a repository there.",
        aside.display()
    );
    assert_eq!(change.problems.len(), 1, "{change:?}");
    assert!(change.problems[0].ends_with(&ends), "{change:?}");
    assert_eq!(read(aside.join("notes")), "of the lead\n");
    mode(0o700);
    // It is not deleted with the project either.
    fixture.remove().unwrap();
    assert_eq!(read(aside.join("notes")), "of the lead\n");
}

/// Then the lead does not go on, and nothing is lost.
#[cfg(target_os = "macos")]
#[test]
fn a_copy_that_nobody_can_move_stays_where_it_is() {
    let fixture = Fixture::at_one();
    fixture.write("notes", "of the lead\n");
    let locked = nook_test_support::Locked::new(fixture.home.path(), &fixture.at(""));
    for _ in 0..2 {
        let error = describe(&fixture.settle(None).unwrap_err());
        let begins = "what the lead changed could not be kept: could not move ";
        assert!(error.starts_with(begins), "{error}");
        assert_eq!(read(fixture.at("notes")), "of the lead\n");
    }
    drop(locked);
    let settled = fixture.settle(None).unwrap();
    fixture.assert_at(&fixture.one);
    let change = &settled.caught[0];
    assert_eq!(change.paths, ["notes"]);
    // It says where it is now, and not what the calls before had tried.
    assert!(!change.problems[0].contains("app.kept"), "{change:?}");
    assert_eq!(read(change.files.join("copy/notes")), "of the lead\n");
}

/// Its files have other paths then, so all of them would look like those of the lead.
#[test]
fn a_copy_that_was_not_complete_and_is_moved_as_a_whole_is_not_compared() {
    let fixture = Fixture::at_one();
    fixture.killed_at(State::Moving {
        conversation: CONVERSATION,
        change: 1,
        found: Found::Unfinished {
            commits: vec![fixture.one.clone()],
        },
        to: Some(fixture.one.clone()),
        stuck: Some("It was stuck.".to_owned()),
    });
    let change = fixture.settle(None).unwrap().caught.remove(0);
    fixture.assert_at(&fixture.one);
    assert_eq!(change.paths, [""; 0]);
    let why = "Nook was making or updating the copy, and could not move all of it by itself";
    assert_eq!(change.not_compared.as_deref(), Some(why));
    assert_eq!(read(change.files.join("copy/readme")), "one\n");
}

/// Such as an empty one that a command has made as another user. It is no change.
#[cfg(target_os = "macos")]
#[test]
fn a_directory_that_cannot_be_deleted_does_not_hold_up_the_removal() {
    let fixture = Fixture::at_one();
    fs::create_dir(fixture.at("mount")).unwrap();
    let _locked = nook_test_support::Locked::new(fixture.home.path(), &fixture.at("mount"));
    let changes = fixture.remove().unwrap();
    assert!(changes[0].files.join("copy/mount").exists());
    assert!(!fixture.at("").exists() && !fixture.of_git("").exists());
    assert_eq!(fixture.state(), None);
}

/// Something that ran as another user can leave such a directory further down.
#[cfg(target_os = "macos")]
#[test]
fn a_change_is_kept_although_nobody_can_look_at_all_of_it() {
    let fixture = Fixture::at_one();
    fixture.write("a/closed/work", "of the lead\n");
    fixture.write("notes", "of the lead\n");
    let closed = fixture.at("a/closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o0)).unwrap();
    let locked = nook_test_support::Locked::new(fixture.home.path(), &closed);
    if fs::read_dir(&closed).is_ok() {
        return;
    }
    let change = fixture.catch(&fixture.one);
    assert_eq!(read(change.files.join("notes")), "of the lead\n");
    let [problem] = &*change.problems else {
        panic!("{change:?}");
    };
    let closed = change.files.join("a/closed");
    assert!(problem.contains(closed.to_str().unwrap()), "{problem}");
    assert_eq!(fixture.changes(), std::slice::from_ref(&change));
    drop(locked);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(read(closed.join("work")), "of the lead\n");
}

#[test]
fn removing_the_lead_keeps_only_its_changes() {
    let fixture = Fixture::at_one();
    let first = fixture.remove().unwrap();
    assert_eq!(first, []);
    let left = || {
        // The directories that had the copy and what belongs to it stay, for the other projects.
        let is_empty = |dir: &Path| fs::read_dir(dir).is_ok_and(|mut dir| dir.next().is_none());
        let entries = fs::read_dir(fixture.of_lead(""))
            .unwrap()
            .map(Result::unwrap);
        let entries = entries.filter(|entry| !is_empty(&entry.path()));
        let names = entries.map(|entry| entry.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    };
    assert_eq!(left(), ["lead.json"]);
    assert_eq!(fixture.state(), None);

    // It can come back, and go again with a change, also if the repository is gone by then.
    fixture.settle(Some(&fixture.two)).unwrap();
    fixture.write("notes", "of the lead\n");
    fs::rename(fixture.repo.path(), fixture.home.path().join("elsewhere")).unwrap();
    let caught = fixture.remove().unwrap();
    assert_eq!(left(), ["conversations", "lead.json"]);
    assert_eq!(caught, fixture.changes());
    assert_eq!(caught[0].paths, ["notes"]);
    assert_eq!(read(caught[0].files.join("notes")), "of the lead\n");
}

#[test]
fn a_change_whose_record_is_broken_is_still_named() {
    let fixture = Fixture::at_one();
    assert_eq!(fixture.changes(), []);
    for text in ["first", "second", "third"] {
        fixture.write("notes", text);
        fixture.catch(&fixture.one);
    }
    let dir = fixture.of_lead("conversations/1/changes");
    fs::write(dir.join("2/change.json"), "{").unwrap();
    fs::remove_file(dir.join("3/change.json")).unwrap();
    // Not from Nook.
    fs::write(dir.join("notes"), "").unwrap();

    let changes = fixture.changes();
    let numbers: Vec<_> = changes.iter().map(|change| change.number).collect();
    assert_eq!(numbers, [1, 2, 3]);
    assert_eq!(changes[0].paths, ["notes"]);
    assert_eq!(changes[0].not_compared, None);
    for (change, text) in changes[1..].iter().zip(["second", "third"]) {
        let why = change.not_compared.as_deref().unwrap();
        assert!(why.contains("change.json"), "{why}");
        assert_eq!(read(change.files.join("notes")), text);
    }
    // The next one takes no number again.
    fs::remove_dir_all(dir.join("1")).unwrap();
    fixture.write("notes", "fourth");
    assert_eq!(fixture.catch(&fixture.one).number, 4);

    fs::remove_dir_all(&dir).unwrap();
    fs::write(&dir, "").unwrap();
    assert!(super::changes(&fixture.nook, &fixture.lead, CONVERSATION).is_err());
}
