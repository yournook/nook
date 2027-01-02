use super::*;

fn listed(projects: &str, groups: &[(&str, &str)]) -> Vec<String> {
    let projects: Vec<char> = projects.chars().collect();
    let groups: Vec<(&str, Vec<char>)> = { groups.iter() }
        .map(|(name, members)| (*name, members.chars().collect()))
        .collect();
    let rows = rows(&projects, |project| {
        let group = groups.iter().find(|(_, members)| members.contains(project));
        group.map(|(name, members)| (*name, &members[..]))
    });
    let said = rows.into_iter().map(|row| {
        let number = row.number.map_or("-".to_owned(), |it| it.to_string());
        let indent = if row.is_member { " " } else { "" };
        match row.place {
            Place::Project(project) => format!("{indent}{number} {project}"),
            Place::Group(group) => format!("{indent}{number} {group}"),
        }
    });
    said.collect()
}

#[test]
fn a_group_stands_where_its_first_project_would_and_its_projects_have_two_digits() {
    assert_eq!(
        listed("abcde", &[("tools", "e"), ("shop", "bd")]),
        ["1 a", "2 shop", " 21 b", " 22 d", "3 c", "4 tools", " 41 e"]
    );
}

#[test]
fn the_tenth_place_and_the_tenth_project_of_a_group_have_no_number() {
    let rows = listed("abcdefghijk", &[("shop", "abcdefghij")]);
    assert_eq!(rows[9..], [" 19 i", " - j", "2 k"]);

    let rows = listed("abcdefghijk", &[("shop", "jk")]);
    assert_eq!(rows[8..], ["9 i", "- shop", " - j", " - k"]);

    let many: String = ('\u{4e00}'..).take(300).collect();
    assert!(
        listed(&many, &[])[9..]
            .iter()
            .all(|row| row.starts_with('-'))
    );
}
