use super::is_uuid;

#[test]
fn nothing_but_a_uuid_is_one() {
    assert!(is_uuid("0a218508-f669-482b-ad25-ea58910aeb76"));
    for text in [
        "",
        "fake",
        "--settings",
        "0a218508-f669-482b-ad25-ea58910aeb7",
        "0a218508-f669-482b-ad25-ea58910aeb7g",
        "0a218508-f669-482b-ad25-ea58910aeb76-",
        "0a218508f669482bad25ea58910aeb76",
    ] {
        assert!(!is_uuid(text), "{text}");
    }
}
