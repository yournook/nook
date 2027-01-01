import Foundation
import Observation

/// Something that was read from the computer, or is being read.
enum Loaded {
    case reading
    case ready(Shown)
    case failed(String)
}

/// A piece of evidence of a reason.
struct EvidenceKey: Hashable {
    let reason: UInt32
    let at: UInt32
}

/// The task on the screen.
@MainActor @Observable
final class TaskModel: Identifiable {
    let number: UInt64
    private(set) var view: TaskView?
    private(set) var evidence: [EvidenceKey: Loaded] = [:]

    @ObservationIgnored let core: TaskScreen
    private var isReading = false

    nonisolated var id: ObjectIdentifier { ObjectIdentifier(self) }

    init(_ core: TaskScreen, number: UInt64) {
        self.core = core
        self.number = number
        refresh()
    }

    func refresh() {
        view = core.view()
        guard let view, !view.isRead || view.isOld else { return }
        read()
    }

    func read() {
        guard !isReading else { return }
        isReading = true
        let core = core
        Task {
            let hasRead = (try? await offMain { core.read() }) ?? false
            isReading = false
            if hasRead { evidence = [:] }
            view = core.view()
            // It can have gone on meanwhile. What failed is read again when a person asks for it.
            if let view, view.isOld, view.problem == nil { read() }
        }
    }

    func open(reason: UInt32?) {
        core.openReason(at: reason)
        view = core.view()
    }

    func load(_ key: EvidenceKey) async {
        if case .ready = evidence[key] { return }
        evidence[key] = .reading
        let core = core
        do {
            let shown = try await offMain { try core.evidence(reason: key.reason, at: key.at) }
            evidence[key] = .ready(shown)
        } catch {
            evidence[key] = .failed(error.says)
        }
    }

    /// The person had it on the screen.
    func saw(_ reason: UInt32) {
        core.saw(reason: reason)
        view = core.view()
    }

    func look(_ look: LookView) async -> Loaded {
        let core = core
        do {
            return .ready(try await offMain { try core.look(look: look) })
        } catch {
            return .failed(error.says)
        }
    }

    func ask(_ action: Action) async throws -> QuestionView {
        let core = core
        return try await offMain { try core.ask(action: action) }
    }

    func answer(_ text: String, _ chosen: [UInt32]) async throws -> String {
        let core = core
        return try await offMain { try core.answer(text: text, chosen: chosen) }
    }

    func write(note: String, path: String, side: Side, line: UInt32) throws {
        try core.writeNote(path: path, side: side, line: line, text: note)
        view = core.view()
    }
}
