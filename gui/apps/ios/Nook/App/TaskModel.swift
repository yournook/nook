import Foundation
import Observation

/// Something that was read from the computer, or is being read.
enum Loaded {
    case reading
    case ready(Shown)
    case failed(String)
}

/// A piece of what shows a thing to look at, as the things were read in the edition.
struct EvidenceKey: Hashable {
    let edition: UInt64
    let thing: UInt32
    let at: UInt32
}

extension TaskView {
    var isRead: Bool { edition != nil }
}

/// The task on the screen.
@MainActor @Observable
final class TaskModel: Identifiable {
    let number: UInt64
    /// It stays with the task if the window gets another size.
    let acting = Acting()
    private(set) var view: TaskView?
    private(set) var evidence: [EvidenceKey: Loaded] = [:]
    /// The line on which the person writes a note. What shows the line can be made anew meanwhile.
    var writing: NoteTarget?
    /// How often everything has to be read anew, such as after the connection came back.
    private(set) var returns = 0

    @ObservationIgnored let core: TaskScreen
    private var isReading = false

    nonisolated var id: ObjectIdentifier { ObjectIdentifier(self) }

    init(_ core: TaskScreen, number: UInt64) {
        self.core = core
        self.number = number
        refresh()
    }

    /// There is news all the time, and most of it is about other tasks. What is drawn anew for
    /// nothing can lose a tap.
    private func draw() {
        let new = core.view()
        if new != view { view = new }
    }

    func refresh() {
        draw()
        guard let view, !view.isRead || view.isOld else { return }
        read()
    }

    func read() {
        guard !isReading else { return }
        isReading = true
        let core = core
        Task {
            _ = try? await offMain { core.read() }
            isReading = false
            draw()
            evidence = evidence.filter { $0.key.edition == view?.edition }
            // It can have gone on meanwhile. What failed is read again when a person asks for it.
            if let view, view.isOld, view.problem == nil { read() }
        }
    }

    /// What could not be read without the connection is read again.
    func connectionIsBack() {
        returns += 1
        evidence = evidence.filter { if case .failed = $0.value { false } else { true } }
    }

    /// In another language.
    func sayAnew() {
        returns += 1
        evidence = [:]
        draw()
    }

    func open(_ thing: UInt32?) {
        core.open(at: thing)
        draw()
    }

    func load(_ key: EvidenceKey) async {
        switch evidence[key] {
        case .reading, .ready: return
        case nil, .failed: evidence[key] = .reading
        }
        let core = core
        let loaded: Loaded
        do {
            loaded = .ready(try await offMain {
                try core.evidence(edition: key.edition, thing: key.thing, at: key.at)
            })
        } catch {
            loaded = .failed(error.says)
        }
        if view?.edition == key.edition { evidence[key] = loaded }
    }

    /// The person had it on the screen.
    func saw(_ key: EvidenceKey) {
        let core = core
        Task {
            _ = try? await offMain { core.saw(edition: key.edition, thing: key.thing) }
            draw()
        }
    }

    /// Goes on as long as the step writes its log, and until then only for a log.
    func show(_ look: LookView, in show: (Loaded) -> Void) async {
        let core = core
        guard case .log(let step, grows: true) = look else {
            do {
                show(.ready(try await offMain { try core.look(look: look) }))
            } catch {
                show(.failed(error.says))
            }
            return
        }
        let reader = core.follow(step: step)
        var isShown = false
        while !Task.isCancelled {
            // Asked before, so that the end is read too.
            let grows = core.grows(step: step)
            do {
                if let next = try await offMain({ try reader.read() }) {
                    show(.ready(next))
                    isShown = true
                } else if !isShown {
                    show(.ready(.text(text: grows ? say("Nothing is printed yet.") : say("It printed nothing."))))
                }
            } catch {
                if !isShown { show(.failed(error.says)) }
            }
            if !grows { return }
            try? await Task.sleep(for: .seconds(2))
        }
    }

    func write(
        note: String, of attempt: Attempt, path: String, side: Side, line: UInt32
    ) async throws {
        let core = core
        try await offMain {
            try core.writeNote(attempt: attempt, path: path, side: side, line: line, text: note)
        }
        draw()
    }

    /// A note that is settled does not go along with a rejection.
    func settle(_ number: UInt64, _ settled: Bool) async throws {
        let core = core
        try await offMain { try core.settleNote(number: number, settled: settled) }
        draw()
    }
}
