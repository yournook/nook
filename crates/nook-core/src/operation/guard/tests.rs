use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use nook_agent::{Answer, Operation, Refusal};
use nook_shell::Rules;
use nook_test_support::{TempHome, TestRepo};

use super::{FileId, Guard, disk, file_id};
use crate::account::Home;
use crate::environment::Environment;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    worktree: PathBuf,
}

impl Fixture {
    /// A worktree in the directory of Nook, as each task has one.
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("a commit");
        let worktree = home.nook_dir().join("worktrees/app/nook-1");
        fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
        Self {
            home,
            repo,
            worktree,
        }
    }

    fn environment(&self) -> Environment {
        [
            ("PATH", std::env::var("PATH").unwrap()),
            ("HOME", self.home.path().display().to_string()),
        ]
        .into_iter()
        .collect()
    }

    fn guard(&self, talks: bool) -> Guard {
        self.guard_in(&self.environment(), talks)
    }

    fn guard_in(&self, environment: &Environment, talks: bool) -> Guard {
        let nook = self.home.nook_dir();
        Guard::new(Rules::default(), &nook, &self.worktree, environment, talks).unwrap()
    }

    /// Links `name` in the worktree to `target`.
    fn link(&self, name: &str, target: impl AsRef<Path>) {
        symlink(target, self.worktree.join(name)).unwrap();
    }

    /// The first of `count` links in the worktree, of which the last leads to `target`.
    fn chain(&self, name: &str, count: usize, target: &str) -> String {
        for at in 1..count {
            self.link(&format!("{name}-{at}"), format!("{name}-{}", at + 1));
        }
        self.link(&format!("{name}-{count}"), target);
        format!("{name}-1")
    }
}

#[track_caller]
fn refusal(answer: Answer) -> Refusal {
    match answer {
        Answer::Refuse(refusal) => refusal,
        Answer::Allow => panic!("it is allowed"),
    }
}

fn command(line: &str) -> Operation {
    Operation::Command {
        command: line.to_owned(),
    }
}

fn edit(paths: &[&str]) -> Operation {
    Operation::Edit {
        paths: paths.iter().map(|&path| path.to_owned()).collect(),
    }
}

/// The clone `dir` as an agent gets it.
fn known(dir: &Path) -> (PathBuf, FileId) {
    (dir.to_owned(), file_id(dir).unwrap())
}

#[test]
fn an_edit_is_refused_wherever_its_path_ends_up_in_nook_or_git() {
    let fixture = Fixture::new();
    let (home, nook) = (fixture.home.path(), fixture.home.nook_dir());
    let git = fixture.repo.path().join(".git");
    fs::create_dir_all(nook.join("projects/app")).unwrap();
    fixture.link("to-nook", &nook);
    fixture.link("to-app", nook.join("projects/app"));
    // The file does not exist, and the link has no `/` in front.
    fixture.link("to-new-file", "../../../nook.toml");
    fixture.link("to-link", "to-new-file");
    fs::create_dir_all(home.join("far/away")).unwrap();
    symlink(home.join("far/away"), home.join("away")).unwrap();
    let guard = fixture.guard(false);
    let at = |dir: &Path, path: &str| dir.join(path).display().to_string();

    for path in [
        at(&nook, "nook.toml"),
        at(&nook, "new/dir/file"),
        at(&nook, "worktrees/app/nook-2/file"),
        at(&fixture.worktree, "../../../nook.toml"),
        at(&fixture.worktree, "to-nook/nook.toml"),
        at(&fixture.worktree, "to-new-file"),
        at(&fixture.worktree, "to-link"),
        // The system goes up from where the link leads.
        at(&fixture.worktree, "to-app/../../nook.toml"),
        // An agent that takes out the `..` first gets there, and the system would not.
        at(home, "away/../.nook/nook.toml"),
        "../../../nook.toml".to_owned(),
        "~/.nook/nook.toml".to_owned(),
    ] {
        let refusal = refusal(guard.answer(&edit(&[&path])));
        assert!(refusal.reason.contains("directory of Nook"), "{path}");
    }
    for path in [
        at(&git, "config"),
        at(&git, "hooks/pre-push"),
        at(&git, "worktrees/nook-1/HEAD"),
        at(&fixture.worktree, ".git"),
    ] {
        let refusal = refusal(guard.answer(&edit(&[&path])));
        assert!(refusal.reason.contains("the Git directory"), "{path}");
    }
    for path in [
        at(&fixture.worktree, "file"),
        at(&fixture.worktree, "new/.nook/nook.toml"),
        at(&fixture.worktree, ".gitignore"),
        at(&fixture.worktree, "../nook-1/file"),
        at(home, ".nook-notes"),
        at(home, "repo/file"),
        "file".to_owned(),
    ] {
        assert_eq!(guard.answer(&edit(&[&path])), Answer::Allow, "{path}");
    }
}

