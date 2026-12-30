use super::VERSION;

#[test]
fn version_has_three_numeric_parts() {
    let parts: Vec<&str> = VERSION.split('.').collect();
    assert_eq!(parts.len(), 3, "unexpected version: {VERSION}");
    assert!(
        parts.iter().all(|part| part.parse::<u64>().is_ok()),
        "unexpected version: {VERSION}"
    );
}
