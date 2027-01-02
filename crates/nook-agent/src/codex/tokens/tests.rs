//! The lines are as Codex 0.180.0 wrote them, without what nobody reads here.

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::codex::Codex;
use crate::codex::tokens::{changed_next_to, entries};
use crate::file::Reading;
use crate::tokens::tests::{Dir, WIDE, shown, time};
use crate::{Adapter as _, Amount, ReadLimit, RunRecords, SpokenIn, Tokens};

const ROOT: &str = "01a2d576-3361-7701-8871-b41fd3533971";
const OTHER: &str = "01a2d576-9999-7701-8871-b41fd3533971";
const RECORD: &str = "sessions/2027/01/02/rollout-a.jsonl";

fn meta(session: &str) -> String {
    format!(
        r#"{{"timestamp":"2027-01-02T08:00:00.000Z","type":"session_meta","payload":{{"session_id":"{session}","id":"x"}}}}"#
    ) + "\n"
}

/// 600 of the input were read from the cache, and 100 written to it.
fn answer(minute: u32, id: &str, input: u64) -> String {
    format!(
        r#"{{"timestamp":"2027-01-02T08:{minute:02}:00.000Z","type":"token_usage_record","payload":{{"session_id":"{ROOT}","response_id":"{id}","model":"m","usage":{{"input_tokens":{input},"cached_input_tokens":600,"cache_write_input_tokens":100,"output_tokens":50,"reasoning_output_tokens":20,"total_tokens":0}}}}}}"#
    ) + "\n"
}

fn event(minute: u32, kind: &str) -> String {
    format!(
        r#"{{"timestamp":"2027-01-02T08:{minute:02}:00.000Z","type":"event_msg","payload":{{"type":"{kind}"}}}}"#
    ) + "\n"
}

/// A request is over.
fn end(minute: u32) -> String {
    event(minute, "token_count")
}

fn compacted(minute: u32) -> String {
    format!(
        r#"{{"timestamp":"2027-01-02T08:{minute:02}:00.000Z","type":"compacted","payload":{{"message":"all"}}}}"#
    ) + "\n"
}

/// `read` of the record of the agent with these lines.
fn read_lines(lines: &[String]) -> Tokens {
    let dir = Dir::new("codex-lines");
    dir.write(RECORD, &(meta(ROOT) + &lines.concat()));
    read(&dir, true)
}

const ONE: &str = "1050 300 600 100 50 20";
const AT_LEAST_ONE: &str = "1050+ 300+ 600+ 100+ 50+ 20+";

fn read(dir: &Dir, is_whole: bool) -> Tokens {
    let conversation = SpokenIn {
        session: ROOT,
        transcript: Some(&dir.path().join(RECORD)),
    };
    read_in(&[conversation], is_whole)
}