#[test]
fn only_the_home_of_its_own_account_can_be_edited() {
    let fixture = Fixture::new();
    let accounts = fixture.home.nook_dir().join("accounts");
    for account in ["1", "2"] {
        fs::create_dir_all(accounts.join(account)).unwrap();
    }
    let mut guard = fixture.guard(false);
    let to = |path: &str| edit(&[&accounts.join(path).display().to_string()]);
    refusal(guard.answer(&to("1/plans/a.md")));

    let default = fixture.home.path().join(".claude");
    fs::create_dir_all(default.join("skills")).unwrap();
    let plan = edit(&["~/.claude/plans/a.md"]);
    assert_eq!(guard.answer(&plan), Answer::Allow, "it can be its own one");

    guard.open(&Home {
        own: accounts.join("1"),
        default: default.clone(),
        shared: &["skills", "rules"],
    });

    assert_eq!(guard.answer(&to("1/plans/a.md")), Answer::Allow);
    symlink(default.join("skills"), accounts.join("1/skills")).unwrap();
    for shared in [to("1/skills/a.md"), edit(&["~/.claude/skills/a.md"])] {
        assert_eq!(guard.answer(&shared), Answer::Allow);
    }
    let refused = refusal(guard.answer(&plan));
    assert!(
        refused.reason.contains("another account"),
        "{}",
        refused.reason
    );
    for path in [
        "2/plans/a.md",
        "1/../2/plans/a.md",
        "3/a.md",
        "../accounts.toml",
    ] {
        refusal(guard.answer(&to(path)));
    }
}

#[test]
fn the_clone_of_another_project_can_be_read_and_not_edited() {
    let fixture = Fixture::new();
    let api = fixture.home.path().join("api");
    fs::create_dir_all(api.join(".git")).unwrap();
    fixture.link("to-api", &api);
    let mut guard = fixture.guard(true);
    let paths = ["~/api/new/file", "~/api/.git/config", "to-api/file"];
    for path in paths {
        assert_eq!(guard.answer(&edit(&[path])), Answer::Allow, "{path}");
    }

    guard.close(vec![known(&api)]);

    for path in paths {
        let Refusal { reason, instead } = refusal(guard.answer(&edit(&[path])));
        assert!(reason.contains("of another project"), "{reason}");
        assert!(
            instead.contains("start a task in that project"),
            "{instead}"
        );
    }
    let path = "~/api/file".to_owned();
    assert_eq!(guard.answer(&Operation::Read { path }), Answer::Allow);
    for own in ["file", "~/api-2/file"] {
        assert_eq!(guard.answer(&edit(&[own])), Answer::Allow, "{own}");
    }
}

/// Whether `guard` refuses to change `path` because it is in the clone of another project.
fn is_refused(guard: &Guard, path: &str) -> bool {
    match guard.answer(&edit(&[path])) {
        Answer::Allow => false,
        Answer::Refuse(refusal) => {
            assert!(refusal.reason.contains("of another project"), "{refusal:?}");
            true
        }
    }
}

