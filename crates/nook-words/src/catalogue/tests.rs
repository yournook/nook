use std::borrow::Cow;

use super::{Sentence, said_by_daemon, say_text, say_texts, the_one};
use crate::{Language, say, with_language};

fn in_japanese<T>(says: impl FnOnce() -> T) -> T {
    with_language(Language::Japanese, says)
}

#[test]
fn a_text_is_said_in_the_chosen_language_and_in_english_if_it_has_none() {
    assert_eq!(say!("Starts the agent anew"), "Starts the agent anew");
    in_japanese(|| {
        assert_eq!(
            say!("Starts the agent anew"),
            "エージェントを最初からやり直す"
        );
        assert_eq!(
            say!("Nobody has translated this"),
            "Nobody has translated this"
        );
    });
}

#[test]
fn a_value_is_put_in_as_it_is() {
    let (id, state) = ("{state}", "b");
    let said = || say!("Task {id} is {state}, so it cannot be approved.", id, state);
    assert_eq!(said(), "Task {state} is b, so it cannot be approved.");
    assert_eq!(
        in_japanese(said),
        "タスク{state}は「b」なので、承認できません。"
    );
}

#[test]
fn english_has_another_form_for_one() {
    let files = |count: usize| say!(one "{count} file", many "{count} files", count = count);
    assert_eq!(
        [files(0), files(1), files(2)],
        ["0 files", "1 file", "2 files"]
    );
}

#[test]
fn french_says_nothing_like_one() {
    let files = |count: u64| say!(one "{count} file", many "{count} files", count = count);
    let in_language = |language| with_language(language, || [0, 1, 2].map(files));
    let [none, one, many] = in_language(Language::French);
    assert_eq!(none, one.replace('1', "0"));
    assert_ne!(none, many.replace('2', "0"));
    let [none, one, many] = in_language(Language::German);
    assert_eq!(none, many.replace('2', "0"));
    assert_ne!(none, one.replace('1', "0"));
    let asked = || say_texts("{count} file", "{count} files", 0, &[]);
    assert_eq!(with_language(Language::French, asked), "0 fichier");
}

#[test]
fn two_sentences_that_say_as_much_about_a_text_are_not_told_apart() {
    let fits = |english: &[&'static str]| {
        let all: Vec<_> = english.iter().map(|it| Sentence::new(it, it)).collect();
        the_one(&all, "the gate is red").map(|(sentence, _)| sentence.said)
    };
    assert_eq!(fits(&["the gate is {how}"]), Some("the gate is {how}"));
    assert_eq!(
        fits(&["the gate is {how}", "the {what}"]),
        Some("the gate is {how}")
    );
    assert_eq!(
        fits(&["the gate {how}", "the {what} gate"]),
        Some("the gate {how}")
    );
    assert_eq!(fits(&["the gate is {how}", "the gate is {state}"]), None);
    assert_eq!(fits(&["a gate is {how}"]), None);
}

#[test]
fn what_the_daemon_said_is_said_again_only_if_nook_said_it() {
    in_japanese(|| {
        let again = |text| said_by_daemon(text).into_owned();
        let text = "Task 7 is running, so it cannot be approved.";
        assert_eq!(again(text), "タスク7は「作業中」なので、承認できません。");
        for other in [
            "Task 7 is running.",
            "error: Task 7 is running, so it cannot be approved.",
            "src/main.rs: not found",
            "",
        ] {
            assert_eq!(again(other), other);
        }
    });
}

#[test]
fn what_another_language_asks_for_is_the_same() {
    let id = 7;
    let asked = || {
        say_text(
            "Task {id} is {state}, so it cannot be approved.",
            &[("id", &id), ("state", &"b")],
        )
    };
    assert_eq!(asked(), "Task 7 is b, so it cannot be approved.");
    assert_eq!(in_japanese(asked), "タスク7は「b」なので、承認できません。");
    assert_eq!(say_text("Open | of a pull request", &[]), "Open");
    let files = |count| say_texts("{count} file", "{count} files", count, &[]);
    assert_eq!(
        [files(0), files(1), files(2)],
        ["0 files", "1 file", "2 files"]
    );
}

#[test]
fn a_system_that_prefers_none_of_ours_gets_english() {
    assert_eq!(
        Language::of_system(["it-IT", "ja-JP", "en-US"]),
        Language::Japanese
    );
    assert_eq!(Language::of_system(["it-IT"]), Language::English);
    assert_eq!(Language::of_system::<&str>([]), Language::English);
}

#[test]
fn a_sentence_of_the_daemon_can_hold_others() {
    in_japanese(|| {
        let again = |text| said_by_daemon(text).into_owned();
        assert_eq!(
            again("checks failed: test exited with code 1; mutation did not finish in 5m"),
            "検査が失敗しました: testが終了コード1で終了しました。mutationが5m以内に終わりませんでした"
        );
        assert_eq!(
            again("the protected file nook.toml changed (it sets how nook runs and checks tasks)"),
            "保護されたファイルnook.tomlが変わりました(nookがタスクを実行して検査する方法を決めるファイルです)"
        );
        assert_eq!(
            again(
                "the last changes of main conflict in a.ts; its agent could not be asked to solve \
                 that: the agent plain has no `kind`, so nook does not know how to resume it"
            ),
            "mainの最新の変更がa.tsで衝突しています。エージェントに解決を依頼できませんでした: \
             エージェントplainには`kind`がないので、再開できません"
        );
        assert_eq!(
            again(
                "the project was not removed, because task 2 is running, task 3 is being pushed; \
                 move it away"
            ),
            "プロジェクトは削除していません: タスク2は「作業中」です、タスク3はpush中です。\
             別の場所に移してください"
        );
        // Nook said neither of them.
        assert_eq!(again("error: a; b"), "error: a; b");
        // Nook said only one of them, and an id has no space.
        for text in ["task 2 is running, so what", "task 2 of 3 is running"] {
            assert_eq!(again(text), text);
        }
        // Why a file is protected can be the words of a person.
        assert_eq!(
            again("the protected file a changed (Specs are approved by humans)"),
            "保護されたファイルaが変わりました(Specs are approved by humans)"
        );
    });
}

