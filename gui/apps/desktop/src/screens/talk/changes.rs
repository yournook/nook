//! What the agent has changed since the conversation began, as lines.

use std::sync::Arc;

use gpui::SharedString;
use nook_app_model::clean::one_line;
use nook_app_model::diff::{self, Patch};
use nook_app_model::nook_protocol::changes::{Change, ChangesSoFar, Content, FileSoFar, MAX_FILE};
use nook_words::say;

use crate::screens::task::sources::Diff;

const MB: u64 = 1024 * 1024;

/// Each file with its name, and why there are no lines of it.
#[must_use]
pub fn so_far(changes: &ChangesSoFar) -> Diff {
    let (mut files, mut headings) = (Vec::new(), Vec::new());
    for file in &changes.files {
        let (read, why) = read(file);
        let mark = match file.change {
            Change::Added => 'A',
            Change::Modified => 'M',
            Change::Deleted => 'D',
        };
        let counts = match &file.content {
            Content::Lines { added, deleted, .. } => format!("  +{added} −{deleted}"),
            _ => String::new(),
        };
        headings.push((
            format!("{mark} {}{counts}", one_line(&file.path)).into(),
            why,
        ));
        files.push(read);
    }
    Diff::with_headings(Arc::new(Patch { files }), headings)
}

fn read(file: &FileSoFar) -> (diff::FileDiff, Option<SharedString>) {
    // The daemon leaves out the header, which is the same for every file here.
    let mut bytes = b"diff --git a/file b/file\n".to_vec();
    let why = match &file.content {
        Content::Lines { patch, .. } => {
            bytes.extend(patch);
            None
        }
        Content::Binary => Some(say!(
            "Not shown: binary, or larger than {size} MB.",
            size = MAX_FILE / MB
        )),
        Content::TooLarge { bytes } => Some(say!(
            "Not shown: too large with {size} MB.",
            size = bytes.div_ceil(MB)
        )),
        Content::Repository => Some(say!("Not shown: a Git repository of its own.").to_owned()),
        Content::Unreadable => Some(say!("Not shown: it cannot be read.").to_owned()),
    };
    let mut read = Patch::parse(&bytes).files.remove(0);
    read.path.clone_from(&file.path);
    (read, why.map(Into::into))
}

#[cfg(test)]
mod tests {
    use nook_app_model::nook_protocol::changes::{Change, ChangesSoFar, Content, FileSoFar};

    use super::so_far;
    use crate::ui::lines::{Side, Source as _};
    use crate::ui::theme::Theme;

    #[test]
    fn every_file_has_its_name_and_its_lines_or_why_there_are_none() {
        let file = |path: &str, change, content| FileSoFar {
            path: path.to_owned(),
            change,
            content,
        };
        let patch = b"@@ -1,2 +1,2 @@ fn a() {\n one\n-two\n+zwei\n".to_vec();
        let lines = Content::Lines {
            added: 1,
            deleted: 1,
            patch,
        };
        let files = vec![
            file("src/a.rs", Change::Modified, lines),
            file("logo.png", Change::Added, Content::Binary),
        ];
        let diff = so_far(&ChangesSoFar { files, total: 2 });
        let theme = Theme::light();
        let text = |at| diff.line(at, &theme).cells[0].text.to_string();
        let all: Vec<_> = (0..diff.count()).map(text).collect();
        assert_eq!(all[0], "M src/a.rs  +1 −1");
        assert_eq!(all[2..5], ["one", "two", "zwei"]);
        assert_eq!(all[5], "A logo.png");
        assert!(all[6].starts_with("Not shown: binary"), "{}", all[6]);
        assert_eq!(diff.text(4, Side::Right).as_deref(), Some("zwei"));
    }
}