#[test]
fn a_clone_is_known_by_what_it_was_at_the_start_and_by_its_name() {
    let fixture = Fixture::new();
    let (home, worktree) = (fixture.home.path(), &fixture.worktree);
    let api = home.join("api");
    fs::create_dir(&api).unwrap();
    fs::create_dir(worktree.join("src")).unwrap();
    fixture.link("to-api", &api);
    let mut guard = fixture.guard(false);
    guard.close(vec![known(&api)]);

    // It has another name now, as `API` is one of `api` on many a Mac.
    fs::rename(&api, home.join("renamed")).unwrap();
    for path in ["~/renamed/new/file", "~/api/file", "to-api/file"] {
        assert!(is_refused(&guard, path), "{path}");
    }

    // The edits in the worktree would be refused if anything asked now what the clone is. Its
    // name still stands for it, wherever that leads.
    symlink(worktree, &api).unwrap();
    for own in ["file", "src/file"] {
        assert!(!is_refused(&guard, own), "{own}");
    }
    assert!(is_refused(&guard, "~/api/file"));

    // A person moved it to another disk and left a link.
    fs::remove_file(&api).unwrap();
    fs::create_dir(home.join("other")).unwrap();
    symlink(home.join("other"), &api).unwrap();
    assert!(is_refused(&guard, "~/api/file"));
    assert!(!is_refused(&guard, "~/other/file"));

    // Another directory is in its place, and only the end of the link has its name.
    fs::remove_file(&api).unwrap();
    fs::create_dir(&api).unwrap();
    assert!(is_refused(&guard, "to-api/file"));
}

/// The agent would only learn that there was no answer in time.
#[test]
fn an_edit_in_the_clone_of_another_project_is_refused_without_a_look_at_its_disk() {
    let fixture = Fixture::new();
    let (home, worktree) = (fixture.home.path(), &fixture.worktree);
    let (api, free) = (home.join("api"), home.join("free"));
    for dir in [&api, &free, &worktree.join("vendor")] {
        fs::create_dir(dir).unwrap();
    }
    fixture.link("to-api", &api);
    fixture.link("through-api", home.join("api/../free"));
    fixture.link("to-free", &free);
    let mut guard = fixture.guard(false);
    // Somebody can have registered a clone in the worktree too.
    guard.close(vec![known(&api), known(&worktree.join("vendor"))]);

    let dead = api.clone();
    disk::watch(move |path| assert!(!path.starts_with(&dead), "{}", path.display()));

    for path in [
        "~/api/new/file",
        "~/api",
        "to-api/file",
        "~/free/../api/file",
        "~/api/../api/file",
    ] {
        assert!(is_refused(&guard, path), "{path}");
    }
    for path in ["file", "to-free/file", "vendor/file"] {
        assert!(!is_refused(&guard, path), "{path}");
    }
    // The way leaves the clone again, so that is asked where.
    disk::watch(|_| {});
    assert!(!is_refused(&guard, "through-api/file"));
}

/// The agents make the directory with their settings themselves.
#[test]
fn a_link_to_the_settings_of_another_account_that_was_made_since_the_start_is_known() {
    let fixture = Fixture::new();
    let (home, default) = (fixture.home.path(), fixture.home.path().join(".codex"));
    let settings = home.join("dotfiles/codex");
    fs::create_dir_all(&settings).unwrap();
    fixture.link("to-codex", &default);
    let mut guard = fixture.guard(false);
    guard.open(&Home {
        own: fixture.home.nook_dir().join("accounts/1"),
        default: default.clone(),
        shared: &["skills"],
    });

    symlink(&settings, &default).unwrap();

    for path in ["~/.codex/auth.json", "~/.codex", "to-codex/auth.json"] {
        let refusal = refusal(guard.answer(&edit(&[path])));
        assert!(refusal.reason.contains("another account"), "{refusal:?}");
    }
    for path in ["~/.codex/skills/a.md", "~/dotfiles/file"] {
        assert_eq!(guard.answer(&edit(&[path])), Answer::Allow, "{path}");
    }
}

