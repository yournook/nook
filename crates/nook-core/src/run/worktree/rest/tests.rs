use super::*;

#[test]
fn what_nook_keeps_is_named_with_each_place() {
    assert_eq!(kept(&[]), None);
    let places = ["/t/7.kept/1", "/t/7.kept/2"].map(PathBuf::from);
    let says = kept(&places).unwrap();
    let start = "nook could not delete /t/7.kept/1, /t/7.kept/2: it moved this out of";
    assert!(says.starts_with(start), "{says}");
}
