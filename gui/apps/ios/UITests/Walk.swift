import XCTest

/// Pairs the app with a computer and goes through its screens, as a person does. It needs a daemon
/// with tasks and a code for it, so it is skipped without them:
///
/// `TEST_RUNNER_NOOK_LINK=nook://... TEST_RUNNER_NOOK_PICTURES=DIR xcodebuild test ...`
@MainActor
final class Walk: XCTestCase {
    private let app = XCUIApplication()
    private let environment = ProcessInfo.processInfo.environment

    override func setUp() async throws {
        continueAfterFailure = false
    }

    override func tearDown() async throws {
        if (testRun?.failureCount ?? 0) > 0 { picture("failed") }
    }

    func testPairsAndShowsEveryScreen() throws {
        guard let link = environment["NOOK_LINK"], let url = URL(string: link) else {
            throw XCTSkip("NOOK_LINK is not set")
        }
        app.launch()
        if app.staticTexts["nook"].waitForExistence(timeout: 5) { picture("welcome") }
        app.open(url)
        let connect = app.buttons["Connect"]
        XCTAssert(connect.waitForExistence(timeout: 10))
        picture("invite")
        connect.tap()

        let first = card("Add rate limiting")
        XCTAssert(first.waitForExistence(timeout: 20))
        picture("board")
        first.tap()
        XCTAssert(app.buttons["Approve all 6"].waitForExistence(timeout: 10))
        // Until the evidence is there.
        XCTAssert(app.staticTexts["Initial test run succeeded. Ran 212 tests in 41 seconds."]
            .waitForExistence(timeout: 10))
        picture("task")
        app.buttons.containing(NSPredicate(format: "label BEGINSWITH 'Next to look at'"))
            .firstMatch.tap()
        XCTAssert(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'ten failed'"))
            .firstMatch.waitForExistence(timeout: 10))
        picture("changes")
        app.buttons["Reject"].tap()
        XCTAssert(app.buttons["Cancel"].waitForExistence(timeout: 10))
        picture("reject")
        app.buttons["Cancel"].tap()
        app.buttons["Close"].firstMatch.tap()
        XCTAssert(first.waitForExistence(timeout: 10))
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
