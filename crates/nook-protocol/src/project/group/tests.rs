use super::GroupName;

fn name(name: &str) -> GroupName {
    name.parse().unwrap()
}

#[test]
fn names_that_look_the_same_are_the_same() {
    let shop = name("Café Shop");
    for same in [
        "café shop",
        " CAFÉ  SHOP ",
        "Cafe\u{301} Shop",
        "Ｃａｆé\u{3000}Ｓｈｏｐ",
        "Caf\u{200b}é Shop\u{202e}",
    ] {
        assert!(shop.looks_like(same), "{same:?}");
    }
    for other in ["Cafe Shop", "CaféShop", "Café Shop 2"] {
        assert!(!shop.looks_like(other), "{other:?}");
    }
    assert!(name("ΟΔΟΣ").looks_like("οδος"));
    assert!(name("ショップ").looks_like("ｼｮｯﾌﾟ"));
}

#[test]
fn a_name_has_something_to_see_and_no_control_character() {
    for (given, kept) in [(" 店 🛒 ", "店 🛒"), ("a/b", "a/b"), ("متجر", "متجر")] {
        assert_eq!(name(given).as_str(), kept);
    }
    for (wrong, why) in [
        ("", "it is blank"),
        ("\u{3000}", "it is blank"),
        ("\u{200b}", "it is blank"),
        ("a\nb", "it contains a control character"),
        ("a\u{1b}[31m", "it contains a control character"),
        ("No  Group", "that is what a project without a group says"),
    ] {
        let error = wrong.parse::<GroupName>().unwrap_err().to_string();
        assert!(error.ends_with(why), "{error}");
    }
}
