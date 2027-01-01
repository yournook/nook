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
    /// After a decision, until the app ends.
    var opensNextTask = false

    private let folder: URL
    private let chosen = "computer"

    init() {
        folder = URL.applicationSupportDirectory.appending(path: "nook")
        let list = try? Data(contentsOf: folder.appending(path: "computers.json"))
        computers = list.flatMap { try? JSONDecoder().decode([KnownComputer].self, from: $0) } ?? []
        let id = UserDefaults.standard.string(forKey: chosen)
        if let first = computers.first(where: { $0.id == id }) ?? computers.first {
            select(first.id)
        }
    }

    func select(_ id: String) {
        guard id != open?.id, let known = computers.first(where: { $0.id == id }) else { return }
        do {
            let folder = folder.appending(path: "computers").appending(path: id)
            let key = try DeviceKey.load()
            open = try OpenComputer(known, key: key, folder: folder) { [weak self] name, record in
                self?.keep(KnownComputer(id: id, name: name, record: record))
            } onFailure: { [weak self] computer, says in
                if self?.open === computer { computer.failure = says } else { self?.problem = says }
            }
            UserDefaults.standard.set(id, forKey: chosen)
        } catch {
            problem = error.says
        }
    }

    /// Any page and any app can open such a link, so this only asks.
    func receive(_ link: String) {
        do {
            pending = PendingInvite(link: link, invite: try readCode(link: link))
        } catch {
            problem = error.says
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
        // It can have been open with the rights from before.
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
        if let next = computers.first { select(next.id) }
    }

    private func keep(_ known: KnownComputer) {
        if let at = computers.firstIndex(where: { $0.id == known.id }) {
            computers[at] = known
        } else {
            computers.append(known)
        }
        write()
    }

    private func write() {
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let list = try JSONEncoder().encode(computers)
            try list.write(to: folder.appending(path: "computers.json"), options: .atomic)
        } catch {
            problem = "The list of computers could not be kept: \(error.says)"
        }
    }
}
