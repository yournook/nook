use std::path::Path;

use super::home_paths;

#[test]
fn a_path_in_the_home_folder_is_found_once_and_others_are_not() {
    let home = Path::new("/Users/mika");
    let text = "Look at /Users/mika/src/app/main.rs:12 and (`/Users/mika/.nook`).\n\
                Not /Users/mikael/x, /tmp/x or ~/x. Again /Users/mika/src/app/main.rs:12";
    assert_eq!(
        home_paths(text, home),
        ["/Users/mika/src/app/main.rs:12", "/Users/mika/.nook"]
    );
    assert_eq!(
        home_paths("at /Users/mika", Path::new("/Users/mika/")),
        ["/Users/mika"]
    );
    assert_eq!(home_paths("/a/b /x", Path::new("/")), Vec::<String>::new());
    // A home of two characters is a home.
    assert_eq!(home_paths("/h/x", Path::new("/h")), ["/h/x"]);
}
