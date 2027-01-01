use std::path::Path;

use super::other_command;

#[test]
fn a_program_in_the_cellar_is_from_homebrew() {
    for (program, is_from) in [
        ("/opt/homebrew/Cellar/nook/0.1.0/bin/nook", true),
        (
            "/home/linuxbrew/.linuxbrew/Cellar/nook/0.1.0/bin/nook",
            true,
        ),
        ("/Users/me/.local/bin/nook", false),
        ("/Users/me/Cellars/nook", false),
    ] {
        let command = other_command(Path::new(program));
        assert_eq!(command, is_from.then_some("brew upgrade nook"), "{program}");
    }
}
