use super::*;

#[test]
fn a_written_path_is_read_as_in_the_home_there() {
    let home = Some(Path::new("/home/me"));
    for (written, is) in [
        ("~/app", "/home/me/app"),
        ("work/app", "/home/me/work/app"),
        ("/srv/app", "/srv/app"),
    ] {
        assert_eq!(in_home(written, home), Path::new(is));
    }
    assert_eq!(in_home("~/app", None), Path::new("~/app"));
}
