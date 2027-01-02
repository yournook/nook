import Foundation
import Observation

/// The conversation on the screen.
@MainActor @Observable
final class TalkModel: Identifiable {
    private(set) var view: TalkView?
    /// What is in the field. It is there again after the conversation was closed.
    var text: String { didSet { if text != oldValue { core.keepDraft(text: text) } } }
    /// The next letter goes with it.
    var isControl = false
    /// Why something did not work.
    var problem: String?
    private(set) var isBusy = false

    @ObservationIgnored let core: TalkScreen
    /// It draws what the agent prints, without SwiftUI in between.
    @ObservationIgnored weak var terminal: TerminalScroll?

    nonisolated var id: ObjectIdentifier { ObjectIdentifier(self) }

    init(open: (TalkListener) throws -> TalkScreen) rethrows {
        let relay = Relay()
        core = try open(relay)
        text = core.draft()
        view = core.view()
        relay.onChange = { [weak self] in self?.refresh() }
    }

    func refresh() {
        let new = core.view()
        if new != view { view = new }
        terminal?.pull()
    }

    func send() {
        guard !text.isEmpty, core.send(text: text) else { return }
        text = ""
        terminal?.follow()
    }

    func press(_ key: TalkKey) {
        let isSent = core.press(key: key, control: isControl)
        isControl = false
        if isSent { terminal?.follow() }
    }

    func decide(_ isDecided: Bool) {
        core.decide(isDecided: isDecided)
        refresh()
    }

    /// What may not have arrived stands before what was written since.
    func putBack() {
        if let missed = view?.unsure?.text {
            text = text.isEmpty ? missed : missed + "\n" + text
        }
        forgetUnsure()
    }

    func forgetUnsure() {
        core.forgetUnsure()
        refresh()
    }

    /// Something that waits for the computer.
    func ask(_ work: @escaping @Sendable (TalkScreen) throws -> String, then: @escaping (String) -> Void) {
        guard !isBusy else { return }
        (isBusy, problem) = (true, nil)
        let core = core
        Task {
            do {
                then(try await offMain { try work(core) })
            } catch {
                problem = error.says
            }
            isBusy = false
            refresh()
        }
    }
}

/// It is called from a thread of the core. However often that is, only one look waits for the screen.
private final class Relay: TalkListener, @unchecked Sendable {
    private let lock = NSLock()
    private var change: (@MainActor () -> Void)?
    private var isWaiting = false

    @MainActor var onChange: (@MainActor () -> Void)? {
        get { lock.withLock { change } }
        set { lock.withLock { change = newValue } }
    }

    func changed() {
        let waits = lock.withLock {
            defer { isWaiting = true }
            return isWaiting
        }
        guard !waits else { return }
        Task { @MainActor in
            lock.withLock { isWaiting = false }
            onChange?()
        }
    }
}