fn read_in(conversations: &[SpokenIn<'_>], is_whole: bool) -> Tokens {
    read_within(WIDE, conversations, is_whole)
}

fn read_within(limit: ReadLimit, conversations: &[SpokenIn<'_>], is_whole: bool) -> Tokens {
    Codex
        .tokens(&RunRecords {
            conversations,
            files: Path::new("/gone"),
            since: time("2027-01-02T08:10:00Z"),
            is_whole,
            limit,
        })
        .unwrap()
}

/// #607: "Resumed conversations must not be counted twice".
#[test]
fn only_the_answers_of_this_run_count_and_the_cache_is_no_input() {
    let dir = Dir::new("codex-tokens");
    let earlier = answer(1, "resp_1", 9000);
    let lines = [
        meta(ROOT),
        earlier,
        // In the moment in which the run began.
        answer(10, "resp_2", 1000),
        answer(12, "resp_3", 800),
    ];
    dir.write(RECORD, &lines.concat());
    let tokens = read(&dir, true);
    assert_eq!(shown(&tokens), "1900 400 1200 200 100 40");
    assert_eq!(tokens.cost_micro_usd, Amount::UNKNOWN);
    assert_eq!(shown(&read(&dir, false)), "1900+ 400+ 1200+ 200+ 100+ 40+");
}

/// #607: "Subagents of the agent count".
#[test]
fn the_records_of_subagents_count_and_those_of_other_agents_do_not() {
    let dir = Dir::new("codex-subagents");
    dir.write(RECORD, &(meta(ROOT) + &answer(11, "resp_1", 1000)));
    // It is from another day, and can have a copy of an answer.
    let of_subagent = meta(ROOT) + &answer(11, "resp_1", 1000) + &answer(12, "resp_2", 800);
    dir.write("sessions/2026/12/31/rollout-b.jsonl", &of_subagent);
    let of_other = meta(OTHER) + &answer(12, "resp_3", 5000);
    dir.write("sessions/2027/01/02/rollout-c.jsonl", &of_other);
    // It did not change in this run.
    let old = dir.write(
        "sessions/2026/12/31/rollout-d.jsonl",
        &(meta(ROOT) + &answer(13, "resp_4", 5000)),
    );
    let before = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    let old = std::fs::File::options().write(true).open(old).unwrap();
    old.set_modified(before).unwrap();
    assert_eq!(shown(&read(&dir, true)), "1900 400 1200 200 100 40");
}

/// It is from the source of Codex (`RawResponseCompletedEvent`), because no review was tried.
fn review(minute: u32, id: &str, kind: &str) -> String {
    format!(
        r#"{{"timestamp":"2027-01-02T08:{minute:02}:00.000Z","type":"event_msg","payload":{{"type":"{kind}","response_id":"{id}","guardian":{{"parent_turn_id":"t","model":"m"}},"token_usage":{{"input_tokens":800,"cached_input_tokens":600,"cache_write_input_tokens":100,"output_tokens":50,"reasoning_output_tokens":20,"total_tokens":0}}}}}}"#
    ) + "\n"
}

/// Otherwise the numbers say that they are all, and are not.
#[test]
fn the_reviews_of_operations_count_once() {
    let dir = Dir::new("codex-reviews");
    let completed = "raw_response_completed";
    let lines = [
        meta(ROOT),
        review(1, "resp_1", completed),
        answer(11, "resp_2", 1000),
        review(12, "resp_3", completed),
        // The reviewer can have a record of its own, with the same answer.
        answer(12, "resp_3", 800),
        review(13, "resp_4", completed),
        review(14, "resp_5", "token_count"),
    ];
    dir.write(RECORD, &lines.concat());
    assert_eq!(shown(&read(&dir, true)), "2750 500 1800 300 150 60");
}

/// Without a number about the cache, the input can have it in it.
#[test]
fn what_codex_was_not_told_is_unknown_and_the_total_and_the_output_are_not() {
    let whole = answer(11, "resp_1", 1000);
    let without_read = whole.replace(":600", ":0");
    let without_write = whole.replace(":100,", ":0,");
    let without_both = without_read.replace(":100,", ":0,").replace(":20,", ":0,");
    for (line, expected) in [
        (without_read, "1050 900c - 100 50 20"),
        (without_write, "1050 400c 600 - 50 20"),
        (without_both, "1050 1000c - - 50 -"),
    ] {
        assert_eq!(shown(&read_lines(&[line])), expected);
    }
}

#[test]
fn a_record_without_such_lines_says_nothing() {
    let dir = Dir::new("codex-old");
    assert_eq!(read(&dir, true), Tokens::UNKNOWN);
    dir.write(RECORD, &meta(ROOT));
    assert_eq!(read(&dir, true), Tokens::UNKNOWN);
}

#[test]
fn a_conversation_without_a_transcript_makes_the_numbers_a_lower_bound() {
    let dir = Dir::new("codex-two");
    let path = dir.write(RECORD, &(meta(ROOT) + &answer(11, "resp_1", 1000)));
    let known = SpokenIn {
        session: ROOT,
        transcript: Some(&path),
    };
    let unknown = SpokenIn {
        session: OTHER,
        transcript: None,
    };
    assert_eq!(read_in(&[unknown], true), Tokens::UNKNOWN);
    let tokens = read_in(&[known, unknown], true);
    assert_eq!(shown(&tokens), AT_LEAST_ONE);
}

#[test]
fn a_request_without_an_answer_makes_the_numbers_a_lower_bound() {
    let one = || answer(11, "resp_1", 1000);
    for (lines, expected) in [
        (vec![one(), end(11)], ONE),
        (vec![end(9), one(), end(11)], ONE),
        // It was tried again, or not.
        (vec![end(11), one(), end(12)], AT_LEAST_ONE),
        (vec![one(), end(11), end(12)], AT_LEAST_ONE),
        // Somebody stopped Codex, which ends by itself then.
        (
            vec![one(), end(11), event(12, "turn_aborted")],
            AT_LEAST_ONE,
        ),
        (vec![end(11)], "- - - - - -"),
    ] {
        assert_eq!(shown(&read_lines(&lines)), expected, "{lines:?}");
    }
}

/// Otherwise no run with one is exact.
#[test]
fn the_ends_around_a_summary_are_no_requests_without_an_answer() {
    let summary = || answer(12, "resp_2", 1000);
    let by_codex = || vec![end(12), summary(), end(12), compacted(12), end(12)];
    let by_server = || vec![summary(), compacted(12), end(12)];
    let (whole, at_least) = ("2100 600 1200 200 100 40", "2100+ 600+ 1200+ 200+ 100+ 40+");
    for (compaction, before, after, expected) in [
        (by_codex(), vec![], vec![], whole),
        (by_server(), vec![], vec![], whole),
        // A request before it, the one for the summary, or one after it broke off.
        (by_codex(), vec![end(11)], vec![], at_least),
        (by_server(), vec![end(11)], vec![], at_least),
        (by_codex(), vec![], vec![end(13)], at_least),
        (by_server(), vec![], vec![end(13)], at_least),
    ] {
        let first = vec![answer(11, "resp_1", 1000), end(11)];
        let lines = [first, before, compaction, after].concat();
        assert_eq!(shown(&read_lines(&lines)), expected, "{lines:?}");
    }
}

#[test]
fn a_line_that_nobody_can_read_makes_the_numbers_a_lower_bound() {
    let one = answer(11, "resp_1", 1000);
    for line in [
        "{\"type\":\"tok\n".to_owned(),
        answer(12, "resp_2", 1000).replace("\"input_tokens\"", "\"input\""),
    ] {
        let tokens = read_lines(&[one.clone(), line.clone()]);
        assert_eq!(shown(&tokens), AT_LEAST_ONE, "{line}");
    }
}

#[test]
fn a_record_of_which_nobody_knows_whose_it_is_makes_the_numbers_a_lower_bound() {
    let dir = Dir::new("codex-unknown");
    let lines = meta(ROOT) + &answer(11, "resp_1", 1000);
    dir.write(RECORD, &lines);
    let other = "sessions/2027/01/02/rollout-b.jsonl";
    dir.write(other, &meta(OTHER));
    assert_eq!(shown(&read(&dir, true)), ONE);
    dir.write(other, "{}\n");
    assert_eq!(shown(&read(&dir, true)), AT_LEAST_ONE);

    // Nobody knows where the records of its subagents are.
    let path = dir.write("elsewhere/2027/01/02/rollout-a.jsonl", &lines);
    let conversation = SpokenIn {
        session: ROOT,
        transcript: Some(&path),
    };
    let tokens = read_in(&[conversation], true);
    assert_eq!(shown(&tokens), AT_LEAST_ONE);
}

/// Most records are of other agents, so what the agent itself used is known all the same.
#[test]
fn another_record_that_cannot_be_read_makes_the_numbers_a_lower_bound() {
    let dir = Dir::new("codex-closed-record");
    dir.write(RECORD, &(meta(ROOT) + &answer(11, "resp_1", 1000)));
    let other = dir.write("sessions/2027/01/02/rollout-b.jsonl", &meta(OTHER));
    assert_eq!(shown(&read(&dir, true)), ONE);
    std::fs::set_permissions(&other, Permissions::from_mode(0o000)).unwrap();
    assert_eq!(shown(&read(&dir, true)), AT_LEAST_ONE);
}

#[test]
fn the_record_of_the_agent_is_read_before_all_others() {
    let dir = Dir::new("codex-many");
    let own = meta(ROOT) + &answer(11, "resp_1", 1000);
    let path = dir.write(RECORD, &own);
    for number in 0..20 {
        let other = format!("sessions/2027/01/02/rollout-c{number}.jsonl");
        dir.write(&other, &meta(OTHER));
    }
    let conversation = SpokenIn {
        session: ROOT,
        transcript: Some(&path),
    };
    let limit = ReadLimit {
        bytes: own.len() as u64,
        ..WIDE
    };
    let tokens = read_within(limit, &[conversation], true);
    assert_eq!(shown(&tokens), AT_LEAST_ONE);
}

/// Otherwise the second time could use up the limit.
#[test]
fn a_record_of_two_conversations_is_read_once() {
    let dir = Dir::new("codex-same");
    let own = meta(ROOT) + &answer(11, "resp_1", 1000);
    let path = dir.write(RECORD, &own);
    let conversation = || SpokenIn {
        session: ROOT,
        transcript: Some(&path),
    };
    let limit = ReadLimit {
        bytes: own.len() as u64 + 1,
        ..WIDE
    };
    let once = read_within(limit, &[conversation()], true);
    let twice = read_within(limit, &[conversation(), conversation()], true);
    assert_eq!(shown(&twice), shown(&once));
    assert_ne!(shown(&twice), AT_LEAST_ONE);
}

#[test]
fn the_directories_of_the_records_are_not_listed_beyond_the_limit() {
    let dir = Dir::new("codex-limit");
    let path = dir.write(RECORD, "");
    let found = |bytes| {
        let reading = Reading::within(ReadLimit { bytes, ..WIDE });
        let found = changed_next_to(&path, SystemTime::UNIX_EPOCH, &reading).len();
        (found, reading.has_all())
    };
    assert_eq!(found(1), (1, true));
    assert_eq!(found(0), (0, false));
}

/// It can have the records of subagents.
#[test]
fn a_directory_that_cannot_be_read_is_lacking() {
    let dir = Dir::new("codex-closed");
    let reading = Reading::within(WIDE);
    assert_eq!(entries(dir.path(), &reading).count(), 0);
    assert!(reading.has_all());
    assert_eq!(entries(&dir.path().join("01"), &reading).count(), 0);
    assert!(!reading.has_all());
}
