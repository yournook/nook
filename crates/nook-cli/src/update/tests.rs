use std::path::Path;

use super::is_from_homebrew;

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
        assert_eq!(is_from_homebrew(Path::new(program)), is_from, "{program}");
    }
}
