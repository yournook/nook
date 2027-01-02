//! Alone in its process, because the choice is for the whole of it.

use nook_words::{Language, choose, chosen, with_language};

#[test]
fn a_chosen_language_is_that_of_every_thread_that_has_none_of_its_own() {
    assert_eq!(chosen(), Language::English);
    choose(Language::German);
    let elsewhere = std::thread::spawn(chosen).join().unwrap();
    assert_eq!([chosen(), elsewhere], [Language::German; 2]);
    assert_eq!(with_language(Language::French, chosen), Language::French);
    assert_eq!(chosen(), Language::German);
}
