//! The accounts without a daemon, with a fake agent that signs in and out.

use super::{AccountId, AccountName, DEFAULT};

fn name(name: &str) -> AccountName {
    name.parse().unwrap()
}

#[test]
fn a_name_is_short_and_has_only_what_a_row_can_show() {
    for good in [
        "a",
        "work",
        "Ümit 2",
        "me@example.org",
        "a-b_c.d+e",
        &"x".repeat(20),
    ] {
        assert_eq!(good.parse::<AccountName>().unwrap().as_str(), good);
    }
    assert_eq!(name("  work ").as_str(), "work");
    for (bad, why) in [
        ("", "it is blank"),
        ("  ", "it is blank"),
        (&*"x".repeat(21), "more than 20 characters"),
        ("a/b", "use only letters"),
        ("a\nb", "use only letters"),
        ("a\x1b", "use only letters"),
        (DEFAULT, "without Nook"),
    ] {
        let refused = bad.parse::<AccountName>().unwrap_err();
        assert!(refused.contains(why), "{refused}");
    }
}

#[test]
fn an_id_has_one_form_because_it_names_a_directory() {
    let id = AccountId::try_from("00c0ffee".to_owned()).unwrap();
    assert_eq!(id.to_string(), "00c0ffee");
    for bad in [
        "",
        "c0ffee",
        "00C0FFEE",
        "+0c0ffee",
        "../c0ffe",
        "000c0ffee",
    ] {
        AccountId::try_from(bad.to_owned()).unwrap_err();
    }
}