/// Some people have their settings in a repository that is their home directory, and what is
/// large on another disk.
#[test]
fn the_way_to_the_files_of_the_task_can_go_through_the_clone_of_another_project() {
    let disk = TempHome::new();
    let home = TempHome::new();
    let nook = disk.path().join("nook");
    fs::create_dir_all(nook.join("accounts/1")).unwrap();
    fs::create_dir_all(home.path().join(".codex/skills")).unwrap();
    symlink(&nook, home.nook_dir()).unwrap();
    symlink(disk.path(), home.path().join("disk")).unwrap();
    let repo = TestRepo::init(disk.path().join("repo"));
    repo.write("file", "x\n").commit("a commit");
    let worktree = home.nook_dir().join("worktrees/app/nook-1");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
    let temporary = home.nook_dir().join("tmp/app/1");
    fs::create_dir_all(&temporary).unwrap();
    let fixture = Fixture {
        home,
        repo,
        worktree,
    };
    let environment = fixture.environment().with_temporary(temporary);
    let mut guard = fixture.guard_in(&environment, false);
    guard.open(&Home {
        own: fixture.home.nook_dir().join("accounts/1"),
        default: fixture.home.path().join(".codex"),
        shared: &["skills"],
    });
    guard.close(vec![known(fixture.home.path())]);

    let real = nook.join("worktrees/app/nook-1/file");
    for own in [
        "file",
        "new/file",
        "~/.nook/worktrees/app/nook-1/file",
        real.to_str().unwrap(),
        "~/.nook/tmp/app/1/file",
        "~/.nook/accounts/1/plans/a.md",
    ] {
        assert!(!is_refused(&guard, own), "{own}");
    }
    // These are in the clone, and nobody knows what the last one is.
    for path in ["~/file", "~/.codex/skills/a.md", "~/disk/file"] {
        assert!(is_refused(&guard, path), "{path}");
    }
    for (path, says) in [
        (".git", "the Git directory"),
        ("~/.nook/worktrees/app/nook-1/.git", "the Git directory"),
        ("~/.nook/tmp/app/1/.nook-task", "directory of Nook"),
        ("~/.nook/nook.toml", "directory of Nook"),
        ("~/.nook/worktrees/app/nook-2/file", "directory of Nook"),
    ] {
        let refusal = refusal(guard.answer(&edit(&[path])));
        assert!(refusal.reason.contains(says), "{path}: {refusal:?}");
    }
}

/// The system gives the number of a directory that is gone to a new one.
#[test]
fn a_new_directory_with_the_number_of_a_deleted_clone_can_be_edited() {
    let fixture = Fixture::new();
    let temporary = fixture.home.nook_dir().join("tmp/app/1");
    let own = [fixture.worktree.join("new"), temporary.join("new")];
    for dir in &own {
        fs::create_dir_all(dir).unwrap();
    }
    let environment = fixture.environment().with_temporary(temporary);
    let mut guard = fixture.guard_in(&environment, false);
    let deleted = own.iter().map(|dir| {
        let was_at = fixture.home.path().join("deleted");
        (was_at, file_id(dir).unwrap())
    });
    guard.close(deleted.collect());

    for dir in &own {
        let file = dir.join("file").display().to_string();
        assert!(!is_refused(&guard, &file), "{file}");
    }
    assert!(is_refused(&guard, "~/deleted/file"));
}

/// The disk of one of them can stop answering, and nothing may ask it then.
#[test]
fn what_is_protected_is_known_from_the_start() {
    let fixture = Fixture::new();
    let (home, src) = (fixture.home.path(), fixture.worktree.join("src"));
    let (disk, default) = (home.join("disk"), home.join(".codex"));
    for dir in [&disk.join("plans"), &default, &src] {
        fs::create_dir_all(dir).unwrap();
    }
    // The way to the settings goes through a clone and ends outside of it.
    let clone = home.join("dotfiles");
    fs::create_dir(&clone).unwrap();
    fs::create_dir(home.join("skills")).unwrap();
    symlink(home.join("skills"), clone.join("skills")).unwrap();
    symlink(clone.join("skills"), default.join("skills")).unwrap();
    let mut guard = fixture.guard(false);
    guard.open(&Home {
        own: fixture.home.nook_dir().join("accounts/1"),
        default: disk.clone(),
        shared: &[],
    });
    guard.open(&Home {
        own: fixture.home.nook_dir().join("accounts/1"),
        default: default.clone(),
        shared: &["skills"],
    });
    guard.close(vec![known(&clone)]);
    for path in ["~/skills/a.md", "~/.codex/skills/a.md"] {
        assert_eq!(guard.answer(&edit(&[path])), Answer::Allow, "{path}");
    }

    // Both would lead into the worktree if anything asked now where they are.
    fs::rename(&disk, home.join("moved")).unwrap();
    symlink(&src, &disk).unwrap();
    fs::remove_file(clone.join("skills")).unwrap();
    symlink(&src, clone.join("skills")).unwrap();

    assert_eq!(guard.answer(&edit(&["src/file"])), Answer::Allow);
    // It has another name now, and is what it was.
    let refusal = refusal(guard.answer(&edit(&["~/moved/plans/a.md"])));
    assert!(refusal.reason.contains("another account"), "{refusal:?}");
}

