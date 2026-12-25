//! The IDs of conversations. An agent names them, so their form is checked before one becomes an
//! argument.

/// Whether `text` is a UUID in its usual form.
pub(crate) fn is_uuid(text: &str) -> bool {
    let groups = text.split('-').map(|group| {
        let is_hex = group.bytes().all(|byte| byte.is_ascii_hexdigit());
        is_hex.then_some(group.len())
    });
    groups.eq([8, 4, 4, 4, 12].map(Some))
}

#[cfg(test)]
mod tests {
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
}
