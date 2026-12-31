use super::boot_id;

/// With the same text on every boot, nook would take the process that has the ID of one from an
/// earlier boot for its own, and stop it.
#[test]
fn the_boot_id_is_the_uuid_that_the_system_makes_on_every_boot() {
    let id = boot_id().unwrap();
    let parts: Vec<_> = id.split('-').map(str::len).collect();
    assert_eq!(parts, [8, 4, 4, 4, 12], "{id}");
    let is_hex = |it: char| it == '-' || it.is_ascii_hexdigit();
    assert!(id.chars().all(is_hex), "{id}");
}
