import Foundation
import Observation

/// A computer that this device is paired with. It has no secret.
struct KnownComputer: Codable, Identifiable, Equatable {
    let id: String
    var name: String
    var record: String
}

/// A code that a person has not agreed to yet.
struct PendingInvite: Identifiable {
    let link: String
    let invite: Invite
    var id: String { link }
}

/// The computers of this device, and the one that is open.
@MainActor @Observable
final class Home {
    private(set) var computers: [KnownComputer] = []
    private(set) var open: OpenComputer?
    var pending: PendingInvite?
    var problem: String?
    /// Why none is open although there are some.
    private(set) var cannotOpen: String?
    /// How often everything over the board was closed for a question that comes from outside.
    private(set) var closings = 0
    /// After a decision, until the app ends.
    var opensNextTask = false

    private let folder: URL
    private let chosen = "computer"

    init() {
        folder = URL.applicationSupportDirectory.appending(path: "nook")
        openChosen()
    }

    /// The system can start the app before the device was unlocked once, when neither the list nor
    /// the key can be read.
    func openChosen() {
        guard open == nil else { return }
        if computers.isEmpty {
            let list = try? Data(contentsOf: folder.appending(path: "computers.json"))
            let known = list.flatMap { try? JSONDecoder().decode([KnownComputer].self, from: $0) }
            computers = known ?? []
        }
        let id = UserDefaults.standard.string(forKey: chosen)
        if let first = computers.first(where: { $0.id == id }) ?? computers.first {
            select(first.id)
        }
    }

    func select(_ id: String) {
        guard id != open?.id, let known = computers.first(where: { $0.id == id }) else { return }
        leaveOutOfBackups()
        do {
            let folder = folder.appending(path: "computers").appending(path: id)
            let key = try DeviceKey.load()
            open = try OpenComputer(known, key: key, folder: folder) { [weak self] name, record in
                self?.update(KnownComputer(id: id, name: name, record: record))
            } onFailure: { [weak self] computer, says in
                if self?.open === computer { computer.failure = says } else { self?.problem = says }
            }
            UserDefaults.standard.set(id, forKey: chosen)
            cannotOpen = nil
        } catch {
            if open == nil { cannotOpen = error.says } else { problem = error.says }
        }
    }

    /// Any page and any app can open such a link, so this only asks.
    func receive(_ link: String) {
        Task {
            await closeAll()
            do {
                pending = PendingInvite(link: link, invite: try readCode(link: link))
            } catch {
                problem = error.says
            }
        }
    }

    /// The system shows no sheet over another one that it does not belong to. What the person has
    /// written is kept.
    private func closeAll() async {
        pending = nil
        open?.talk = nil
        open?.task = nil
        closings += 1
        let end = ContinuousClock.now + .seconds(3)
        while Screen.hasSheet, ContinuousClock.now < end {
            try? await Task.sleep(for: .milliseconds(50))
        }
    }

    func accept(_ pending: PendingInvite, deviceName: String) async throws {
        let key = try DeviceKey.load()
        let paired: Paired
        do {
            paired = try await offMain {
                try useCode(link: pending.link, key: key, deviceName: deviceName)
            }
        } catch {
            if self.pending?.id != pending.id { problem = error.says }
            throw error
        }
        keep(KnownComputer(id: paired.id, name: paired.name, record: paired.record))
        // It can have been open with the record from before.
        if open?.id == paired.id { open = nil }
        // The person can have closed the question, and use another one.
        if open == nil || self.pending?.id == pending.id { select(paired.id) }
    }

    func forget(_ id: String) {
        computers.removeAll { $0.id == id }
        write()
        try? FileManager.default.removeItem(at: folder.appending(path: "computers/\(id)"))
        guard open?.id == id else { return }
        open = nil
        cannotOpen = nil
        if let next = computers.first { select(next.id) }
    }

    private func keep(_ known: KnownComputer) {
        if !update(known) {
            computers.append(known)
            write()
        }
    }

    /// The news of a computer can come after the person has forgotten it.
    @discardableResult
    private func update(_ known: KnownComputer) -> Bool {
        guard let at = computers.firstIndex(where: { $0.id == known.id }) else { return false }
        computers[at] = known
        write()
        return true
    }

    private func write() {
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            leaveOutOfBackups()
            let list = try JSONEncoder().encode(computers)
            try list.write(to: folder.appending(path: "computers.json"), options: .atomic)
        } catch {
            problem = say("The list of computers could not be kept: {why}", ["why": error.says])
        }
    }

    /// The addresses of the computers and the texts that were not sent are only for this device,
    /// as its key is.
    private func leaveOutOfBackups() {
        var folder = folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
    }
}
