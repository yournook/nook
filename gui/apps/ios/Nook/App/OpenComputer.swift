import Foundation
import Observation

/// What a screen shows of one computer. It follows the computer by itself.
@MainActor @Observable
final class OpenComputer {
    let id: String
    let core: Computer
    private(set) var board: BoardView
    /// The task that is on the screen.
    var task: TaskModel?
    /// The conversation that is over everything else.
    var talk: TalkModel?
    /// What to say for a moment.
    var toast: String?
    /// What failed while the person was somewhere else. It stays until the person has read it.
    var failure: String? { didSet { helps = nil } }
    /// The terminal where the person can do what the failure says.
    private(set) var helps: TerminalPlace?
    /// What is written for a new task.
    var newTask: TaskToStart { didSet { core.keepTaskToStart(new: newTask) } }

    private let placeKey: String
    private let onFailure: @MainActor (OpenComputer, String) -> Void

    init(
        _ known: KnownComputer, key: Data, folder: URL,
        onRecord: @escaping @MainActor (String, String) -> Void,
        onFailure: @escaping @MainActor (OpenComputer, String) -> Void
    ) throws {
        self.onFailure = onFailure
        id = known.id
        placeKey = "place.\(known.id)"
        let bridge = Bridge()
        core = try Computer.open(
            key: key, record: known.record, dir: folder.path, listener: bridge
        )
        core.setUtcOffset(seconds: Int32(TimeZone.current.secondsFromGMT()))
        board = core.board(place: Place(kept: UserDefaults.standard.string(forKey: placeKey)))
        newTask = core.taskToStart() ?? .blank
        bridge.onChange = { [weak self] in
            Task { @MainActor in self?.refresh() }
        }
        bridge.onRecord = { name, record in
            Task { @MainActor in onRecord(name, record) }
        }
        refresh()
    }

    /// Everything here is known already, so this does not wait for the computer.
    func refresh() {
        let (isFirst, wasLost) = (board.isConnecting, board.notice != nil)
        let newBoard = core.board(place: board.place)
        if newBoard != board { board = newBoard }
        // With only one project, a list of all of them says nothing more.
        let projects = board.places.filter { if case .project = $0.place { true } else { false } }
        if isFirst, !board.isConnecting, projects.count == 1, board.place == .all {
            show(projects[0].place)
        }
        if wasLost, board.notice == nil { task?.connectionIsBack() }
        task?.refresh()
        talk?.refresh()
    }

    /// Some texts come from the core together with what they are about.
    func sayAnew() {
        refresh()
        task?.sayAnew()
    }

    func failed(_ task: TaskModel, _ says: String) { failed(say("Task {id}: {says}", ["id": "\(task.number)", "says": says])) }

    func failed(_ says: String) { onFailure(self, says) }

    func show(_ place: Place) {
        board = core.board(place: place)
        UserDefaults.standard.set(board.place.kept, forKey: placeKey)
    }

    /// The system closes connections without a word while the app is in the background.
    func comeBack() {
        core.setUtcOffset(seconds: Int32(TimeZone.current.secondsFromGMT()))
        core.connectAgain()
        talk?.core.comeBack()
        refresh()
    }

    /// The agents go on.
    func leave() { talk?.core.leave() }

    func openTalk(_ project: String, _ number: UInt64) {
        openTalk { try core.talk(project: project, number: number, listener: $0) }
    }

    func openLead() {
        openTalk { try core.talkWithLead(place: board.place, listener: $0) }
    }

    /// In the clone of the project on the board.
    func openTerminal() {
        if case .project(let name) = board.place { openTerminal(name, nil) }
    }

    func openTerminal(_ project: String, _ number: UInt64?) {
        openTalk { try core.terminal(project: project, number: number, listener: $0) }
    }

    /// Brings the base branch of the project on the board to what GitHub has.
    func updateBase() {
        guard case .project(let name) = board.place, let base = board.base else { return }
        toast = "\(base.name)…"
        let core = core
        Task {
            do {
                let answer = try await offMain { try core.updateBase(project: name) }
                toast = answer.isRefused ? nil : answer.says
                guard answer.isRefused else { return }
                failed(answer.says)
                // The person can be at another computer by now, which says it without a button.
                if failure == answer.says { helps = answer.helps }
            } catch {
                toast = nil
                failed(error.says)
            }
        }
    }

    private func openTalk(_ open: (TalkListener) throws -> TalkScreen) {
        do {
            talk = try TalkModel(open: open)
        } catch {
            toast = error.says
        }
    }

    func openTask(_ project: String, _ number: UInt64) {
        do {
            task = TaskModel(try core.task(project: project, number: number), number: number)
        } catch {
            toast = error.says
        }
    }
}

extension TaskToStart {
    static let blank = TaskToStart(
        project: "", text: "", agent: nil, issue: nil, urgency: .normal, scope: ""
    )

    /// The person has written nothing.
    var isBlank: Bool { text.isEmpty && scope.isEmpty && issue == nil }
}

extension Place {
    /// A name of a project or of a group has no space.
    init(kept: String?) {
        let parts = (kept ?? "").split(separator: " ", maxSplits: 1).map(String.init)
        switch (parts.first, parts.last) {
        case ("group", let id?): self = .group(id: id)
        case ("project", let name?): self = .project(name: name)
        default: self = .all
        }
    }

    var kept: String {
        switch self {
        case .all: "all"
        case .group(let id): "group \(id)"
        case .project(let name): "project \(name)"
        }
    }
}

/// It is called from threads of the core. Both are set before the first screen is drawn, and the
/// lock is for a core that is faster than that.
private final class Bridge: Listener, @unchecked Sendable {
    private let lock = NSLock()
    private var change: (@Sendable () -> Void)?
    private var record: (@Sendable (String, String) -> Void)?

    var onChange: (@Sendable () -> Void)? {
        get { lock.withLock { change } }
        set { lock.withLock { change = newValue } }
    }

    var onRecord: (@Sendable (String, String) -> Void)? {
        get { lock.withLock { record } }
        set { lock.withLock { record = newValue } }
    }

    func changed() { onChange?() }
    func recordChanged(name: String, record: String) { onRecord?(name, record) }
}
