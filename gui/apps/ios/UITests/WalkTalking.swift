import XCTest

/// The conversations. The agent of `Talk about the limit` asks which of three numbers is right, and
/// repeats what one writes to it. `long` makes it print 400 lines. Each key and each new size is a
/// line too.
extension Walk {
    func testAnswersAQuestionWithAKey() throws {
        try talk()
        waitForTerminal("How many attempts")
        // The size of the phone has arrived.
        waitForTerminal("rows")
        picture("talk")
        key("1").tap()
        waitForTerminal("You chose 1")
        key("esc").tap()
        waitForTerminal("[esc]")
        key("enter").tap()
        waitForTerminal("[enter]")
        picture("talk-answered")
        // With ctrl, a terminal has esc for a 3, which nobody means.
        let control = tapControl()
        field.typeText("3")
        XCTAssertFalse(control.isSelected)
        control.tap()
        XCTAssert(control.isSelected)
        field.typeText("c")
        waitForTerminal("[ctrl+c]")
        XCTAssertEqual(shown.components(separatedBy: "[esc]").count, 2)
        XCTAssertFalse(control.isSelected)
        XCTAssertEqual(field.value as? String ?? "", "")
    }

    func testWritesToTheAgent() throws {
        try talk()
        write("上限は五回にしてください。")
        picture("talk-written")
        button("Send").tap()
        waitForTerminal("You said: 上限は五回にしてください。")
        picture("talk-japanese")
        XCTAssertEqual(field.value as? String ?? "", "")
        // A new line in the field is one for the agent, and does not send.
        field.typeText("One\nTwo")
        button("Send").tap()
        waitForTerminal("You said: One Two")
    }

    /// It needs a device that has the keyboard with kana too, and has not seen one with real keys.
    func testSendsWhatIsStillComposedOnce() throws {
        try talk()
        field.tap()
        let (first, second) = (app.keyboards.keys["か"], app.keyboards.keys["さ"])
        let other = app.buttons["Next keyboard"]
        for _ in 0..<3 where !first.waitForExistence(timeout: 2) && other.exists { other.tap() }
        try XCTSkipUnless(first.exists && first.isHittable, "no keyboard on the screen composes")
        // The system explains the other keyboards once.
        let explained = app.buttons["Continue"]
        if explained.waitForExistence(timeout: 2) { explained.tap() }
        // A tap is too short for these keys.
        first.press(forDuration: 0.1)
        second.press(forDuration: 0.1)
        picture("talk-composed")
        button("Send").tap()
        waitForTerminal("You said: かさ")
        XCTAssertEqual(field.value as? String ?? "", "")
        second.press(forDuration: 0.1)
        button("Send").tap()
        waitForTerminal("You said: さ")
        // With ctrl, a letter is meant, which this keyboard does not have.
        let control = tapControl()
        XCTAssert(app.keyboards.keys["q"].waitForExistence(timeout: 2))
        XCTAssert(control.isSelected)
        picture("talk-control")
        field.typeText("c")
        waitForTerminal("[ctrl+c]")
        XCTAssert(first.waitForExistence(timeout: 2))
    }

    private func tapControl() -> XCUIElement {
        let control = key("ctrl")
        // On the phone, it is further to the side.
        for _ in 0..<3 where !control.isHittable { key("enter").swipeLeft() }
        control.tap()
        return control
    }

    func testTypesWithAKeyboardBesideTheScreen() throws {
        try talk()
        field.tap()
        // Without text in the field, the keys are for the agent.
        app.typeKey(.upArrow, modifierFlags: [])
        waitForTerminal("[up]")
        app.typeKey(.tab, modifierFlags: .shift)
        waitForTerminal("[shift+tab]")
        app.typeKey("c", modifierFlags: .control)
        waitForTerminal("[ctrl+c]")
        field.typeText("One")
        app.typeKey("\n", modifierFlags: .shift)
        field.typeText("Two")
        picture("talk-keyboard")
        app.typeKey("\n", modifierFlags: [])
        waitForTerminal("You said: One Two")
    }

    func testReadsWhatWasPrintedBefore() throws {
        try talk()
        write("long")
        button("Send").tap()
        waitForTerminal("You said: long")
        picture("talk-long")
        XCTAssertFalse(button("Latest").exists)
        terminal.swipeDown()
        XCTAssert(button("Latest").waitForExistence(timeout: 10))
        XCTAssertFalse(shown.contains("You said: long"))
        // What the agent prints now does not move it.
        let before = shown
        try elsewhere("beside Talk about the limit")
        try elsewhere("alone Talk about the limit")
        XCTAssert(button("Latest").exists)
        XCTAssertFalse(before.isEmpty)
        picture("talk-back")
        button("Latest").tap()
        XCTAssert(button("Latest").waitForNonExistence(timeout: 10))
        waitForTerminal("You said: long")

        // On a number at the beginning of a row, and not on what is empty.
        terminal.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            .withOffset(CGVector(dx: 36, dy: 30)).press(forDuration: 1)
        wait(for: "Copied to the clipboard.")
        picture("talk-copied")
    }

