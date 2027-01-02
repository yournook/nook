//! The lines are as Claude Code 2.1.358 wrote them, without what nobody reads here.

use std::os::unix::fs::symlink;
use std::path::Path;

use crate::claude_code::ClaudeCode;
use crate::claude_code::tokens::subagents;
use crate::file::Reading;
use crate::tokens::tests::{Dir, WIDE, shown, time};
use crate::{Adapter as _, Amount, ReadLimit, RunRecords, SpokenIn, Tokens};

const SINCE: &str = "2027-01-02T08:10:00Z";
const ONE: &str = "7f0c.jsonl";

fn user(minute: u32) -> String {
    format!(
        r#"{{"parentUuid":null,"message":{{"role":"user","content":"fix it"}},"type":"user","timestamp":"2027-01-02T08:{minute:02}:00.000Z"}}"#
    ) + "\n"
}

/// With `input`, and 10, 20, 30, and 4 for what it read from the cache, wrote to it, put out, and
/// thought.
fn answer(minute: u32, id: &str, model: &str, input: u64) -> String {
    format!(
        r#"{{"message":{{"id":"{id}","role":"assistant","model":"{model}","content":[],"stop_reason":"end_turn","usage":{{"input_tokens":{input},"cache_creation_input_tokens":20,"cache_read_input_tokens":10,"output_tokens":30,"output_tokens_details":{{"thinking_tokens":4}}}}}},"requestRef":"of-{id}","type":"assistant","timestamp":"2027-01-02T08:{minute:02}:01.000Z"}}"#
    ) + "\n"
}

/// An attempt to get the answer `id`.
fn request(minute: u32, id: &str) -> String {
    format!(
        r#"{{"type":"api-request","id":"of-{id}","timestamp":"2027-01-02T08:{minute:02}:00.500Z"}}"#
    ) + "\n"
}

/// The sums of `answers` like those, which had `input` in all.
fn sums(answers: u64, input: u64, cost: f64) -> String {
    let [read, written, output, thinking] = [10, 20, 30, 4].map(|each| each * answers);
    format!(
        r#"{{"type":"cost-state","sessionId":"7f0c","totalCostUSD":{cost},"modelUsage":{{"m":{{"inputTokens":{input},"outputTokens":{output},"thinkingTokens":{thinking},"cacheReadInputTokens":{read},"cacheCreationInputTokens":{written},"costUSD":{cost}}}}},"hasUnknownModelCost":false}}"#
    ) + "\n"
}

fn read(dir: &Dir, names: &[&str], is_whole: bool) -> Tokens {
    let paths: Vec<_> = names.iter().map(|name| dir.path().join(name)).collect();
    let conversations = paths.iter().map(|path| SpokenIn {
        session: "7f0c",
        transcript: Some(path),
    });
    ClaudeCode
        .tokens(&RunRecords {
            conversations: &conversations.collect::<Vec<_>>(),
            files: Path::new("/gone"),
            since: time(SINCE),
            is_whole,
            limit: WIDE,
        })
        .unwrap()
}

/// `read` of a transcript with these lines.
fn read_lines(lines: &[String], is_whole: bool) -> Tokens {
    let dir = Dir::new("claude-tokens");
    dir.write(ONE, &lines.concat());
    read(&dir, &[ONE], is_whole)
}

#[test]
fn the_sums_at_the_end_are_exact_and_an_answer_counts_once() {
    let one = answer(11, "msg_1", "m", 100);
    let lines = [user(11), one.clone(), one, sums(2, 150, 0.5)];
    let tokens = read_lines(&lines, true);
    // A subagent or a compaction used the rest.
    assert_eq!(shown(&tokens), "270 150 20 40 60 8");
    assert_eq!(tokens.cost_micro_usd, Amount::exactly(500_000));

    // #607: "Claude Code writes the same answer in several lines".
    let tokens = read_lines(&lines[..3], true);
    assert_eq!(shown(&tokens), "160+ 100+ 10+ 20+ 30+ 4+");
    assert_eq!(tokens.cost_micro_usd, Amount::UNKNOWN);
}

