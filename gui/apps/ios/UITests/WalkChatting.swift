import XCTest

/// A conversation as a chat. The agent of `Talk in a chat` explains what it found. Then `permit`,
/// `choose`, and `plan` make it ask, `work` keeps it busy, and it repeats everything else.
extension Walk {
    func testAnswersAnAgentInTheChat() throws {
        try chat()
        wait(for: "What I found")
        XCTAssert(text("return recent").exists)
        picture("chat")
        let did = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "·")).firstMatch
        did.tap()
        wait(for: "src/rate-limit.ts")
        picture("chat-steps")

        sendInChat("permit")
        XCTAssert(button("Yes").waitForExistence(timeout: 20))
        let command = app.staticTexts["npm test -- login --coverage"]
        XCTAssert(command.isHittable, "the command is not in sight")
        picture("chat-permit")
        button("Yes").tap()
        wait(for: "The tests pass.")
        XCTAssertFalse(button("Yes").exists)

        // What one writes instead is a no, with what to do.
        sendInChat("permit")
        XCTAssert(button("Yes").waitForExistence(timeout: 20))
        write("Without the coverage")
        XCTAssert(command.isHittable, "the command is not in sight beside the keyboard")
        button("No").firstMatch.tap()
        wait(for: "I do not run them")
        picture("chat-refused")

        sendInChat("choose")
        press("Ten")
        press("Unit")
        press("End to end")
        picture("chat-choose")
        button("Next").tap()
        XCTAssert(button("Send the answers").waitForExistence(timeout: 10))
        picture("chat-answers")
        button("Send the answers").tap()
        wait(for: "You chose")

        sendInChat("plan")
        XCTAssert(button("Approve the plan").waitForExistence(timeout: 20))
        picture("chat-plan")
        button("Approve the plan").tap()
        wait(for: "I begin.")
    }

    func testWritesInTheChat() throws {
        try chat()
        write("上限は五回にしてください。")
        picture("chat-written")
        button("Send").tap()
        wait(for: "You said: 上限は五回にしてください。")
        XCTAssertEqual(field.value as? String ?? "", "")
        picture("chat-japanese")

        sendInChat("work")
        XCTAssert(button("Interrupt").waitForExistence(timeout: 20))
        picture("chat-works")
        button("Interrupt").tap()
        XCTAssert(button("Interrupt").waitForNonExistence(timeout: 20))

        // The same conversation in the terminal, and back.
        write("Not sent yet")
        button("Show the terminal").tap()
        XCTAssert(app.staticTexts["terminal"].waitForExistence(timeout: 10))
        XCTAssertEqual(field.value as? String, "Not sent yet")
        picture("chat-terminal")
        button("Show the chat").tap()
        wait(for: "You said: 上限は五回にしてください。")

        // Without a connection, it waits in the field.
        try say("off")
        wait(for: "No way to the agent, trying again")
        XCTAssertFalse(button("Send").isEnabled)
        picture("chat-offline")
        try say("on")
        pressOnceReady("Send")
        wait(for: "You said: Not sent yet")
        XCTAssertEqual(field.value as? String ?? "", "")

        // The next conversation begins as this one was left.
        button("Close").firstMatch.tap()
        pressOnceReady("Go on talking")
        wait(for: "You said: Not sent yet")
    }

    func testReadsWhatWasSaidEarlier() throws {
        try chat()
        sendInChat("many")
        wait(for: "Answer 260", timeout: 60)
        XCTAssertFalse(button("Latest").exists)
        // Who comes later gets the last ones first.
        button("Close").firstMatch.tap()
        pressOnceReady("Go on talking")
        wait(for: "Answer 260")
        picture("chat-end")
        app.swipeDown(velocity: .fast)
        XCTAssert(button("Latest").waitForExistence(timeout: 10))
        let earlier = button("Show earlier")
        for _ in 0..<60 where !(earlier.exists && earlier.isHittable) { app.swipeDown(velocity: .fast) }
        picture("chat-top")
        let seen = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Answer '"))
        let first = app.staticTexts[seen.element(boundBy: 2).label]
        earlier.tap()
        XCTAssert(earlier.waitForNonExistence(timeout: 10))
        picture("chat-earlier")
        XCTAssert(first.isHittable, "what was on the screen is gone")
        button("Latest").tap()
        wait(for: "Answer 260")
        XCTAssert(button("Latest").waitForNonExistence(timeout: 10))
    }

    private func chat() throws {
        try begin()
        if !card("Talk in a chat").waitForExistence(timeout: 3) { press("Working") }
        if !card("Talk in a chat").waitForExistence(timeout: 3) { press("Needs you") }
        press("Talk in a chat")
        pressOnceReady("Go on talking")
        let asChat = button("Show the chat")
        if asChat.waitForExistence(timeout: 10) { asChat.tap() }
        XCTAssert(button("Show the terminal").waitForExistence(timeout: 10))
    }

    private func sendInChat(_ text: String) {
        write(text)
        pressOnceReady("Send")
    }
}
