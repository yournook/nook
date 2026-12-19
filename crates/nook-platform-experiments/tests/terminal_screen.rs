use std::num::NonZeroU16;
use std::process::Command;
use std::time::Duration;

use nook_platform_experiments::{TerminalSession, report};
use vt100::{Parser, Screen};

const EXPERIMENT: &str = "terminal-screen";
const DEADLINE: Duration = Duration::from_secs(10);
const SMALL: (u16, u16) = (6, 20);
const LARGE: (u16, u16) = (10, 30);

fn size((rows, cols): (u16, u16)) -> (NonZeroU16, NonZeroU16) {
    let size = |value| NonZeroU16::new(value).expect("a size is not 0");
    (size(rows), size(cols))
}

fn parser(at: (u16, u16)) -> Parser {
    let (rows, cols) = size(at);
    Parser::new(rows, cols, 100)
}

/// Everything a person sees, and the modes that decide what a key or the mouse
/// sends.
fn seen(screen: &Screen) -> (String, (u16, u16), bool) {
    (
        screen.state_formatted(),
        screen.cursor_position(),
        screen.alternate_screen(),
    )
}

/// Draws colors and wide characters, then waits for a line and draws again.
const PROGRAM: &str = r"
printf 'before\033[?1049h\033[2J\033[H\033[1;31mred\033[0m 日本語\r\n'
printf 'a line that is longer than the screen'
read -r line
printf '\033[38;2;1;2;3mafter\033[0m\033[2;4r\033[4;1H\n並ぶ\0337\033[?1002h\033[?2004h'
";

#[tokio::test]
async fn the_recording_restores_the_screen_only_with_its_sizes() {
    let mut command = Command::new("sh");
    command.args(["-c", PROGRAM]);
    let mut session = TerminalSession::start(command, SMALL.0, SMALL.1);
    session.read_text(DEADLINE, "than the screen").await;
    let resized_at = session.output.len();
    session.resize(LARGE.0, LARGE.1);
    session.send(b"\r").await;
    session.read_text(DEADLINE, "\x1b[?2004h").await;
    let (first, second) = session.output.split_at(resized_at);

    let mut live = parser(SMALL);
    live.process(first);
    let (rows, cols) = size(LARGE);
    live.screen_mut().set_size(rows, cols);
    live.process(second);
    let contents = live.screen().contents();
    assert!(contents.contains("red 日本語"), "{contents:?}");
    assert!(contents.contains("並ぶ"), "{contents:?}");

    let mut replayed = parser(SMALL);
    for byte in first {
        replayed.process(&[*byte]);
    }
    replayed.screen_mut().set_size(rows, cols);
    for byte in second {
        replayed.process(&[*byte]);
    }
    assert_eq!(seen(replayed.screen()), seen(live.screen()));
    report(
        EXPERIMENT,
        "the recording with its size changes, fed byte by byte, gives the same screen",
    );

    let mut without_sizes = parser(LARGE);
    without_sizes.process(&session.output);
    assert_ne!(seen(without_sizes.screen()), seen(live.screen()));
    report(
        EXPERIMENT,
        "the recording at its last size only gives another screen",
    );
}

struct Case {
    name: &'static str,
    /// Output before the client connects, and after.
    before: &'static [u8],
    after: &'static [u8],
    /// Whether a snapshot is enough to go on from.
    restored: bool,
}

const CASES: [Case; 8] = [
    Case {
        name: "colors and wide characters",
        before: "\x1b[1;31mred\x1b[0m 日本語\x1b[4m".as_bytes(),
        after: "並ぶ".as_bytes(),
        restored: true,
    },
    Case {
        name: "cursor at the end of a full line",
        before: b"12345678901234567890",
        after: b"next",
        restored: true,
    },
    Case {
        name: "hidden cursor, mouse, and paste modes",
        before: b"\x1b[?25l\x1b[?1003h\x1b[?1006h\x1b[?2004h",
        after: b"text",
        restored: true,
    },
    Case {
        name: "alternate screen",
        before: b"shell\x1b[?1049h\x1b[2J\x1b[Hagent",
        after: b"\x1b[?1049l",
        restored: false,
    },
    Case {
        name: "scroll region",
        before: b"a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r\x1b[4;1H",
        after: b"\nnext",
        restored: false,
    },
    Case {
        name: "saved cursor",
        before: b"\x1b[3;3H\x1b7\x1b[H",
        after: b"\x1b8next",
        restored: false,
    },
    Case {
        name: "character cut in two",
        before: b"\xe6\x97",
        after: b"\xa5",
        restored: false,
    },
    Case {
        name: "escape sequence cut in two",
        before: b"\x1b[3",
        after: b"1mred",
        restored: false,
    },
];

#[test]
fn a_snapshot_is_not_enough_to_go_on_from() {
    for case in &CASES {
        let mut live = parser(SMALL);
        live.process(case.before);
        let mut late = parser(SMALL);
        late.process(live.screen().state_formatted().as_bytes());
        assert_eq!(
            late.screen().state_formatted(),
            live.screen().state_formatted(),
            "{}",
            case.name
        );

        live.process(case.after);
        late.process(case.after);
        let restored = seen(late.screen()) == seen(live.screen());
        report(
            EXPERIMENT,
            &format!("snapshot, then more output: {} = {restored}", case.name),
        );
        assert_eq!(restored, case.restored, "{}", case.name);
    }
}