/// #607: "a transcript holds the earlier runs too".
#[test]
fn an_earlier_run_of_the_conversation_does_not_count() {
    let earlier = [user(1), answer(1, "msg_1", "m", 100), sums(1, 100, 0.25)];
    let own = [user(11), answer(11, "msg_2", "m", 7), sums(2, 107, 1.0)];
    let all = [earlier.as_slice(), &own].concat();
    let tokens = read_lines(&all, true);
    assert_eq!(shown(&tokens), "67 7 10 20 30 4");
    assert_eq!(tokens.cost_micro_usd, Amount::exactly(750_000));

    // Without the sums at the end, such as after a SIGKILL.
    let tokens = read_lines(&all[..5], false);
    assert_eq!(shown(&tokens), "67+ 7+ 10+ 20+ 30+ 4+");
    // Nothing of this run is there.
    assert_eq!(read_lines(&earlier, true), Tokens::UNKNOWN);
}

#[test]
fn what_was_cut_off_makes_the_numbers_a_lower_bound() {
    let (begin, one) = (user(11), answer(11, "msg_1", "m", 100));
    let sums = |answers, input| sums(answers, input, 0.5);
    let two = answer(12, "msg_2", "m", 1);
    for (lines, is_whole, expected) in [
        // Somebody stopped it.
        (
            vec![begin.clone(), one.clone(), sums(1, 100)],
            false,
            "160+ 100+ 10+ 20+ 30+ 4+",
        ),
        // An answer came after the sums.
        (
            vec![begin.clone(), one.clone(), sums(1, 100), two.clone()],
            true,
            "221+ 101+ 20+ 40+ 60+ 8+",
        ),
        // The sums are larger all the same, because a compaction is only in them.
        (
            vec![begin.clone(), one.clone(), sums(3, 300), two.clone()],
            true,
            "480+ 300+ 30+ 60+ 90+ 12+",
        ),
        // The sums lack one.
        (
            vec![begin.clone(), one.clone(), two, sums(1, 100)],
            true,
            "221+ 101+ 20+ 40+ 60+ 8+",
        ),
    ] {
        let tokens = read_lines(&lines, is_whole);
        assert_eq!(shown(&tokens), expected, "{lines:?}");
        assert_eq!(tokens.cost_micro_usd, Amount::at_least(500_000));
    }
}

#[test]
fn a_cost_that_lacks_a_model_is_a_lower_bound() {
    let sums = sums(1, 100, 0.5).replace("Cost\":false", "Cost\":true");
    let tokens = read_lines(&[user(11), answer(11, "msg_1", "m", 100), sums], true);
    assert_eq!(shown(&tokens), "160 100 10 20 30 4");
    assert_eq!(tokens.cost_micro_usd, Amount::at_least(500_000));
}

/// #607: "Subagents of the agent count".
#[test]
fn the_answers_of_subagents_count_also_without_the_sums() {
    let dir = Dir::new("claude-subagent");
    dir.write(ONE, &(user(11) + &answer(11, "msg_1", "m", 100)));
    let of_subagent = answer(9, "msg_0", "m", 1000) + &answer(12, "msg_2", "m", 1);
    dir.write("7f0c/subagents/agent-a1.jsonl", &of_subagent);
    dir.write(
        "7f0c/subagents/agent-a1.meta.json",
        &answer(12, "x", "m", 1),
    );
    assert_eq!(
        shown(&read(&dir, &[ONE], false)),
        "221+ 101+ 20+ 40+ 60+ 8+"
    );
}

#[test]
fn what_claude_code_says_itself_is_no_answer() {
    let error = answer(12, "0fb2", "<synthetic>", 0);
    let lines = [
        user(11),
        answer(11, "msg_1", "m", 100),
        sums(1, 100, 0.5),
        error.clone(),
    ];
    assert_eq!(shown(&read_lines(&lines, true)), "160 100 10 20 30 4");
    assert_eq!(read_lines(&[user(11), error], false), Tokens::UNKNOWN);
}

#[test]
fn thinking_that_is_not_told_is_unknown() {
    let line =
        answer(11, "msg_1", "m", 100).replace("\"thinking_tokens\":4", "\"thinking_tokens\":0");
    let sums = sums(1, 100, 0.5).replace("\"thinkingTokens\":4", "\"thinkingTokens\":0");
    let tokens = read_lines(&[user(11), line, sums], true);
    assert_eq!(shown(&tokens), "160 100 10 20 30 -");
}

#[test]
fn an_answer_in_two_conversations_of_a_run_counts_once() {
    let dir = Dir::new("claude-two");
    let one = user(11) + &answer(11, "msg_1", "m", 100);
    dir.write(ONE, &(one.clone() + &sums(1, 100, 0.5)));
    let sums = sums(2, 101, 0.5);
    dir.write("8a1d.jsonl", &(one + &answer(12, "msg_2", "m", 1) + &sums));
    let tokens = read(&dir, &[ONE, "8a1d.jsonl"], true);
    assert_eq!(shown(&tokens), "221+ 101+ 20+ 40+ 60+ 8+");
}

