use std::path::Path;

use super::NookDir;

/// The next daemon looks there for what the last one left.
#[test]
fn what_a_daemon_leaves_for_the_next_one_is_in_the_directory_of_nook() {
    let nook = NookDir::new("/n/.nook");
    assert_eq!(nook.daemon_program(), Path::new("/n/.nook/daemon-nook"));
    assert_eq!(nook.trace_pipe(), Path::new("/n/.nook/trace.pipe"));
}
