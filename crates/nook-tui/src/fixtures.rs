//! Tasks and screens for the tests.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_core::event::CheckStarted;
use nook_core::protocol::Response;
use nook_core::status::TaskReport;
use nook_core::subscription::{Slots, TaskOverview};
use nook_core::task::{TaskId, TaskState};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use crate::app::{App, Update};
use crate::text::width;
use crate::theme::Scheme;
use crate::view::draw;

/// Text that is hard to draw, cut, and edit, by the name of its language. Its
/// clusters are of one or several code points and up to 3 columns wide.
pub(crate) const LANGUAGES: [(&str, &str); 9] = [
    ("half-width katakana", "ｶﾞｰﾄﾞを直すﾊﾟｰﾄ, ﾍﾟｰｼﾞとﾀﾞｯｼｭ"),
    (
        "Japanese",
        "検索結果を新しい順に並べ替える。カタカナとＡＢＣも混ざる",
    ),
    (
        "Korean",
        "검색 결과를 최신순으로 정렬하고 필터를 추가합니다",
    ),
    ("Chinese", "按时间倒序排列搜索结果，并添加筛选条件"),
    ("Thai", "เรียงผลการค้นหาที่ใหม่ที่สุดไว้ก่อน และเพิ่มตัวกรองน้ำหนัก"),
    ("Hindi", "खोज के परिणामों को नए क्रम में लगाएँ और फ़िल्टर जोड़ें"),
    (
        "split accents",
        "Cafe\u{301} a\u{300} cre\u{300}me bru\u{302}le\u{301}e, カ\u{3099}ート\u{3099}",
    ),
    (
        "a family",
        "👨\u{200d}👩\u{200d}👧 and 👩\u{200d}👩\u{200d}👦\u{200d}👦👨\u{200d}👩\u{200d}👧 👍🏽",
    ),
    ("flags", "🇯🇵🇰🇷🇹🇭🇮🇳 from 🇯🇵 to 🇫🇷"),
];

/// The time of every drawing in the tests.
pub(crate) fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(500_000)
}

/// A task that has been in its state for `seconds`.
pub(crate) fn task(id: u64, state: TaskState, reason: &str, seconds: u64) -> TaskOverview {
    TaskOverview {
        task: TaskReport {
            id: TaskId::new(id).unwrap(),
            branch: format!("nook/{id}"),
            state,
            reason: reason.to_owned(),
        },
        prompt: Some(format!("Task number {id}\nwith a second line")),
        state_since: now() - Duration::from_secs(seconds),
        previous_state: None,
        running_check: None,
    }
}

pub(crate) fn verifying(id: u64, gate: (u32, u32, &str), seconds: u64) -> TaskOverview {
    TaskOverview {
        running_check: Some(CheckStarted {
            name: gate.2.to_owned(),
            number: gate.0,
            total: gate.1,
        }),
        previous_state: Some(TaskState::Running),
        ..task(id, TaskState::Verifying, "the agent exited", seconds)
    }
}

/// An app that has the `tasks`, as after a snapshot.
pub(crate) fn app(scheme: Scheme, tasks: Vec<TaskOverview>) -> App {
    let mut app = App::new("app", scheme);
    app.daemon(Update::Message(Response::Snapshot { seq: 1, tasks }));
    app.daemon(Update::Message(Response::Slots(Slots {
        max_parallel: std::num::NonZeroUsize::new(4),
        used: 0,
    })));
    app
}

/// Draws the app on a screen of `width` and `height`.
pub(crate) fn render(app: &mut App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(app, now(), frame)).unwrap();
    terminal.backend().buffer().clone()
}

/// The text of the screen, one line per row without the spaces at its end.
pub(crate) fn text(buffer: &Buffer) -> String {
    let mut lines = Vec::new();
    for y in 0..buffer.area.height {
        let mut line = String::new();
        let mut covered = 0;
        for x in 0..buffer.area.width {
            // The cells after a wide character belong to it.
            if covered > 0 {
                covered -= 1;
                continue;
            }
            let symbol = buffer[(x, y)].symbol();
            covered = width(symbol).saturating_sub(1);
            line.push_str(symbol);
        }
        lines.push(line.trim_end().to_owned());
    }
    lines.join("\n")
}