#[test]
fn without_a_transcript_all_is_unknown() {
    let dir = Dir::new("claude-none");
    assert_eq!(read(&dir, &[], true), Tokens::UNKNOWN);
    assert_eq!(read(&dir, &[ONE], true), Tokens::UNKNOWN);
}

/// Its tokens are in no sum, also if Claude Code ends by itself, such as after a SIGTERM.
#[test]
fn a_request_without_an_answer_makes_the_numbers_a_lower_bound() {
    let one = || request(11, "msg_1") + &answer(11, "msg_1", "m", 100);
    let all = |lines: String| read_lines(&[user(11), lines, sums(1, 100, 0.5)], true);
    assert_eq!(shown(&all(one())), "160 100 10 20 30 4");
    let of_earlier_run = request(1, "msg_0") + &one();
    assert_eq!(shown(&all(of_earlier_run)), "160 100 10 20 30 4");
    let open = request(12, "msg_2");
    for lines in [one() + &open, open + &one()] {
        let tokens = all(lines);
        assert_eq!(shown(&tokens), "160+ 100+ 10+ 20+ 30+ 4+");
        assert_eq!(tokens.cost_micro_usd, Amount::at_least(500_000));
    }
    let nothing = [user(11), request(11, "msg_1"), sums(0, 0, 0.0)];
    assert_eq!(read_lines(&nothing, true), Tokens::UNKNOWN);
}

/// Claude Code knows only what it was told at the beginning of such an answer.
#[test]
fn an_answer_that_was_cut_off_makes_the_numbers_a_lower_bound() {
    let whole = answer(11, "msg_1", "m", 100);
    let cut = whole.replace("\"end_turn\"", "null");
    let all = |lines: String| shown(&read_lines(&[user(11), lines, sums(1, 100, 0.5)], true));
    assert_eq!(all(cut.clone()), "160+ 100+ 10+ 20+ 30+ 4+");
    assert_eq!(all(cut + &whole), "160 100 10 20 30 4");
}

#[test]
fn a_line_that_nobody_can_read_makes_the_numbers_a_lower_bound() {
    let one = answer(11, "msg_1", "m", 100);
    for line in [
        "{\"type\":\"assi\n".to_owned(),
        request(12, "msg_1").replace("\"id\"", "\"name\""),
        one.replace("\"input_tokens\"", "\"input\""),
        sums(1, 100, 0.5).replace("modelUsage", "models"),
    ] {
        let tokens = read_lines(
            &[user(11), one.clone(), line.clone(), sums(1, 100, 0.5)],
            true,
        );
        assert_eq!(shown(&tokens), "160+ 100+ 10+ 20+ 30+ 4+", "{line}");
    }
}

#[test]
fn a_directory_of_subagents_is_not_listed_beyond_the_limit() {
    let dir = Dir::new("claude-limit");
    dir.write("7f0c/subagents/agent-a1.jsonl", "");
    let found = |bytes| {
        let reading = Reading::within(ReadLimit { bytes, ..WIDE });
        let found = subagents(&dir.path().join(ONE), &reading).len();
        (found, reading.has_all())
    };
    assert_eq!(found(1), (1, true));
    assert_eq!(found(0), (0, false));
}

/// What the agent itself used is known all the same.
#[test]
fn subagents_that_cannot_be_read_make_the_numbers_a_lower_bound() {
    let lines = user(11) + &answer(11, "msg_1", "m", 100) + &sums(1, 100, 0.5);
    let (exact, at_least) = ("160 100 10 20 30 4", "160+ 100+ 10+ 20+ 30+ 4+");
    for (is_dir, expected) in [
        (None, exact),
        (Some(true), at_least),
        (Some(false), at_least),
    ] {
        let dir = Dir::new("claude-loop");
        dir.write(ONE, &lines);
        let subagents = dir.path().join("7f0c/subagents");
        // Nobody can open a link to itself.
        let itself = match is_dir {
            None => None,
            Some(true) => Some(subagents),
            Some(false) => Some(subagents.join("agent-a1.jsonl")),
        };
        if let Some(itself) = itself {
            std::fs::create_dir_all(itself.parent().unwrap()).unwrap();
            symlink(&itself, &itself).unwrap();
        }
        assert_eq!(shown(&read(&dir, &[ONE], true)), expected, "{is_dir:?}");
    }
}
