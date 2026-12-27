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
mod tests;
