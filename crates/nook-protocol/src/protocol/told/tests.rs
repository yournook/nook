use serde_json::Value;

use crate::protocol::samples::features;

/// How often the JSON `value` has a field `name`, at any depth.
fn count(value: &Value, name: &str) -> usize {
    match value {
        Value::Object(fields) => {
            let inner = fields.values().map(|value| count(value, name));
            usize::from(fields.contains_key(name)) + inner.sum::<usize>()
        }
        Value::Array(values) => values.iter().map(|value| count(value, name)).sum(),
        _ => 0,
    }
}

/// Or the task would say why it waited once, and not why it waits.
#[test]
fn each_task_that_an_answer_tells_of_is_found() {
    let mut found = 0;
    let responses = features().into_iter();
    for mut response in responses.flat_map(|(_, samples)| samples.responses) {
        // Of all that is in an answer, only a task report has this field.
        let told = count(&serde_json::to_value(&response).unwrap(), "about_earlier");
        assert_eq!(response.tasks_mut().len(), told, "{response:?}");
        found += told;
    }
    assert!(found > 0);
}

#[test]
fn the_project_of_each_request_about_one_is_found() {
    let requests = features().into_iter();
    for request in requests.flat_map(|(_, samples)| samples.requests) {
        let sent = serde_json::to_value(&request).unwrap();
        let project = request.project().map(ToString::to_string);
        assert_eq!(project.as_deref(), sent["project"].as_str(), "{request:?}");
    }
}
