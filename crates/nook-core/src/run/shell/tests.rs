use super::*;

fn of(variables: &[(&str, &str)]) -> Command {
    command(&variables.iter().copied().collect(), Path::new("/work"))
}

fn variable(command: &Command, name: &str) -> Option<OsString> {
    let mut all = command.as_std().get_envs();
    all.find(|(it, _)| *it == name)?.1.map(OsStr::to_owned)
}

#[test]
fn the_shell_is_that_of_the_person_and_has_only_their_environment() {
    let shell = of(&[
        ("SHELL", "/opt/bin/fish"),
        ("TERM", "dumb"),
        ("LANG", "ja_JP.UTF-8"),
        ("EDITOR", "vi"),
        ("NOOK_TASK_ID", "7"),
    ]);
    assert_eq!(shell.as_std().get_program(), "/opt/bin/fish");
    assert_eq!(variable(&shell, "TERM").unwrap(), TERM);
    assert_eq!(variable(&shell, "EDITOR").unwrap(), "vi");
    assert_eq!(variable(&shell, "NOOK_TASK_ID"), None);
    assert_eq!(variable(&shell, "LC_CTYPE"), None);
    assert_eq!(shell.as_std().get_current_dir(), Some(Path::new("/work")));
}

#[test]
fn without_a_shell_and_a_language_it_takes_what_every_system_has() {
    for variables in [&[][..], &[("SHELL", ""), ("LANG", "")]] {
        let shell = of(variables);
        assert_eq!(shell.as_std().get_program(), FALLBACK_SHELL);
        assert_eq!(variable(&shell, "LC_CTYPE").unwrap(), UTF_8);
    }
}
