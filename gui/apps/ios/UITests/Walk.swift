import XCTest

/// Pairs the app with a computer and uses its screens, as a person does. It needs a daemon with the
/// tasks that are named here and a code for it, so it is skipped without them:
///
/// `TEST_RUNNER_NOOK_LINK=nook://... xcodebuild test ...`
///
/// `NOOK_HOST` names the pipe that the example `host` reads, and `NOOK_PICTURES` a directory for
/// pictures of the screens. `NOOK_LANDSCAPE` turns the device. `NOOK_TASKS` names a pipe whose reader
/// does what another app would: after the line `retry TITLE`, it runs that task again, and writes the
/// file with `.done` behind the name of the pipe once the run has ended. `beside TITLE` opens the conversation
/// about that task on another screen and types there, and `alone TITLE` closes it.
///
/// `NOOK_LANGUAGE` is the tag of a language, and `NOOK_WORDS` a JSON file with its texts by the English
/// ones. Then the app speaks it, and the names in these tests are looked up there.
@MainActor
final class Walk: XCTestCase {
    let app = XCUIApplication()
    let environment = ProcessInfo.processInfo.environment

    private var words: [String: String] = [:]

    override func setUp() async throws {
        continueAfterFailure = false
        guard let language = environment["NOOK_LANGUAGE"] else { return }
        app.launchArguments = ["-language", language]
        let file = URL(filePath: try XCTUnwrap(environment["NOOK_WORDS"]))
        words = try JSONDecoder().decode([String: String].self, from: Data(contentsOf: file))
    }

    override func tearDown() async throws {
        if (testRun?.failureCount ?? 0) > 0 { picture("failed-\(name.filter(\.isLetter))") }
        // The next test begins with a computer that answers.
        try? say("on")
    }

    func testShowsWhyATaskNeedsAPerson() throws {
        try begin()
        picture("board")
        press("Add rate limiting")
        XCTAssert(button("Approve all 4").waitForExistence(timeout: 10))
        wait(for: "Initial test run succeeded")
        picture("task")
        press("Protected file changed")
        wait(for: "ten failed")
        picture("changes")
        press("Next to look at")
        button("Close").firstMatch.tap()
        XCTAssert(card("Add rate limiting").waitForExistence(timeout: 10))
    }