#[test]
fn tasks_in_a_sentence_of_the_daemon_are_said_too() {
    in_japanese(|| {
        let again = |text| said_by_daemon(text).into_owned();
        assert_eq!(
            again("the last changes of task 3 and task 4 conflict in a.ts"),
            "タスク3とタスク4の最新の変更がa.tsで衝突しています"
        );
        assert_eq!(
            again("correct task 3 or task 4, and this one starts by itself"),
            "タスク3かタスク4を直すと、このタスクは自動で始まる"
        );
        // This one is the name of a branch.
        assert_eq!(
            again("the last changes of task x conflict in a.ts"),
            "task xの最新の変更がa.tsで衝突しています"
        );
    });
}

#[test]
fn what_became_weaker_in_a_test_is_said_part_by_part() {
    in_japanese(|| {
        let again = |text| said_by_daemon(text).into_owned();
        assert_eq!(
            again(
                "the test \"Add::adds two numbers\" at add_test.go:9 is now skipped and has 1 \
                 assertion instead of 2"
            ),
            "add_test.go:9のテスト\"Add::adds two numbers\"が弱くなりました: \
             スキップされるようになった、アサーションが2個から1個に減った"
        );
        assert_eq!(
            again(
                "the test adds was removed from a.rs:3 and one with the same name added at \
                 b.rs:7, which is now ignored"
            ),
            "a.rs:3のテストaddsがなくなり、同じ名前のテストがb.rs:7に加わりました。\
             前より弱くなっています: 無視されるようになった"
        );
        assert_eq!(
            again(
                "each of 3 tests is now skipped, because of the marker at tests/test_cart.py:5: \
                 test_a, TestB::test_c, test_d"
            ),
            "tests/test_cart.py:5の指定で、3件のテストが弱くなりました: \
             スキップされるようになった(test_a, TestB::test_c, test_d)"
        );
        assert_eq!(
            again("task 3 is merged; only a task that needs review can be approved or rejected"),
            "タスク3は「マージ済み」です。承認と差し戻しは、確認待ちのタスクだけにできます"
        );
    });
}

#[test]
fn a_person_sees_only_the_beginning_of_a_commit() {
    let commit = "c8fa0246c003d341598524db06731e32163a88cf";
    let text = format!("nothing changed compared to the base commit {commit}");
    let again = || said_by_daemon(&text).into_owned();
    assert_eq!(
        again(),
        "nothing changed compared to the base commit c8fa024"
    );
    assert_eq!(
        in_japanese(again),
        "開始時のコミットc8fa024から変更がありません"
    );
    let others = format!("a/{commit} and {}", &commit[..39]);
    assert_eq!(said_by_daemon(&others), others);
}

#[test]
fn a_note_tells_two_texts_apart_and_is_never_seen() {
    let told = || say!("Open", as "of a test that has no translation");
    assert_eq!(told(), "Open");
    assert_eq!(in_japanese(told), "Open");
}

#[test]
fn why_an_app_was_not_updated_is_said_with_what_the_system_said_about_it() {
    let said = said_by_daemon(
        "only the program `nook` was updated, to 0.3.0, and not the app: could not replace \
         /Applications/nook.app: No space left on device (os error 28)",
    );
    assert!(matches!(said, Cow::Borrowed(_)));
    let again = |text: &str| in_japanese(|| said_by_daemon(text).into_owned());
    assert_eq!(
        again(&said),
        "`nook`コマンドだけを0.3.0に更新し、アプリは更新できませんでした: \
         /Applications/nook.appを置き換えられませんでした: No space left on device (os error 28)"
    );
    assert_eq!(
        again("the release 0.3.0 has no nook-app-aarch64-apple-darwin.tar.gz"),
        "リリース0.3.0にnook-app-aarch64-apple-darwin.tar.gzがありません"
    );
}

/// A command of the agent can have in it what the daemon puts between two sentences.
#[test]
fn what_an_agent_did_before_its_time_was_over_stays_as_it_is() {
    let did = r#"command "cd a; cargo test" (failed), edit "src/a.rs""#;
    let text =
        format!("the agent timed out after 3600s; what it did last, the latest first: {did}");
    let said = in_japanese(|| said_by_daemon(&text).into_owned());
    assert_eq!(
        said,
        format!("エージェントが制限時間(3600s)を超えました。最後に行った操作(新しい順): {did}")
    );
    let text = format!(
        "the agent timed out after 3600s, and left nothing that is not committed; what it did \
         last, the latest first: {did}"
    );
    let said = in_japanese(|| said_by_daemon(&text).into_owned());
    assert_eq!(
        said,
        format!(
            "エージェントが制限時間(3600s)を超えましたが、コミットされていない変更はありません。\
             最後に行った操作(新しい順): {did}"
        )
    );
}
