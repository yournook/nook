//! The commands that a text of Nook names, for a user who works with another machine.
//!
//! The daemon does not know from where it is asked, so it says `nook task drop 3`. Whoever
//! pastes that on their own machine would drop the task there that has the same number.

use crate::ssh::Host;

/// What `nook --host` refuses, because it is about the machine on which it runs.
const ONLY_THERE: [&str; 5] = ["daemon", "hook", "init", "project relocate", "self"];

impl Host {
    /// How the user calls nook with `arguments` for the daemon there.
    #[must_use]
    pub fn command(&self, arguments: &str) -> String {
        format!("nook --host {self} {arguments}")
    }

    /// `text`, which Nook wrote, with each command in backticks as the user calls it for the
    /// daemon there. One that has to run there is said to be on that machine.
    #[must_use]
    pub fn commands_in(&self, text: &str) -> String {
        let mut parts = text.split("`nook ");
        let before = parts.next().unwrap_or_default().to_owned();
        let named = parts.map(|part| {
            let is_only_there = ONLY_THERE.iter().any(|command| part.starts_with(command));
            match part.split_once('`') {
                Some((arguments, rest)) if is_only_there => {
                    format!("`nook {arguments}` on {self}{rest}")
                }
                _ => format!("`{}", self.command(part)),
            }
        });
        before + &named.collect::<String>()
    }
}

#[cfg(test)]
mod tests {
    use nook_core::paths::NookDir;

    use crate::ssh::Host;

    #[test]
    fn each_command_in_a_text_is_for_the_other_machine() {
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        for (text, expected) in [
            ("no command, `git push`", "no command, `git push`"),
            (
                "run `nook task change 9 --not-after 1`, or `nook task drop 9`",
                "run `nook --host build task change 9 --not-after 1`, or \
                 `nook --host build task drop 9`",
            ),
            (
                "`nook project start` starts it again",
                "`nook --host build project start` starts it again",
            ),
            (
                "run `nook init` in it, or `nook project relocate <project>` if it was moved",
                "run `nook init` on build in it, or `nook project relocate <project>` on build \
                 if it was moved",
            ),
            (
                "run `nook daemon stop`, then `nook self update`",
                "run `nook daemon stop` on build, then `nook self update` on build",
            ),
        ] {
            assert_eq!(build.commands_in(text), expected);
        }
    }
}
