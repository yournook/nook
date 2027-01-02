import XCTest

/// What the person chooses on the device, and takes over from the computer `Studio`.
extension Walk {
    func testTakesOverTheSettingsOfTheComputer() throws {
        // It is a language that the app does not speak yet, whichever the tests are in.
        try say(#"chosen screen = { language = "de", appearance = "dark", motion = false }"#)
        try begin()
        openSettings()
        picture("settings")
        let takeOver = said("Take over from {computer}").replacing("{computer}", with: "Studio")
        app.buttons[takeOver].tap()
        XCTAssert(button("Cancel").waitForExistence(timeout: 20))
        wait(for: "This changes here:")
        picture("take-over")
        button("Cancel").tap()
        XCTAssert(button("Cancel").waitForNonExistence(timeout: 10))
        XCTAssertEqual(app.switches.firstMatch.value as? String, "1")

        // The language of these tests stays, whatever the person chooses.
        try XCTSkipUnless(environment["NOOK_LANGUAGE"] == nil, "the language is given")
        app.buttons[takeOver].tap()
        XCTAssert(button("Cancel").waitForExistence(timeout: 20))
        answer("Take over").tap()
        XCTAssert(card("Sprache").waitForExistence(timeout: 10))
        XCTAssertEqual(app.switches.firstMatch.value as? String, "0")
        picture("taken-over")

        app.buttons["Von Studio übernehmen"].tap()
        wait(for: "Dieses Gerät und Studio haben dieselben Einstellungen.")
        picture("take-over-nothing")
        app.buttons.matching(NSPredicate(format: "label == 'Schließen'"))
            .allElementsBoundByIndex.first(where: \.isHittable)?.tap()

        // And back to what it was.
        try say("chosen ")
        app.buttons["Von Studio übernehmen"].tap()
        XCTAssert(app.buttons["Abbrechen"].waitForExistence(timeout: 20))
        picture("take-over-back")
        app.buttons["Übernehmen"].tap()
        XCTAssert(card("Language").waitForExistence(timeout: 10))
        XCTAssertEqual(app.switches.firstMatch.value as? String, "1")
        closeSettings()
    }
}
