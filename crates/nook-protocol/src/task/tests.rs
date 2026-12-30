use strum::VariantArray as _;

use super::{LONGEST_TITLE, TaskId, TaskState, TaskTitle};

#[test]
fn a_task_id_is_read_as_a_number_other_than_0() {
    assert_eq!("12".parse(), Ok(TaskId(12)));
    for (text, error) in [
        ("0", "0 is not a task ID"),
        ("x", "invalid digit found in string"),
        ("", "cannot parse integer from empty string"),
    ] {
        assert_eq!(text.parse::<TaskId>(), Err(error.to_owned()), "{text:?}");
    }
}

#[test]
fn state_names_round_trip() {
    for &state in TaskState::VARIANTS {
        let name = serde_json::Value::from(state.as_str());
        assert_eq!(serde_json::to_value(state).unwrap(), name);
        assert_eq!(serde_json::from_value::<TaskState>(name).unwrap(), state);
    }
    assert!(serde_json::from_str::<TaskState>("\"Running\"").is_err());
}

#[test]
fn a_title_is_one_line_that_github_takes() {
    let title = |text: &str| text.parse::<TaskTitle>().map(String::from);
    assert_eq!(title(" Add \"it\" ").unwrap(), "Add \"it\"");
    let longest = "é".repeat(LONGEST_TITLE);
    assert_eq!(title(&longest).unwrap(), longest);
    for invalid in ["", " \n", "Two\nlines", "\u{1b}[31mRed", &(longest + "é")] {
        assert!(title(invalid).is_err(), "{invalid:?}");
    }
}
