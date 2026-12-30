use super::TaskFile;
use crate::records::queue::Priority;
use crate::records::task::TaskId;
use crate::service::scheduler::{Field, Mistake, Needed, PlannedTask};

/// The line and the message of each mistake.
fn mistakes(file: &TaskFile, found: Vec<Mistake>) -> Vec<String> {
    let mistakes = file.mistakes(found).into_iter();
    mistakes
        .map(|mistake| format!("{}: {}", mistake.line, mistake.message))
        .collect()
}

#[test]
fn an_entry_can_have_everything_that_a_task_can_be_created_with() {
    let file = TaskFile::parse(
        r#"
            [[task]]
            prompt = "Add the table"

            [[task]]
            name = "api"
            prompt = """
            Use the table
            """
            issue = 1_061
            after = ["table", 5]
            priority = "urgent"
            agent = "plain"
            scope = ["src/**", "*.md"]
            branch = "feature/x"
            title = "Use it"
            "#,
    );

    assert_eq!(mistakes(&file, Vec::new()), [""; 0]);
    assert!(file.is_valid());
    let first = PlannedTask {
        prompt: Some("Add the table".to_owned()),
        ..PlannedTask::default()
    };
    let second = PlannedTask {
        name: Some("api".to_owned()),
        prompt: Some("            Use the table\n            ".to_owned()),
        issue: Some(1061),
        read: None,
        after: vec![
            Needed::Name("table".to_owned()),
            Needed::Task(TaskId::new(5).unwrap()),
        ],
        branch: Some("feature/x".to_owned()),
        agent: Some("plain".to_owned()),
        scope: ["src/**", "*.md"].map(|text| text.parse().unwrap()).into(),
        title: Some("Use it".parse().unwrap()),
        priority: Priority::Urgent,
    };
    assert_eq!(file.tasks, [first, second]);
}

#[test]
fn every_mistake_has_its_line_also_those_that_the_daemon_finds() {
    let file = TaskFile::parse(
        r#"color = "red"
[[task]]
name = "a"
prompt = 5
promt = "x"
after = [
  "b",
  0,
  "c",
]

[[task]]
issue = "61"
priority = "high"
scope = ["/src", 1]
title = " "
branch = "x"
agent = true
after = "a"
[[task]]
prompt = "x"
issue = 0
"#,
    );
    assert!(!file.is_valid());
    let found = |task, field| Mistake {
        task,
        field,
        message: format!("found {field:?}"),
    };
    let found = vec![
        found(1, Field::Branch),
        found(1, Field::Name),
        found(0, Field::After(1)),
    ];
    let expected = "\
1: unknown key \"color\"; each task is a [[task]]
4: `prompt`: it has to be a text in quotes
5: unknown key \"promt\"; a task can have name, prompt, issue, after, priority, agent, scope, branch, title
8: `after`: it has to be the name of a task in this file, in quotes, or the number of one that exists
9: found After(1)
12: found Name
13: `issue`: it has to be a number from 1, without quotes
14: `priority`: \"high\" is not one of: low, normal, urgent
15: `scope`: PATTERN
15: `scope`: it has to be a text in quotes
16: `title`: invalid task title \"\": it is blank
17: found Branch
18: `agent`: it has to be a text in quotes
19: `after`: it has to be a list in [ ]
22: `issue`: it has to be a number from 1, without quotes
";
    let pattern = "/src"
        .parse::<nook_protocol::pattern::PathPattern>()
        .unwrap_err();
    let expected = expected.replace("PATTERN", &pattern.to_string());
    assert_eq!(mistakes(&file, found), expected.lines().collect::<Vec<_>>());
    // The daemon does not say again that they have no prompt.
    assert!(file.tasks.iter().all(|task| task.prompt.is_some()));
}

#[test]
fn only_a_mistake_outside_of_an_entry_with_a_name_hides_which_task_it_is_about() {
    let named = "[[task]]\nname = \"a\"\nprompt = 5\npriority = 5\n";
    for (text, is_unclear) in [
        ("[[task]]\nprompt = \"a\"\n".to_owned(), false),
        (named.to_owned(), false),
        (named.repeat(2), false),
        (format!("color = 5\n{named}"), true),
        (format!("{named}[[task]]\nprompt = 5\n"), true),
        ("[[task]]\nname = 5\nprompt = \"a\"\n".to_owned(), true),
        ("task = [5]\n".to_owned(), true),
    ] {
        assert_eq!(TaskFile::parse(&text).is_unclear(), is_unclear, "{text}");
    }
}

#[test]
fn a_file_that_is_not_toml_or_not_a_list_of_tasks_has_no_tasks() {
    let lines = |text: &str| -> Vec<usize> {
        let file = TaskFile::parse(text);
        assert_eq!(file.tasks, [], "{text}");
        let mistakes = file.mistakes(Vec::new()).into_iter();
        mistakes.map(|mistake| mistake.line).collect()
    };
    assert_eq!(
        lines("[[task]]\nname = \nprompt = \"a\"\nbranch = @\n"),
        [2, 4]
    );
    assert_eq!(lines("\n[task]\nprompt = \"a\"\n"), [2]);
    assert_eq!(lines("task = [\n1]\n"), [2]);
    assert_eq!(lines("# nothing\n"), [0; 0]);
}
