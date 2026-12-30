use super::boot_id;

#[test]
fn the_boot_id_is_stable_within_a_boot() {
    let id = boot_id().unwrap();
    assert_eq!(boot_id().unwrap(), id);
}