#[test]
fn the_settings_that_accounts_share_cannot_be_edited_in_the_clone_of_another_project() {
    let fixture = Fixture::new();
    let (home, nook) = (fixture.home.path(), fixture.home.nook_dir());
    let clone = home.join("dotfiles");
    fs::create_dir_all(clone.join("skills")).unwrap();
    let default = home.join(".codex");
    fs::create_dir_all(&default).unwrap();
    symlink(clone.join("skills"), default.join("skills")).unwrap();
    let mut guard = fixture.guard(false);
    guard.open(&Home {
        own: nook.join("accounts/1"),
        default,
        shared: &["skills"],
    });
    let paths = ["~/.codex/skills/a.md", "~/dotfiles/skills/a.md"];
    for path in paths {
        assert_eq!(guard.answer(&edit(&[path])), Answer::Allow, "{path}");
    }

    guard.close(vec![known(&clone)]);

    for path in paths {
        assert!(is_refused(&guard, path), "{path}");
    }
}

#[test]
fn an_edit_in_the_worktree_does_not_look_at_settings_in_the_clone_of_another_project() {
    let fixture = Fixture::new();
    let (home, src) = (fixture.home.path(), fixture.worktree.join("src"));
    let (clone, default) = (home.join("dotfiles"), home.join(".codex"));
    for dir in [&clone.join("codex"), &src] {
        fs::create_dir_all(dir).unwrap();
    }
    symlink(clone.join("codex"), &default).unwrap();
    let mut guard = fixture.guard(false);
    guard.open(&Home {
        own: fixture.home.nook_dir().join("accounts/1"),
        default,
        shared: &[],
    });
    guard.close(vec![known(&clone)]);

    // The edit would be refused if anything asked now what is there.
    fs::remove_dir(clone.join("codex")).unwrap();
    symlink(&src, clone.join("codex")).unwrap();

    assert!(!is_refused(&guard, "src/file"));
}

#[test]
fn the_temporary_files_of_the_task_can_be_edited_but_not_its_mark_or_those_of_others() {
    let fixture = Fixture::new();
    let of_project = fixture.home.nook_dir().join("tmp/app");
    for task in ["1", "2"] {
        fs::create_dir_all(of_project.join(task)).unwrap();
        fs::write(of_project.join(task).join(".nook-task"), "").unwrap();
    }
    let own = of_project.join("1");
    symlink(&of_project, own.join("to-others")).unwrap();
    let environment = fixture.environment().with_temporary(own);
    let guard = fixture.guard_in(&environment, false);
    let to = |path: &str| edit(&[&of_project.join(path).display().to_string()]);

    for path in ["1/file", "1/new/file", "2/../1/file"] {
        assert_eq!(guard.answer(&to(path)), Answer::Allow, "{path}");
    }
    for path in [
        "1/.nook-task",
        "1.gitconfig",
        "2/file",
        "1/to-others/2/file",
        "file",
    ] {
        let refusal = refusal(guard.answer(&to(path)));
        assert!(refusal.reason.contains("directory of Nook"), "{path}");
    }
}

#[test]
fn an_edit_through_more_links_than_the_system_follows_is_refused() {
    let fixture = Fixture::new();
    let to_nook = "../../../nook.toml";
    let to_file = fixture.chain("most", 40, "file");
    let to_settings = fixture.chain("most-to-nook", 40, to_nook);
    fixture.link("a", "b");
    fixture.link("b", "a");
    let too_many = [
        fixture.chain("more", 41, "file"),
        fixture.chain("more-to-nook", 41, to_nook),
        "a/file".to_owned(),
    ];
    let guard = fixture.guard(false);

    assert_eq!(guard.answer(&edit(&[&to_file])), Answer::Allow);
    let known = refusal(guard.answer(&edit(&[&to_settings])));
    assert!(known.reason.contains("directory of Nook"), "{known:?}");
    for path in too_many {
        let refusal = refusal(guard.answer(&edit(&[&path])));
        assert!(refusal.reason.contains("symbolic links"), "{refusal:?}");
    }
}

