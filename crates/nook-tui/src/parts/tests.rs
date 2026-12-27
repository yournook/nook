use super::out_of_view;

#[test]
fn a_list_says_how_much_of_it_is_out_of_view_and_nothing_if_all_is_in_view() {
    assert_eq!(out_of_view(0, 3, 3), "");
    assert_eq!(out_of_view(0, 5, 3), "");
    assert_eq!(out_of_view(0, 3, 5), "↑ 0  ↓ 2 more");
    assert_eq!(out_of_view(1, 3, 5), "↑ 1  ↓ 1 more");
    assert_eq!(out_of_view(2, 3, 5), "↑ 2  ↓ 0 more");
}
