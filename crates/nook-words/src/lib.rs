//! What nook says to a person, in the language that the person has chosen.
//!
//! The English text is in the code, and it is the key to the others: `say!("Approve task {id}?",
//! id)` looks up this very text in `languages/ja.toml`. A program that never [chooses](choose) a
//! language says everything in English. That is so for the daemon and the command line, whose output
//! other programs read.
//!
//! Nothing may depend on what was said: it is for the eyes of a person only.

mod catalogue;
mod language;
mod template;

pub use catalogue::{Count, counted, said_by_daemon, say_text, say_texts, translation};
pub use language::{
    Language, and, choose, chosen, list, sentence, sentences, with_language, within,
};
pub use template::fill;

/// Says a text. The names in braces are values, by their own name or as `name = value`, and every
/// language can put them elsewhere. They are never translated.
///
/// A text that depends on a number has both English forms, and the number is called `count`:
///
/// ```
/// use nook_words::say;
/// let (id, files) = (7, 3);
/// assert_eq!(say!("Approve task {id}?", id), "Approve task 7?");
/// assert_eq!(
///     say!(one "{count} file of task {id}", many "{count} files of task {id}", count = files, id),
///     "3 files of task 7",
/// );
/// ```
///
/// The same English can be two texts elsewhere. Then a note tells them apart. It is a part of the key
/// in the catalogue, `"Open | of a pull request"`, and nobody sees it:
///
/// ```
/// use nook_words::say;
/// assert_eq!(say!("Open", as "of a pull request"), "Open");
/// ```
///
/// A value that is a word of nook, such as the state of a task, has to be said before it is put in.
///
/// Without values it is a `&'static str`, otherwise a `String`.
#[macro_export]
macro_rules! say {
    (one $one:literal, many $many:literal, count = $count:expr
        $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
        let count = $count;
        let form = match count {
            0 => $crate::Count::None,
            1 => $crate::Count::One,
            _ => $crate::Count::Many,
        };
        match $crate::counted($many, form) {
            Some(said) => $crate::fill(said, &[
                ("count", &count as &dyn ::std::fmt::Display),
                $((stringify!($name), &$crate::value!($name $(= $value)?)),)*
            ]),
            None if form == $crate::Count::One => {
                format!($one, count = count $(, $name = $crate::value!($name $(= $value)?))*)
            }
            None => format!($many, count = count $(, $name = $crate::value!($name $(= $value)?))*),
        }
    }};
    ($text:literal, as $note:literal $(, $($value:tt)*)?) => {
        $crate::say!(@ (concat!($text, " | ", $note)) $text $(, $($value)*)?)
    };
    ($text:literal $(, $($value:tt)*)?) => {
        $crate::say!(@ ($text) $text $(, $($value)*)?)
    };
    (@ ($key:expr) $text:literal $(,)?) => {
        $crate::translation($key).unwrap_or($text)
    };
    (@ ($key:expr) $text:literal $(, $name:ident $(= $value:expr)?)+ $(,)?) => {
        match $crate::translation($key) {
            Some(said) => $crate::fill(said, &[
                $((stringify!($name), &$crate::value!($name $(= $value)?)
                    as &dyn ::std::fmt::Display),)+
            ]),
            None => format!($text, $($name = $crate::value!($name $(= $value)?)),+),
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! value {
    ($name:ident) => {
        $name
    };
    ($name:ident = $value:expr) => {
        $value
    };
}
