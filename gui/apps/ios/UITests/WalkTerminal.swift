import XCTest

/// The terminals, in the worktree of `Add rate limiting` and in the clone of the project `app`.
extension Walk {
    func testRunsCommandsInATerminal() throws {
        try openTerminalOfTask()
        app.typeText("echo it is $((40 + 2))\n")
        waitForTerminal("it is 42")
        picture("terminal")
        // The shell completes the name of the file.
        app.typeText("cat src/rate")
        key("tab").tap()
        waitForTerminal("src/rate-limit")
        app.typeText("\n")
        waitForTerminal("WINDOW")
        // It gets each key at once, also those of a password, which it does not show.
        app.typeText("read -s word; echo it has ${#word}\n")
        app.typeText("secret\n")
        waitForTerminal("it has 6")
        XCTAssertFalse(shown.contains("secret"))
        app.typeText("echo deleted")
        app.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 7) + "kept\n")
        waitForTerminal("\nkept")
        picture("terminal-typed")
        closeTerminal()
    }

    func testWritesALineBeforeItGoesToTheTerminal() throws {
        try openTerminalOfTask()
        button("Write a line first, then send it").tap()
        write("echo 上限は$((2 + 3))回")
        XCTAssertFalse(shown.contains("上限"))
        picture("terminal-field")
        button("Send").tap()
        waitForTerminal("上限は5回")
        button("Type straight into the terminal").tap()
        XCTAssert(button("Send").waitForNonExistence(timeout: 10))
        app.typeText("echo and $((3 + 4))\n")
        waitForTerminal("and 7")
        closeTerminal()
    }

    func testStopsWhatRunsInATerminal() throws {
        try openTerminalOfTask()
        app.typeText("sleep 600 && echo it took $((600 / 60))\n")
        waitForTerminal("sleep 600")
        key("ctrl+c").tap()
        waitForTerminal("^C")
        app.typeText("echo next is $((1 + 1))\n")
        waitForTerminal("next is 2")
        XCTAssertFalse(shown.contains("it took 10"))
        // With ctrl, the next letter goes with it.
        app.typeText("sleep 600\n")
        key("ctrl").tap()
        XCTAssert(key("ctrl").isSelected)
        app.typeText("c")
        XCTAssert(waitUntil { self.shown.components(separatedBy: "^C").count == 3 })
        XCTAssertFalse(key("ctrl").isSelected)
        // And with a keyboard beside the screen.
        app.typeKey(.upArrow, modifierFlags: [])
        app.typeKey(.upArrow, modifierFlags: [])
        app.typeText("\n")
        XCTAssert(waitUntil { self.shown.components(separatedBy: "\nnext is 2").count == 3 })
        app.typeText("echo thsi")
        app.typeKey(.leftArrow, modifierFlags: [])
        app.typeKey("t", modifierFlags: .control)
        app.typeText("\n")
        waitForTerminal("\nthis")
        app.typeText("echo third; sleep 600\n")
        waitForTerminal("\nthird")
        app.typeKey("c", modifierFlags: .control)
        // A phone on its side shows only the last lines.
        XCTAssert(waitUntil { self.shown.filter { !$0.isWhitespace }.contains("third^C") })
        closeTerminal()
    }

    func testLeavesATerminalAndComesBack() throws {
        try openTerminalOfTask()
        app.typeText("sleep 600 & echo waits for $((5 * 2))\n")
        waitForTerminal("waits for 10")
        button("Back, the terminal stays open").tap()
        XCTAssert(terminal.waitForNonExistence(timeout: 10))
        let open = button("Open terminal")
        XCTAssert(open.waitForExistence(timeout: 10))
        XCTAssert(waitUntil { self.saysOpen(open) })
        picture("terminal-open")
        open.tap()
        waitForTerminal("waits for 10")
        app.typeText("echo it is $((20 + 1))\n")
        waitForTerminal("it is 21")

        // Something runs in it, so it asks.
        button("Close the terminal").tap()
        XCTAssert(button("Cancel").waitForExistence(timeout: 10))
        wait(for: "Everything that runs in it ends.")
        picture("terminal-close")
        button("Cancel").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 10))
        XCTAssert(shown.contains("it is 21"))
        closeTerminal()
        XCTAssert(waitUntil { !self.saysOpen(open) })
    }

    func testEndsWithItsShell() throws {
        try openTerminalOfTask()
        app.typeText("exit\n")
        XCTAssert(key("ctrl+c").waitForNonExistence(timeout: 20))
        picture("terminal-ended")
        // The task below has one too.
        app.buttons.matching(NSPredicate(format: "label == %@", said("Close")))
            .allElementsBoundByIndex.first(where: \.isHittable)?.tap()
        XCTAssert(terminal.waitForNonExistence(timeout: 10))
    }

    func testOpensATerminalInTheClone() throws {
        try begin()
        showPlace("app")
        openProjectMenu()
        picture("terminal-menu")
        press("Open terminal")
        XCTAssert(terminal.waitForExistence(timeout: 10))
        app.typeText("echo the files: $(ls)\n")
        waitForTerminal("nook.toml")
        picture("terminal-clone")
        closeTerminal()
    }

    /// The clone has a change that is not committed, in a file that is another one on GitHub.
    func testOffersATerminalAfterARefusedUpdate() throws {
        try begin()
        showPlace("app")
        openProjectMenu()
        press(said("Update {branch}").replacing("{branch}", with: "main"))
        let open = button("Open terminal")
        XCTAssert(open.waitForExistence(timeout: 30))
        picture("terminal-refused")
        open.tap()
        XCTAssert(terminal.waitForExistence(timeout: 10))
        app.typeText("git status --short\n")
        waitForTerminal("M docs/spec/auth.md")
        closeTerminal()
        XCTAssertFalse(text("The base branch was not updated.").exists)
    }

    private func saysOpen(_ button: XCUIElement) -> Bool {
        (button.value as? String)?.lowercased() == said("terminal open").lowercased()
    }

    private func openTerminalOfTask() throws {
        try begin()
        press("Add rate limiting")
        pressOnceReady("Open terminal")
        XCTAssert(terminal.waitForExistence(timeout: 10))
        // The prompt of the shell is there.
        waitForTerminal("$")
        XCTAssert(app.textViews["typing"].waitForExistence(timeout: 10))
    }

    /// On the phone, it is together with the rest.
    private func openProjectMenu() {
        XCTAssert(button("More").waitForExistence(timeout: 10))
        button("More").tap()
        XCTAssert(card("Open terminal").waitForExistence(timeout: 10))
    }

    private func closeTerminal() {
        button("Close the terminal").tap()
        XCTAssert(button("Cancel").waitForExistence(timeout: 10))
        answer("Close").tap()
        XCTAssert(terminal.waitForNonExistence(timeout: 20))
    }
}