    func testRejectsWithANoteAndAText() throws {
        try begin()
        press("Limit the login")
        press("Protected file changed")
        press(said("Added line") + " 3")
        write("The spec says five. 仕様は5回です")
        picture("note")
        button("Keep the note").tap()
        XCTAssert(find(text("Your note: {note}")))
        picture("noted")

        press(words.isEmpty ? "Reject with 1 note" : said("Reject with 1 notes"))
        picture("reject")
        write("回数を5回に戻してください")
        answer("Reject").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 20))
        // Its card says the line of the note.
        wait(for: "docs/spec/auth.md:3")
        picture("rejected")
    }

    func testApproves() throws {
        try begin()
        press("Fix the crash")
        press("Approve")
        XCTAssert(button("Cancel").waitForExistence(timeout: 10))
        picture("approve")
        answer("Approve").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 20))
        // The board is there again.
        XCTAssert(moreOfTask.waitForNonExistence(timeout: 10))
        XCTAssertFalse(button("Approve").exists)
        picture("approved")
    }

    func testRetries() throws {
        try begin()
        press("Move image uploads")
        picture("stopped")
        choose("Retry")
        if button("Cancel").waitForExistence(timeout: 5) {
            picture("retry")
            answer("Retry").tap()
        }
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 20))
        XCTAssert(moreOfTask.waitForNonExistence(timeout: 10))
        // It shows why the new run stopped.
        press("Move image uploads")
        wait(for: "Something is wrong")
        picture("retried")
    }

    func testAsksAnewIfTheTaskHasGoneOn() throws {
        try begin()
        press("Export the customer list")
        choose("Retry")
        write("Keep the commas")
        try retryElsewhere("Export the customer list")
        answer("Retry").tap()
        wait(for: "The task has gone on since you opened this.")
        // It asks again about what is there now, and what was written is still there.
        wait(for: "Written about an earlier run.")
        picture("anew")
        XCTAssertEqual(field.value as? String, "Keep the commas")
        answer("Retry").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 20))
    }

    func testReadsTheChangesAnewAfterAnotherRun() throws {
        try begin()
        press("Limit the login")
        press("src/rate-limit.ts")
        wait(for: "LIMIT = 5")
        try retryElsewhere("Limit the login")
        wait(for: "LIMIT = 7", timeout: 30)
        picture("another-run")
        XCTAssertFalse(text("LIMIT = 5").exists)
    }

    func testCountsAThingOnlyOnceItIsOnTheScreen() throws {
        try begin()
        press("Add rate limiting")
        XCTAssert(text(lookAt).waitForExistence(timeout: 10))
        let unseen = app.buttons.matching(NSPredicate(format: "value == %@", said("Not looked at")))
        // The computer keeps what was seen, so there is more if another test was here before. The
        // one that is open now counts too.
        let isCounted = NSPredicate { [self] _, _ in
            let (seen, count) = progress
            return seen > 0 && unseen.count == count - seen
        }
        wait(for: [XCTNSPredicateExpectation(predicate: isCounted, object: nil)], timeout: 15)
        let before = progress.seen
        unseen.firstMatch.tap()
        let isSeen = NSPredicate { [self] _, _ in progress.seen == before + 1 }
        wait(for: [XCTNSPredicateExpectation(predicate: isSeen, object: nil)], timeout: 15)
    }

    private let lookAt = "Look at, {seen} of {count} looked at"

    private var progress: (seen: Int, count: Int) {
        let numbers = text(lookAt).label.matches(of: /\d+/).compactMap { Int($0.output) }.sorted()
        return numbers.count == 2 ? (numbers[0], numbers[1]) : (0, 0)
    }

    func testSettlesANoteAndOpensItAgain() throws {
        try begin()
        press("Add rate limiting")
        press("Protected file changed")
        press(said("Added line") + " 3")
        write("Why ten?")
        button("Keep the note").tap()
        XCTAssert(find(text("Your note: {note}")))
        press(said("Added line") + " 3")
        XCTAssert(button("Remove").waitForExistence(timeout: 10))
        picture("note-again")
        settle("Settled | a button at a note on a line")
        XCTAssert(text("Your note: {note}").waitForNonExistence(timeout: 20))

        // It stays in the list of all notes, and can go along again.
        settle("Open again | a button at a note on a line")
        picture("notes")
        settle("Settled | a button at a note on a line")
        XCTAssert(find(name("Open again | a button at a note on a line")))
    }

    /// Without the words that tell translators where it is.
    private func name(_ text: String) -> XCUIElement {
        button(String(text.prefix { $0 != "|" }.dropLast()))
    }

    private func settle(_ text: String) {
        XCTAssert(find(name(text)), "no button \(text)")
        name(text).tap()
    }

    func testAsksAboutALinkAlsoOverASheet() throws {
        try begin()
        let link = try XCTUnwrap(environment["NOOK_LINK"].flatMap(URL.init))
        openMore()
        press("New task")
        // A run that did not end can have left some.
        erase()
        write("Sort by name")
        app.open(link)
        XCTAssert(button("Connect").waitForExistence(timeout: 20))
        picture("link-over-sheet")
        button("Cancel").tap()
        XCTAssert(button("Connect").waitForNonExistence(timeout: 10))

        press("Add rate limiting")
        XCTAssert(button("Approve all 4").waitForExistence(timeout: 10))
        app.open(link)
        XCTAssert(button("Connect").waitForExistence(timeout: 20))
        button("Cancel").tap()
        XCTAssert(button("Connect").waitForNonExistence(timeout: 10))

        // What was written for a new task is still there.
        try begin()
        openMore()
        press("New task")
        XCTAssert(field.waitForExistence(timeout: 10))
        XCTAssertEqual(field.value as? String, "Sort by name")
        erase()
        XCTAssertEqual(field.value as? String, said("Describe the task"))
        button("Cancel").tap()
    }

    func testAsksBeforeItDrops() throws {
        try begin()
        press("Export the customer list")
        choose("Drop")
        XCTAssert(button("Cancel").waitForExistence(timeout: 10))
        picture("drop")
        button("Cancel").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 10))
        choose("Drop")
        XCTAssert(button("Cancel").waitForExistence(timeout: 10))
        let title = text("Drop task {id}?")
        let dropped = title.label
        let opensNext = app.switches[said("Open the next task")]
        XCTAssertEqual(opensNext.value as? String, "0")
        opensNext.tap()
        XCTAssertEqual(opensNext.value as? String, "1")
        answer("Drop").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 20))
        // Another task is there, and the switch stays as it was left.
        choose("Drop")
        XCTAssert(button("Cancel").waitForExistence(timeout: 10))
        picture("dropped")
        XCTAssertNotEqual(title.label, dropped)
        XCTAssertEqual(opensNext.value as? String, "1")
        button("Cancel").tap()
    }

    func testAsksBeforeItMerges() throws {
        try begin()
        // With room for it, this column is beside the others.
        if card("Ready").exists { press("Ready") }
        press("Sort the search results")
        picture("ready")
        choose("Merge")
        XCTAssert(button("Cancel").waitForExistence(timeout: 20))
        picture("merge")
        XCTAssertFalse(card("Squashed into one commit").exists)
        button("Change").tap()
        press("Squashed into one commit")
        XCTAssert(button("Change").waitForExistence(timeout: 10))
        XCTAssertFalse(card("As a merge commit").exists)
        button("Change").tap()
        picture("merge-ways")
        press("As a merge commit")
        answer("Merge").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 30))
        picture("merged")
    }

    func testShowsWhatItKnewWhileThereIsNoConnection() throws {
        try begin()
        try say("off")
        wait(for: "No connection, trying again: {why}.")
        picture("offline")
        XCTAssert(card("Add rate limiting").exists)
        try say("on")
        XCTAssert(text("No connection, trying again: {why}.").waitForNonExistence(timeout: 60))
    }

    func testReadsWhatItCouldNotReadOnceTheConnectionIsBack() throws {
        try begin()
        press("Add rate limiting")
        wait(for: "Initial test run succeeded")
        try say("off")
        wait(for: "No connection, trying again: {why}.")
        press("Protected file changed")
        wait(for: "Try again")
        try say("on")
        wait(for: "ten failed", timeout: 60)
    }

    func testKeepsWhatWasWrittenIfTheConnectionIsLost() throws {
        try begin()
        press("Add rate limiting")
        XCTAssert(button("Reject").waitForExistence(timeout: 10))
        button("Reject").tap()
        write("Please use five")
        try say("off")
        answer("Reject").tap()
        // It says what is wrong, and the text is still there to be sent again.
        XCTAssert(answer("Reject").waitForExistence(timeout: 30))
        picture("lost")
        XCTAssertEqual(field.value as? String, "Please use five")
        button("Cancel").tap()
    }

    func testSaysWhatFailedAfterTheQuestionWasClosed() throws {
        try begin()
        press("Add rate limiting")
        XCTAssert(button("Reject").waitForExistence(timeout: 10))
        button("Reject").tap()
        write(" 五回にしてください")
        try say("hold")
        answer("Reject").tap()
        closeQuestion()
        // Nothing can be sent twice, also if the task is opened anew.
        XCTAssertFalse(button("Reject").isEnabled)
        button("Close").firstMatch.tap()
        press("Add rate limiting")
        XCTAssert(button("Close").firstMatch.waitForExistence(timeout: 10))
        XCTAssertFalse(button("Reject").exists && button("Reject").isEnabled)

        try say("off")
        wait(for: "Task {id}: {says}")
        picture("late")
        try say("go")
        try say("on")
        pressOnceReady("Reject")
        XCTAssert(field.waitForExistence(timeout: 10))
        XCTAssert((field.value as? String ?? "").hasSuffix("五回にしてください"))
        button("Cancel").tap()
    }

    func testALateAnswerLeavesAnotherQuestionAlone() throws {
        try begin()
        press("Fix the typo")
        choose("Approve")
        try say("hold")
        answer("Approve").tap()
        closeQuestion()
        button("Close").firstMatch.tap()

        press("Limit the login")
        try say("go")
        // The answer comes while this task is on the screen.
        pressOnceReady("Reject")
        write("This stays")
        XCTAssert(answer("Reject").isEnabled)
        button("Cancel").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 10))

        // What was written is there again, also in a window of another size.
        button("Reject").tap()
        XCTAssert(field.waitForExistence(timeout: 10))
        XCTAssert((field.value as? String ?? "").hasSuffix("This stays"))
        field.typeText(" too")
        let before = XCUIDevice.shared.orientation
        XCUIDevice.shared.orientation = before == .portrait ? .landscapeLeft : .portrait
        XCTAssert(answer("Reject").waitForExistence(timeout: 10))
        picture("turned")
        XCTAssert((field.value as? String ?? "").hasSuffix("This stays too"))
        XCUIDevice.shared.orientation = before
        button("Cancel").tap()
    }

    func testFollowsALogThatIsStillWritten() throws {
        try begin()
        if card("Working").exists { press("Working") }
        press("Show unread messages")
        // In Japanese, the row of the prompt begins with the same word.
        let log = NSPredicate(
            format: "label BEGINSWITH %@ AND NOT label BEGINSWITH %@", said("Agent"), said("The whole text for the agent"))
        let agent = app.buttons.matching(log).firstMatch
        XCTAssert(find(agent), "no log of the agent")
        agent.tap()
        wait(for: "reading the messages")
        let lines = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Step '"))
        let last = {
            let steps = lines.allElementsBoundByIndex.map(\.label)
            return steps.compactMap { Int($0.dropFirst(5).prefix { $0.isNumber }) }.max() ?? 0
        }
        let before = last()
        let grows = NSPredicate { _, _ in last() > before }
        wait(for: [XCTNSPredicateExpectation(predicate: grows, object: nil)], timeout: 40)
        picture("log")
    }

    func testComesBackFromTheBackground() throws {
        try begin()
        press("Add rate limiting")
        XCTAssert(button("Approve all 4").waitForExistence(timeout: 10))
        XCUIDevice.shared.press(.home)
        let isAway = NSPredicate(format: "state != %d", XCUIApplication.State.runningForeground.rawValue)
        wait(for: [XCTNSPredicateExpectation(predicate: isAway, object: app)], timeout: 10)
        try say("off")
        try say("on")
        app.activate()
        // The same task is still open, and what it shows is alive again.
        XCTAssert(button("Approve all 4").waitForExistence(timeout: 20))
        XCTAssert(text("No connection, trying again: {why}.").waitForNonExistence(timeout: 60))
    }

    func testShowsItsComputers() throws {
        try begin()
        openMore()
        press("Computers")
        wait(for: "Add a computer")
        XCTAssert(button("Studio").isSelected)
        picture("computers")
    }

    func testStartsATask() throws {
        try begin()
        openMore()
        press("New task")
        write("並べ替えを直す")
        picture("new")
        button("Start").tap()
        XCTAssert(button("Start").waitForNonExistence(timeout: 20))
        wait(for: "並べ替えを直す")
        picture("started")
    }

    func testKeepsTheAppearance() throws {
        try begin()
        try appear("Light")
        XCTAssertFalse(try isDark)
        try appear("Dark")
        XCTAssert(try isDark)
        press("Add rate limiting")
        pressOnceReady("Reject")
        XCTAssert(field.waitForExistence(timeout: 10))
        picture("dark")
        XCTAssert(try isDark)

        try begin()
        XCTAssert(try isDark)
        try appear("As the system")
        XCTAssertFalse(try isDark)
    }

    private func appear(_ name: String) throws {
        openMore()
        press("Appearance")
        press(name)
        XCTAssert(card(name).waitForNonExistence(timeout: 10))
    }

    /// Of all that is on the screen together.
    private var isDark: Bool {
        get throws {
            Thread.sleep(forTimeInterval: 1)
            let screen = try XCTUnwrap(XCUIScreen.main.screenshot().image.cgImage)
            var bright: UInt8 = 0
            let space = CGColorSpaceCreateDeviceGray()
            let canvas = CGContext(
                data: &bright, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 1,
                space: space, bitmapInfo: CGImageAlphaInfo.none.rawValue
            )
            try XCTUnwrap(canvas).draw(screen, in: CGRect(x: 0, y: 0, width: 1, height: 1))
            return bright < 128
        }
    }

    func testFollowsTheChosenLanguage() throws {
        try XCTSkipUnless(words.isEmpty, "the language is given")
        try begin()
        openMore()
        press("Language")
        press("日本語")
        // What comes from the core is said anew too.
        XCTAssert(card("新しいタスク").waitForExistence(timeout: 10) || app.buttons["その他"].exists)
        wait(for: "が終了コード1で")
        picture("language")

        try begin()
        if app.buttons["その他"].exists { app.buttons["その他"].tap() }
        press("言語")
        press("システムに合わせる")
        XCTAssert(card("Needs you").waitForExistence(timeout: 10))
    }

    /// What the app says instead of an English text. What is none of its texts stays as it is, such
    /// as the title of a task.
    func said(_ english: String) -> String {
        if let same = words[english] { return same }
        guard english.contains(where: \.isNumber) else { return english }
        // With a number in the place of a value.
        let form = english.replacing(/\d+/, with: "#")
        for (key, other) in words where key.replacing(/\{\w+\}/, with: "#") == form {
            let names = key.matches(of: /\{\w+\}/).map { String($0.output) }
            let values = english.matches(of: /\d+/).map { String($0.output) }
            // The catalogues have the text for many as the key of both forms.
            let form = values == ["1"] ? words[key + " (one)"] ?? other : other
            return zip(names, values).reduce(form) { $0.replacing($1.0, with: $1.1) }
        }
        return english
    }

    func button(_ name: String) -> XCUIElement { app.buttons[said(name)] }

    /// Opens the app with a computer. It pairs it first if it knows none yet.
    func begin() throws {
        guard let link = environment["NOOK_LINK"], let url = URL(string: link) else {
            throw XCTSkip("NOOK_LINK is not set")
        }
        // A test that failed can have left it otherwise.
        try say("go")
        try say("on")
        XCUIDevice.shared.orientation =
            environment["NOOK_LANDSCAPE"] == nil ? .portrait : .landscapeLeft
        app.launch()
        if app.staticTexts["nook"].waitForExistence(timeout: 3) {
            picture("welcome")
            app.open(url)
            let connect = button("Connect")
            XCTAssert(connect.waitForExistence(timeout: 10))
            picture("invite")
            connect.tap()
        }
        XCTAssert(card("Add rate limiting").waitForExistence(timeout: 30))
    }

    /// Sends a line to the program that lets the app reach the daemon.
    func say(_ line: String) throws {
        let host = try XCTUnwrap(environment["NOOK_HOST"])
        let pipe = try FileHandle(forWritingTo: URL(filePath: host))
        try pipe.write(contentsOf: Data("\(line)\n".utf8))
        try pipe.close()
    }

    /// As a person does in another app. It waits until that run has ended.
    func retryElsewhere(_ title: String) throws { try elsewhere("retry \(title)") }

    func elsewhere(_ line: String) throws {
        let pipe = try XCTUnwrap(environment["NOOK_TASKS"])
        let done = "\(pipe).done"
        try? FileManager.default.removeItem(atPath: done)
        let file = try FileHandle(forWritingTo: URL(filePath: pipe))
        try file.write(contentsOf: Data("\(line)\n".utf8))
        try file.close()
        let isDone = NSPredicate { _, _ in FileManager.default.fileExists(atPath: done) }
        wait(for: [XCTNSPredicateExpectation(predicate: isDone, object: nil)], timeout: 60)
    }

    /// With room for it, what is in there is on the screen already.
    func openMore() {
        XCTAssert(card("Add rate limiting").waitForExistence(timeout: 10))
        if button("More").exists { button("More").tap() }
    }

    func press(_ label: String) {
        let button = card(label)
        XCTAssert(find(button), "no button \(label)")
        button.tap()
    }

    /// The button is there before the task is read.
    func pressOnceReady(_ name: String) {
        let button = button(name)
        let isReady = NSPredicate(format: "exists == true AND isEnabled == true")
        wait(for: [XCTNSPredicateExpectation(predicate: isReady, object: button)], timeout: 60)
        button.tap()
    }

    /// Does what is at the bottom of a task, or behind the button for the rest.
    func choose(_ name: String) {
        XCTAssert(moreOfTask.waitForExistence(timeout: 10))
        if !card(name).exists { pressOnceReady("More that you can do") }
        press(name)
    }

    /// The button of the question, which is over that of the task.
    func answer(_ name: String) -> XCUIElement {
        let cancel = button("Cancel")
        XCTAssert(cancel.waitForExistence(timeout: 20))
        let all = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", said(name)))
        let row = cancel.frame.midY
        let isInQuestion = { (button: XCUIElement) in
            abs(button.frame.midY - row) < 4 && button.isHittable
        }
        return all.allElementsBoundByIndex.first(where: isInQuestion) ?? all.firstMatch
    }

    /// While it waits for the computer.
    private func closeQuestion() {
        let close = app.buttons.matching(NSPredicate(format: "label == %@", said("Close")))
        let isText = { (button: XCUIElement) in button.isHittable && button.frame.width > 60 }
        let all = { close.allElementsBoundByIndex.first(where: isText) }
        let isThere = NSPredicate { _, _ in all() != nil }
        wait(for: [XCTNSPredicateExpectation(predicate: isThere, object: nil)], timeout: 10)
        all()?.tap()
        XCTAssert(field.waitForNonExistence(timeout: 10))
    }

    /// It is there as long as a task is open.
    var moreOfTask: XCUIElement { button("More that you can do") }

    var field: XCUIElement {
        let isField = NSPredicate(
            format: "elementType IN %@",
            [XCUIElement.ElementType.textView.rawValue, XCUIElement.ElementType.textField.rawValue]
        )
        return app.descendants(matching: .any).matching(isField).firstMatch
    }

    func write(_ text: String) {
        let field = self.field
        XCTAssert(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText(text)
    }

    /// An empty field has its prompt as the value.
    func erase() {
        let field = self.field
        XCTAssert(field.waitForExistence(timeout: 10))
        guard let text = field.value as? String, text != said("Describe the task") else { return }
        // At its end, and not where the middle of the field is in the text.
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.9)).tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: text.count))
    }

    func wait(for label: String, timeout: TimeInterval = 15) {
        XCTAssert(find(text(label), timeout: timeout), "no text \(label)")
    }

    /// With large text, it can be further down, where nothing is made before it is seen.
    func find(_ element: XCUIElement, timeout: TimeInterval = 15) -> Bool {
        if element.waitForExistence(timeout: timeout) { return true }
        for _ in 0..<5 {
            app.swipeUp()
            if element.waitForExistence(timeout: 1) { return true }
        }
        return false
    }

    func text(_ label: String) -> XCUIElement {
        // With `{id}` in it, the value can be any.
        let parts = said(label).split(separator: /\{\w+\}/)
            .map { NSRegularExpression.escapedPattern(for: String($0)) }
        let isIt = NSPredicate(format: "label MATCHES %@", "(?s).*\(parts.joined(separator: ".+")).*")
        return app.descendants(matching: .any).matching(isIt).firstMatch
    }

    func card(_ title: String) -> XCUIElement {
        app.buttons.containing(NSPredicate(format: "label BEGINSWITH %@", said(title))).firstMatch
    }

    func picture(_ name: String) {
        guard let folder = environment["NOOK_PICTURES"] else { return }
        // Until what moves has come to rest.
        Thread.sleep(forTimeInterval: 1)
        let file = URL(filePath: folder).appending(path: "\(name).png")
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
    }
}
