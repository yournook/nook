import XCTest

/// Pairs the app with a computer and uses its screens, as a person does. It needs a daemon with the
/// tasks that are named here and a code for it, so it is skipped without them:
///
/// `TEST_RUNNER_NOOK_LINK=nook://... xcodebuild test ...`
///
/// `NOOK_HOST` names the pipe that the example `host` reads, and `NOOK_PICTURES` a directory for
/// pictures of the screens. `NOOK_LANDSCAPE` turns the device.
@MainActor
final class Walk: XCTestCase {
    private let app = XCUIApplication()
    private let environment = ProcessInfo.processInfo.environment

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if (testRun?.failureCount ?? 0) > 0 { picture("failed-\(name.filter(\.isLetter))") }
        // The next test begins with a computer that answers and allows everything.
        try? say("on")
        try? say("everything")
    }

    func testShowsWhyATaskNeedsAPerson() throws {
        try begin()
        picture("board")
        press("Add rate limiting")
        XCTAssert(app.buttons["Approve all 6"].waitForExistence(timeout: 10))
        wait(for: "Initial test run succeeded")
        picture("task")
        press("Protected file changed")
        wait(for: "ten failed")
        picture("changes")
        press("Next to look at")
        app.buttons["Close"].firstMatch.tap()
        XCTAssert(card("Add rate limiting").waitForExistence(timeout: 10))
    }

    func testRejectsWithANoteAndAText() throws {
        try begin()
        press("Limit the login")
        press("Protected file changed")
        press("Added line 3")
        write("The spec says five. 仕様は5回です")
        picture("note")
        app.buttons["Keep the note"].tap()
        XCTAssert(find(card("Your note")))
        picture("noted")

        press("Reject with 1 note")
        picture("reject")
        write("回数を5回に戻してください")
        answer("Reject").tap()
        XCTAssert(app.buttons["Cancel"].waitForNonExistence(timeout: 20))
        wait(for: "ejected")
        picture("rejected")
    }

    func testApproves() throws {
        try begin()
        press("Fix the crash")
        press("Approve")
        XCTAssert(app.buttons["Cancel"].waitForExistence(timeout: 10))
        picture("approve")
        answer("Approve").tap()
        XCTAssert(app.buttons["Cancel"].waitForNonExistence(timeout: 20))
        picture("approved")
        XCTAssertFalse(app.buttons["Approve"].exists)
    }

    func testRetries() throws {
        try begin()
        press("Move image uploads")
        picture("stopped")
        choose("Retry")
        if app.buttons["Cancel"].waitForExistence(timeout: 5) {
            picture("retry")
            answer("Retry").tap()
        }
        XCTAssert(app.buttons["Cancel"].waitForNonExistence(timeout: 20))
        picture("retried")
    }

    func testAsksBeforeItDrops() throws {
        try begin()
        press("Export the customer list")
        choose("Drop")
        XCTAssert(app.buttons["Cancel"].waitForExistence(timeout: 10))
        picture("drop")
        app.buttons["Cancel"].tap()
        XCTAssert(app.buttons["Cancel"].waitForNonExistence(timeout: 10))
        choose("Drop")
        XCTAssert(app.buttons["Cancel"].waitForExistence(timeout: 10))
        answer("Drop").tap()
        XCTAssert(app.buttons["Cancel"].waitForNonExistence(timeout: 20))
        picture("dropped")
    }

    func testAsksBeforeItMerges() throws {
        try begin()
        // With room for it, this column is beside the others.
        if card("Ready").exists { press("Ready") }
        press("Sort the search results")
        picture("ready")
        choose("Merge")
        XCTAssert(app.buttons["Cancel"].waitForExistence(timeout: 20))
        picture("merge")
        answer("Merge").tap()
        XCTAssert(app.buttons["Cancel"].waitForNonExistence(timeout: 30))
        picture("merged")
    }

    func testShowsWhatItKnewWhileThereIsNoConnection() throws {
        try begin()
        try say("off")
        wait(for: "No connection")
        picture("offline")
        XCTAssert(card("Add rate limiting").exists)
        try say("on")
        XCTAssert(text("No connection").waitForNonExistence(timeout: 60))
    }

    func testKeepsWhatWasWrittenIfTheConnectionIsLost() throws {
        try begin()
        press("Add rate limiting")
        XCTAssert(app.buttons["Reject"].waitForExistence(timeout: 10))
        app.buttons["Reject"].tap()
        write("Please use five")
        try say("off")
        answer("Reject").tap()
        // It says what is wrong, and the text is still there to be sent again.
        XCTAssert(answer("Reject").waitForExistence(timeout: 30))
        picture("lost")
        XCTAssertEqual(field.value as? String, "Please use five")
        app.buttons["Cancel"].tap()
    }

    func testComesBackFromTheBackground() throws {
        try begin()
        press("Add rate limiting")
        XCTAssert(app.buttons["Approve all 6"].waitForExistence(timeout: 10))
        XCUIDevice.shared.press(.home)
        let isAway = NSPredicate(format: "state != %d", XCUIApplication.State.runningForeground.rawValue)
        wait(for: [XCTNSPredicateExpectation(predicate: isAway, object: app)], timeout: 10)
        try say("off")
        try say("on")
        app.activate()
        // The same task is still open, and what it shows is alive again.
        XCTAssert(app.buttons["Approve all 6"].waitForExistence(timeout: 20))
        XCTAssert(text("No connection").waitForNonExistence(timeout: 60))
    }

    func testShowsOnlyWhatTheDeviceMayDo() throws {
        try begin()
        try say("look")
        press("Add rate limiting")
        wait(for: "Initial test run succeeded")
        XCTAssert(app.buttons["Reject"].waitForNonExistence(timeout: 20))
        picture("look")
        XCTAssertFalse(app.buttons["Approve all 6"].exists)
        app.buttons["Close"].firstMatch.tap()
        openMore()
        XCTAssert(app.buttons["Computers"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["New task"].exists)
        app.buttons["Computers"].tap()
        picture("computers")
        app.buttons["Close"].firstMatch.tap()

        try say("decide")
        press("Add rate limiting")
        XCTAssert(app.buttons["Reject"].waitForExistence(timeout: 30))
        picture("decide")
    }

    func testStartsATask() throws {
        try begin()
        openMore()
        press("New task")
        write("並べ替えを直す")
        picture("new")
        app.buttons["Start"].tap()
        XCTAssert(app.buttons["Start"].waitForNonExistence(timeout: 20))
        wait(for: "並べ替えを直す")
        picture("started")
    }

    /// Opens the app with a computer. It pairs it first if it knows none yet.
    private func begin() throws {
        guard let link = environment["NOOK_LINK"], let url = URL(string: link) else {
            throw XCTSkip("NOOK_LINK is not set")
        }
        XCUIDevice.shared.orientation =
            environment["NOOK_LANDSCAPE"] == nil ? .portrait : .landscapeLeft
        app.launch()
        if app.staticTexts["nook"].waitForExistence(timeout: 3) {
            picture("welcome")
            app.open(url)
            let connect = app.buttons["Connect"]
            XCTAssert(connect.waitForExistence(timeout: 10))
            picture("invite")
            connect.tap()
        }
        XCTAssert(card("Add rate limiting").waitForExistence(timeout: 30))
    }

    /// Sends a line to the program that lets the app reach the daemon.
    private func say(_ line: String) throws {
        let host = try XCTUnwrap(environment["NOOK_HOST"])
        let pipe = try FileHandle(forWritingTo: URL(filePath: host))
        try pipe.write(contentsOf: Data("\(line)\n".utf8))
        try pipe.close()
    }

    /// With room for it, what is in there is on the screen already.
    private func openMore() {
        XCTAssert(card("Add rate limiting").waitForExistence(timeout: 10))
        if app.buttons["More"].exists { app.buttons["More"].tap() }
    }

    private func press(_ label: String) {
        let button = card(label)
        XCTAssert(find(button), "no button \(label)")
        button.tap()
    }

    /// Does what is at the bottom of a task, or behind the button for the rest.
    private func choose(_ name: String) {
        let more = app.buttons["More that you can do"]
        XCTAssert(more.waitForExistence(timeout: 10))
        if !card(name).exists { more.tap() }
        press(name)
    }

    /// The button of the question, which is over that of the task.
    private func answer(_ name: String) -> XCUIElement {
        let cancel = app.buttons["Cancel"]
        XCTAssert(cancel.waitForExistence(timeout: 20))
        let all = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name))
        let row = cancel.frame.midY
        let isInQuestion = { (button: XCUIElement) in
            abs(button.frame.midY - row) < 4 && button.isHittable
        }
        return all.allElementsBoundByIndex.first(where: isInQuestion) ?? all.firstMatch
    }

    private var field: XCUIElement {
        let isField = NSPredicate(
            format: "elementType IN %@",
            [XCUIElement.ElementType.textView.rawValue, XCUIElement.ElementType.textField.rawValue]
        )
        return app.descendants(matching: .any).matching(isField).firstMatch
    }

    private func write(_ text: String) {
        let field = self.field
        XCTAssert(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText(text)
    }

    private func wait(for label: String) {
        XCTAssert(find(text(label)), "no text \(label)")
    }

    /// With large text, it can be further down, where nothing is made before it is seen.
    private func find(_ element: XCUIElement) -> Bool {
        if element.waitForExistence(timeout: 15) { return true }
        for _ in 0..<5 {
            app.swipeUp()
            if element.waitForExistence(timeout: 1) { return true }
        }
        return false
    }

    private func text(_ label: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", label)).firstMatch
    }

    private func card(_ title: String) -> XCUIElement {
        app.buttons.containing(NSPredicate(format: "label BEGINSWITH %@", title)).firstMatch
    }

    private func picture(_ name: String) {
        guard let folder = environment["NOOK_PICTURES"] else { return }
        // Until what moves has come to rest.
        Thread.sleep(forTimeInterval: 1)
        let file = URL(filePath: folder).appending(path: "\(name).png")
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
    }
}