#[test]
fn one_path_is_enough() {
    let fixture = Fixture::new();
    let guard = fixture.guard(false);

    let both = guard.answer(&edit(&["file", "~/.nook/nook.toml"]));

    let Refusal { reason, instead } = refusal(both);
    assert_eq!(
        reason,
        "Nothing was changed, because `~/.nook/nook.toml` belongs to the directory of Nook, \
         with its settings and the results of all tasks."
    );
    assert_eq!(
        instead,
        "Change only files in your worktree. Go on without it, and say what is to be done."
    );
}

#[test]
fn only_a_change_is_refused_and_not_a_look() {
    let fixture = Fixture::new();
    let path = "~/.nook/nook.toml".to_owned();
    let read = Operation::Read { path };
    assert_eq!(fixture.guard(false).answer(&read), Answer::Allow);
}

#[test]
fn the_aliases_are_those_of_the_user_and_the_repository_at_the_start() {
    let fixture = Fixture::new();
    let of_user = "[alias]\n\tp = status\n\tshare = push origin\n\tsafe = push\n";
    fs::write(fixture.home.path().join(".gitconfig"), of_user).unwrap();
    fixture.repo.git(&["config", "alias.p", "push"]);
    fixture.repo.git(&["config", "alias.safe", "status"]);
    fixture.repo.git(&["config", "alias.new.command", "push"]);
    let guard = fixture.guard(false);
    fixture.repo.git(&["config", "alias.late", "push"]);

    for line in ["git p", "git share", "git new"] {
        let refusal = refusal(guard.answer(&command(line)));
        assert!(refusal.reason.contains("\"git push\""), "{refusal:?}");
    }
    for line in ["git safe", "git late"] {
        assert_eq!(guard.answer(&command(line)), Answer::Allow, "{line}");
    }
}

#[test]
fn a_command_and_a_tool_of_a_server_can_change_a_branch_and_an_edit_cannot() {
    let fixture = Fixture::new();
    fixture.repo.git(&["config", "alias.up", "pull"]);
    let guard = fixture.guard(false);
    let other = |name: &str| Operation::Other {
        name: name.to_owned(),
        input: serde_json::Value::Null,
    };

    for operation in [command("git pull"), command("git up"), other("mcp__git__x")] {
        assert!(guard.may_change_refs(&operation), "{operation:?}");
    }
    for operation in [command("ls"), edit(&["git pull"]), other("TodoWrite")] {
        assert!(!guard.may_change_refs(&operation), "{operation:?}");
    }
}

#[test]
fn an_agent_whose_user_asked_for_it_is_told_how_the_user_does_it() {
    let fixture = Fixture::new();
    let alone = "Do not push. Commit your changes, and Nook pushes this branch after the \
                 checks passed.";
    let push = command("true && git push origin");

    let Refusal { reason, instead } = refusal(fixture.guard(false).answer(&push));
    assert_eq!(
        reason,
        "Nothing of this ran, because the rule \"git push\" of Nook forbids \
         `git push origin`. It leaves the machine before the checks."
    );
    assert_eq!(instead, alone);

    let guard = fixture.guard(true);
    for (operation, start, action) in [
        (push, alone, "`nook task pr`"),
        (
            edit(&["~/.nook/nook.toml"]),
            "Change only files",
            "with an editor",
        ),
        (edit(&[".git"]), "Use commands", "after this conversation"),
    ] {
        let Refusal { instead, .. } = refusal(guard.answer(&operation));
        assert!(instead.starts_with(start), "{instead}");
        let asked = "This also holds if the user asked you for it.";
        assert!(
            instead.contains(asked) && instead.contains(action),
            "{instead}"
        );
    }
}
