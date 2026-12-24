//! A gate that looks only at the files that the task changed.
//!
//! Another version of a formatter than that of the project may want to change files that no task
//! touched, and then every task would fail.

/// The shell command that runs the program `$command` with the files that the task added or
/// changed and whose path matches `$files`, the patterns of a `case`. Without such a file, it
/// runs nothing and passes.
///
/// git reads the names from the diff. A file that is gone is left out. `./` keeps a name that
/// starts with a dash from being an option.
macro_rules! changed_files {
    ($files:literal, $($command:literal),+) => {
        concat!(
            r#"changes=$(git -c core.quotePath=false apply --allow-empty --whitespace=nowarn --numstat "$NOOK_DIFF") || exit 1
printf '%s\n' "$changes" | cut -f3- | (
  set --
  while IFS= read -r file; do
    case $file in ("#,
            $files,
            r#") if test -f "$file"; then set -- "$@" "./$file"; fi ;; esac
  done
  test "$#" = 0 || "#,
            $($command,)+
            r#" "$@"
)"#
        )
    };
}

pub(crate) use changed_files;

#[cfg(test)]
mod tests {
    use std::process::Command;

    /// Whether `gate` passes for a task that writes each content to its file, or removes the
    /// file, and what it prints. `old.rb` and `gone.rb` are there before the task.
    fn run(gate: &str, changes: &[(&str, Option<&str>)]) -> (bool, String) {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            git.arg("-C").arg(dir.path());
            git.args(["-c", "user.name=Dev", "-c", "user.email=d@example.com"]);
            let output = git.args(args).output().unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
            output.stdout
        };
        std::fs::write(dir.path().join("old.rb"), "old\n").unwrap();
        std::fs::write(dir.path().join("gone.rb"), "gone\n").unwrap();
        git(&["init", "--quiet"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "--message=start"]);
        for (name, content) in changes {
            let path = dir.path().join(name);
            if let Some(content) = content {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, content).unwrap();
            } else {
                std::fs::remove_file(path).unwrap();
            }
        }
        git(&["add", "--all"]);
        let diff = dir.path().join(".git/task.diff");
        std::fs::write(&diff, git(&["diff", "--cached", "--no-renames"])).unwrap();

        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", gate]).env("NOOK_DIFF", &diff);
        let output = shell.current_dir(dir.path()).output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap();
        (output.status.success(), printed)
    }

    #[test]
    fn the_program_gets_the_files_of_the_task_that_match_and_are_still_there() {
        const PRINT: &str = changed_files!("*.rb | Gemfile", "printf ", "'[%s]'");
        for (changes, printed) in [
            (&[][..], ""),
            (&[("notes.txt", Some("x\n"))], ""),
            (&[("gone.rb", None)], ""),
            (&[("old.rb", Some("new\n"))], "[./old.rb]"),
            (
                &[
                    ("-a.rb", Some("x\n")),
                    ("Gemfile", Some("x\n")),
                    ("a b/é c.rb", Some("x\n")),
                    ("gone.rb", None),
                ],
                "[./-a.rb][./Gemfile][./a b/é c.rb]",
            ),
        ] {
            assert_eq!(
                run(PRINT, changes),
                (true, printed.to_owned()),
                "{changes:?}"
            );
        }
    }

    #[test]
    fn the_gate_fails_if_the_program_does() {
        const FAIL: &str = changed_files!("*.rb", "false");
        assert!(run(FAIL, &[("notes.txt", Some("x\n"))]).0);
        assert!(!run(FAIL, &[("a.rb", Some("x\n"))]).0);
    }

    #[test]
    fn the_gate_fails_without_a_diff_that_git_can_read() {
        const PASS: &str = changed_files!("*.rb", "true");
        let mut shell = Command::new("/bin/sh");
        let shell = shell.args(["-c", PASS]).env("NOOK_DIFF", "/none/task.diff");
        assert_eq!(shell.output().unwrap().status.code(), Some(1));
    }
}