    func testKeepsTheTextAndTheConversation() throws {
        try talk()
        write("Not sent yet")
        XCUIDevice.shared.press(.home)
        let isAway = NSPredicate(format: "state != %d", XCUIApplication.State.runningForeground.rawValue)
        wait(for: [XCTNSPredicateExpectation(predicate: isAway, object: app)], timeout: 10)
        app.activate()
        XCTAssert(waitUntil { !self.shown.isEmpty })
        XCTAssertEqual(field.value as? String, "Not sent yet")

        try say("off")
        XCTAssert(waitUntil { !self.button("Send").isEnabled }, "it can be sent without a connection")
        XCTAssertEqual(field.value as? String, "Not sent yet")
        picture("talk-offline")
        try say("on")
        pressOnceReady("Send")
        waitForTerminal("You said: Not sent yet")
        XCTAssertEqual(shown.components(separatedBy: "You said: Not sent yet").count, 2)

        // It is also there after the conversation was closed.
        write("Later")
        button("Close").firstMatch.tap()
        openTalk()
        waitForTerminal("You said: Not sent yet")
        XCTAssertEqual(field.value as? String, "Later")
        pressOnceReady("Send")
        waitForTerminal("You said: Later")
    }

    func testTurnsAndSharesTheConversation() throws {
        try talk()
        waitForTerminal("rows")
        let (before, size) = (XCUIDevice.shared.orientation, lastSize)
        let lines = shown.components(separatedBy: "\n").filter { $0.contains(/\w/) && !$0.contains(" columns") }
        let line = lines[lines.count / 2]
        // On a large phone, the task below gets another form.
        XCUIDevice.shared.orientation = before == .portrait ? .landscapeLeft : .portrait
        XCTAssert(waitUntil { self.terminal.exists && self.lastSize != size })
        picture("talk-turned")
        XCUIDevice.shared.orientation = before
        XCTAssert(waitUntil { self.terminal.exists && self.lastSize == size })
        XCTAssert(shown.contains(line), "no \(line) in the terminal: \(shown)")

        // Whoever typed last sets the size, and it goes back once they have left.
        try elsewhere("beside Talk about the limit")
        waitForTerminal("110 columns")
        picture("talk-beside")
        try elsewhere("alone Talk about the limit")
        XCTAssert(waitUntil { !self.lastSize.contains("110") })
        button("Close").firstMatch.tap()
        XCTAssert(button("Go on talking").waitForExistence(timeout: 10), "the task below is gone")
    }

    func testEndsTheConversation() throws {
        try begin()
        try openTask("Talk about the export")
        openTalk()
        waitForTerminal("How many attempts")
        key("2").tap()
        waitForTerminal("You chose 2")
        if button("More that you can do").exists { button("More that you can do").tap() }
        picture("talk-more")
        button("End talk, run gates").tap()
        wait(for: "The conversation about task {id} ends. Then the gates run.")
        XCTAssert(terminal.waitForNonExistence(timeout: 10))
        // The task is there, and nobody can talk anymore.
        XCTAssert(moreOfTask.exists)
        XCTAssertFalse(button("Go on talking").exists)
        picture("talk-finished")
    }

    func testSaysThatTheAgentHasEnded() throws {
        try begin()
        try openTask("Talk about the crash")
        openTalk()
        waitForTerminal("How many attempts")
        write("/exit")
        button("Send").tap()
        XCTAssert(button("Send").waitForNonExistence(timeout: 20))
        XCTAssertFalse(key("enter").exists)
        picture("talk-ended")
        // The agent has read what ended it.
        XCTAssertFalse(text("This may not have arrived").exists)
        wait(for: "The conversation has ended")
    }

    func testTalksWithTheLeads() throws {
        try begin()
        for name in ["app", "shop"] {
            showPlace(name)
            openMore()
            press(said("Lead of {name}").replacing("{name}", with: name))
            waitForTerminal("What shall we do")
            write("Hello \(name)")
            button("Send").tap()
            waitForTerminal("You said: Hello \(name)")
            picture("lead-\(name)")
            if button("More that you can do").exists { button("More that you can do").tap() }
            button("Clear the conversation").tap()
            XCTAssert(button("Cancel").waitForExistence(timeout: 10))
            picture("lead-clear")
            button("Clear").tap()
            XCTAssert(terminal.waitForNonExistence(timeout: 20))
        }
    }

    private func talk() throws {
        try begin()
        try openTask("Talk about the limit")
        openTalk()
    }

    /// On the phone, it can be in a column that is not in front.
    private func openTask(_ title: String) throws {
        if !card(title).waitForExistence(timeout: 3) { press("Working") }
        press(title)
    }

    private func openTalk() {
        pressOnceReady("Go on talking")
        XCTAssert(terminal.waitForExistence(timeout: 10))
    }

    private func showPlace(_ name: String) {
        // On the phone, the list is behind the name of what is shown.
        if button("More").exists { app.buttons.matching(identifier: "places").firstMatch.tap() }
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "\(name),")).firstMatch.tap()
    }

    private var terminal: XCUIElement { app.staticTexts["terminal"] }
    private var shown: String { terminal.value as? String ?? "" }

    /// As the agent has heard it last.
    private var lastSize: String {
        shown.components(separatedBy: "\n").last { $0.contains(" columns") } ?? ""
    }

    private func key(_ name: String) -> XCUIElement { app.buttons[name].firstMatch }

    private func waitForTerminal(_ text: String) {
        XCTAssert(waitUntil { self.shown.contains(text) }, "no \(text) in the terminal: \(shown)")
    }

    private func waitUntil(_ isSo: @escaping () -> Bool) -> Bool {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in isSo() }, object: nil)
        return XCTWaiter.wait(for: [expectation], timeout: 20) == .completed
    }
}
