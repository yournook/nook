import SwiftUI

/// Something to show on a page of its own.
struct OpenLook: Identifiable {
    enum Source {
        case look(LookView)
        case evidence(EvidenceKey)
    }

    let id = UUID()
    let title: String
    let source: Source

    /// A commit has other lines than the whole change.
    var hasOtherLines: Bool {
        if case .look(.commit) = source { true } else { false }
    }

    var grows: Bool {
        if case .look(.log(_, grows: true)) = source { true } else { false }
    }

    var isEvidence: Bool {
        if case .evidence = source { true } else { false }
    }
}

/// A row of a file, in all that is shown.
struct RowPlace: Hashable {
    let file: Int
    let row: Int
}

extension Shown {
    /// `nil` if the reason is about no line of a change.
    var rowOfReason: RowPlace? {
        guard case .changes(let files) = self,
              let file = files.firstIndex(where: { $0.about != nil }), let row = files[file].about
        else { return nil }
        return RowPlace(file: file, row: Int(row))
    }
}

/// Writes notes on lines, which go along with a rejection.
@MainActor
struct NoteWriter {
    let task: TaskModel
    /// What the lines are about that are on the screen.
    let attempt: Attempt
    let notes: [NoteView]
    /// Opens the sheet for a note. It belongs to what stays on the screen if the lines are read
    /// again.
    let open: (NoteTarget) -> Void

    /// `nil` if the lines are not those of the task as it is now, or nothing can be rejected.
    init?(_ task: TaskModel, showing attempt: Attempt?, open: @escaping (NoteTarget) -> Void) {
        self.open = open
        guard let view = task.view, view.canNote, let attempt, view.attempt == attempt else {
            return nil
        }
        (self.task, self.attempt, notes) = (task, attempt, view.notes)
    }

    func note(_ path: String, _ row: RowView) -> NoteView? {
        guard let (side, line) = row.place else { return nil }
        return notes.first { !$0.isGone && $0.path == path && $0.side == side && $0.line == line }
    }
}

extension RowView {
    var place: (Side, UInt32)? {
        if kind == .removed { return old.map { (.old, $0) } }
        return new.map { (.new, $0) }
    }
}

struct LookSheet: View {
    @Environment(\.dismiss) private var dismiss
    let task: TaskModel
    let item: OpenLook
    @State private var writing: NoteTarget?
    @State private var isLog = false

    var body: some View {
        VStack(spacing: 0) {
            SheetHead(title: item.title) { dismiss() }
                .lineLimit(2)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
            ScrollViewReader { scroll in
                ScrollView {
                    LookedAt(task: task, item: item) { writing = $0 } onReady: { shown in
                        if case .log = shown { isLog = true }
                        guard case .evidence = item.source, let row = shown.rowOfReason else {
                            return
                        }
                        scroll.scrollTo(row, anchor: .center)
                    }
                    .padding(.bottom, 24)
                }
                .staysAtEnd(item.grows || isLog && item.isEvidence)
            }
        }
        .background(Palette.panel)
        .presentationSizing(.page)
        .sheet(item: $writing) { NoteSheet(target: $0) }
    }
}

/// What an item shows. It is read again once the agent has made something else.
struct LookedAt: View {
    let task: TaskModel
    let item: OpenLook
    let write: (NoteTarget) -> Void
    var onReady: (Shown) -> Void = { _ in }
    @State private var loaded = Loaded.reading
    @State private var attempt: Attempt?
    @State private var tries = 0

    private struct Need: Hashable {
        let tries: Int
        let returns: Int
        let attempt: Attempt?
    }

    var body: some View {
        LoadedView(loaded: loaded, isExcerpt: false, notes: notes, onSight: saw, showAll: {}) {
            tries += 1
        }
        .task(id: Need(tries: tries, returns: task.returns, attempt: now)) { await read() }
        .onChange(of: isReady) { if case .ready(let shown) = loaded { onReady(shown) } }
    }

    private var isReady: Bool { if case .ready = loaded { true } else { false } }

    /// What is shown is about this. A log is that of its step, whatever is committed since.
    private var now: Attempt? {
        guard let attempt = task.view?.attempt else { return nil }
        if case .look(.log) = item.source { return Attempt(run: attempt.run, commit: nil) }
        return attempt
    }

    private var notes: NoteWriter? {
        item.hasOtherLines ? nil : NoteWriter(task, showing: attempt, open: write)
    }

    private func saw(_ isOnScreen: Bool) {
        if isOnScreen, case .evidence(let key) = item.source { task.saw(key) }
    }

    private func read() async {
        if attempt != now {
            loaded = .reading
        } else if isReady, !item.grows {
            return
        }
        attempt = now
        switch item.source {
        case .look(let look):
            await task.show(look) { if !Task.isCancelled { loaded = $0 } }
        case .evidence(let key):
            let gone = Loaded.failed(say("The task has gone on since. Close this to see it."))
            guard key.edition == task.view?.edition else { return loaded = gone }
            await task.load(key)
            loaded = task.evidence[key] ?? gone
        }
    }
}

extension View {
    /// Of a log that is still written, the last lines are in sight until the person scrolls.
    func staysAtEnd(_ stays: Bool) -> some View {
        defaultScrollAnchor(stays ? .bottom : .top, for: .initialOffset)
            .defaultScrollAnchor(stays ? .bottom : .top, for: .sizeChanges)
    }
}

extension View {
    /// Whether this is on the screen, if it is what a person has to see.
    @ViewBuilder fileprivate func tells(_ onSight: ((Bool) -> Void)?) -> some View {
        if let onSight {
            onScrollVisibilityChange(threshold: 0.5, onSight).onDisappear { onSight(false) }
        } else {
            self
        }
    }
}

/// An excerpt is next to its reason, with a button that shows all of it.
struct LoadedView: View {
    let loaded: Loaded
    let isExcerpt: Bool
    let notes: NoteWriter?
    /// Called with whether the part that the reason is about is on the screen.
    let onSight: (Bool) -> Void
    let showAll: () -> Void
    let retry: () -> Void

    var body: some View {
        switch loaded {
        case .reading:
            ProgressView().frame(maxWidth: .infinity).padding(36)
        case .failed(let why):
            VStack(alignment: .leading, spacing: 10) {
                Text(why).face(.regular, 15).foregroundStyle(Palette.red)
                Button(say("Try again"), action: retry).buttonStyle(WideButton(fills: false))
            }
            .padding(16)
        case .ready(.text(let text)):
            Text(text)
                .face(.regular, 15)
                .foregroundStyle(Palette.body)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 18)
                .padding(.vertical, 6)
                .overlay(alignment: .top) { beginning }
        case .ready(.page(let url)):
            PageLink(url: url).padding(16).overlay(alignment: .top) { beginning }
        case .ready(.log(let parts)):
            LogView(parts: parts, isExcerpt: isExcerpt, onSight: onSight, showAll: showAll)
        case .ready(.changes(let files)):
            ChangesView(
                files: files, isExcerpt: isExcerpt, notes: notes, onSight: onSight, showAll: showAll
            )
        }
    }

    private var beginning: some View {
        Color.clear.frame(height: 40).tells(onSight).allowsHitTesting(false)
    }
}

/// Only a tap opens it.
struct PageLink: View {
    let url: String

    var body: some View {
        if let link = URL(string: url), link.scheme == "https" {
            VStack(alignment: .leading, spacing: 8) {
                Text(url).face(.mono, 13).foregroundStyle(Palette.dim)
                Link(say("Open on GitHub"), destination: link).buttonStyle(WideButton(fills: false))
            }
        }
    }
}

private struct LogView: View {
    let parts: [LogPart]
    let isExcerpt: Bool
    let onSight: (Bool) -> Void
    let showAll: () -> Void

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(Array(parts.enumerated()), id: \.offset) { at, part in
                if let name = part.name {
                    Text(name)
                        .face(.monoBold, 12)
                        .foregroundStyle(Palette.dim)
                        .padding(.vertical, 6)
                }
                let first = isExcerpt ? Int(part.excerptFrom) : 0
                if first > 0 {
                    Button(say(one: "Show {count} line before", many: "Show {count} lines before", count: first), action: showAll)
                        .face(.medium, 14)
                        .foregroundStyle(Palette.ink)
                        .frame(minHeight: 40)
                } else if part.leftOut > 0 {
                    Text(say(
                    one: "{count} line before these is only on the computer",
                    many: "{count} lines before these are only on the computer", count: Int(part.leftOut)
                ))
                        .face(.regular, 13)
                        .foregroundStyle(Palette.dim)
                        .padding(.vertical, 6)
                }
                ForEach(first..<part.lines.count, id: \.self) { row in
                    // Why it failed is at the end.
                    let isLast = at == parts.count - 1 && row == part.lines.count - 1
                    Text(part.lines[row].isEmpty ? " " : part.lines[row])
                        .tells(isLast ? onSight : nil)
                        .face(.mono, 12.5)
                        .foregroundStyle(Palette.body)
                        .textSelection(.enabled)
                        .padding(.vertical, 1.5)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 18)
    }
}

private struct ChangesView: View {
    let files: [FileView]
    let isExcerpt: Bool
    let notes: NoteWriter?
    let onSight: (Bool) -> Void
    let showAll: () -> Void

    var body: some View {
        let reason = Shown.changes(files: files).rowOfReason
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(Array(files.enumerated()), id: \.offset) { number, file in
                FileHead(file: file).tells(reason == nil && number == 0 ? onSight : nil)
                let rows = shown(of: file)
                if rows.lowerBound > 0 {
                    more(say(
                        one: "Show {count} line before", many: "Show {count} lines before",
                        count: rows.lowerBound
                    ))
                }
                ForEach(rows.map { RowPlace(file: number, row: $0) }, id: \.self) { place in
                    let at = place.row
                    DiffRow(row: file.rows[at], isAbout: file.about.map(Int.init) == at)
                        .tells(place == reason ? onSight : nil)
                        .onTapGesture { write(file.path, file.rows[at]) }
                        .accessibilityAddTraits(notes == nil ? [] : .isButton)
                        .accessibilityHint(notes == nil ? "" : say("Writes a note"))
                    if let note = notes?.note(file.path, file.rows[at]) {
                        NoteLine(note: note) { write(file.path, file.rows[at]) }
                    }
                }
                if rows.upperBound < file.rows.count {
                    more(say(
                        one: "Show {count} more line", many: "Show {count} more lines",
                        count: file.rows.count - rows.upperBound
                    ))
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func shown(of file: FileView) -> Range<Int> {
        isExcerpt ? Int(file.excerptFrom)..<Int(file.excerptTo) : 0..<file.rows.count
    }

    private func more(_ text: String) -> some View {
        Button(text, action: showAll)
            .face(.medium, 14)
            .foregroundStyle(Palette.ink)
            .padding(.horizontal, 18)
            .frame(minHeight: 40)
    }

    private func write(_ path: String, _ row: RowView) {
        guard let notes, let (side, line) = row.place else { return }
        let text = row.parts.map(\.text).joined()
        let before = notes.note(path, row)
        notes.open(NoteTarget(
            task: notes.task, attempt: notes.attempt, path: path, side: side, line: line,
            code: text, before: before?.text ?? "", number: before?.number
        ))
    }
}

private struct FileHead: View {
    let file: FileView

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Flow(gap: 8) {
                Text(file.name).face(.monoBold, 13).foregroundStyle(Palette.ink)
                if let change = file.change {
                    Text(change).face(.medium, 13).foregroundStyle(Palette.muted)
                }
                Text(verbatim: "+\(file.added)").face(.mono, 13).foregroundStyle(Palette.green)
                Text(verbatim: "−\(file.removed)").face(.mono, 13).foregroundStyle(Palette.red)
            }
            if let says = file.says {
                Text(says).face(.regular, 14).foregroundStyle(Palette.dim)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 10)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

private struct DiffRow: View {
    let row: RowView
    let isAbout: Bool

    var body: some View {
        if row.kind == .place {
            Text(row.parts.first?.text ?? "")
                .face(.mono, 11.5)
                .foregroundStyle(Palette.dim)
                .lineLimit(1)
                .padding(.horizontal, 18)
                .padding(.vertical, 6)
        } else {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(verbatim: row.place.map { "\($0.1)" } ?? "")
                    .face(.mono, 11)
                    .foregroundStyle(Palette.dim)
                    .frame(width: 34, alignment: .trailing)
                Text(verbatim: sign).face(.mono, 12.5).foregroundStyle(signColor)
                Text(code)
                    .face(.mono, 12.5)
                    .foregroundStyle(Palette.ink)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.trailing, 10)
            .padding(.vertical, 2)
            .background(ground)
            .background(isAbout ? Palette.about : .clear)
            .contentShape(.rect)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(spoken)
        }
    }

    private var code: AttributedString {
        var all = AttributedString()
        for part in row.parts {
            var text = AttributedString(part.text)
            if part.isChanged {
                text.backgroundColor = row.kind == .added ? Palette.addedPart : Palette.removedPart
            }
            all += text
        }
        if row.lacksNewline {
            var text = AttributedString("  " + say("No line break at the end"))
            text.foregroundColor = Palette.dim
            all += text
        }
        return all
    }

    private var sign: String {
        switch row.kind {
        case .added: "+"
        case .removed: "−"
        case .same, .place: " "
        }
    }

    private var signColor: Color { row.kind == .added ? Palette.green : Palette.red }

    private var ground: Color {
        switch row.kind {
        case .added: Palette.added
        case .removed: Palette.removed
        case .same, .place: .clear
        }
    }

    private var spoken: String {
        let kind = switch row.kind {
        case .added: say("Added line")
        case .removed: say("Removed line")
        case .same, .place: say("Line")
        }
        let text = row.parts.map(\.text).joined()
        return "\(kind) \(row.place.map { "\($0.1)" } ?? ""): \(text)"
    }
}

private struct NoteLine: View {
    let note: NoteView
    let edit: () -> Void

    var body: some View {
        Button(action: edit) {
            Text(note.text)
                .face(.regular, 14)
                .foregroundStyle(Palette.ink)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(10)
                .background(Palette.button, in: .rect(cornerRadius: 8))
                .overlay(alignment: .leading) {
                    Rectangle().fill(Palette.yellowMark).frame(width: 3)
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 6)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(say("Your note: {note}", ["note": note.text]))
    }
}

struct NoteTarget: Identifiable {
    let id = UUID()
    let task: TaskModel
    let attempt: Attempt
    let path: String
    let side: Side
    let line: UInt32
    let code: String
    let before: String
    /// That of the note, if there is one.
    let number: UInt64?
}

struct NoteSheet: View {
    @Environment(\.dismiss) private var dismiss
    @FocusState private var isWriting: Bool
    let target: NoteTarget
    @State private var text = ""
    @State private var problem: String?
    @State private var isSending = false

    var body: some View {
        FittedSheet(problem: problem) {
            VStack(alignment: .leading, spacing: 14) {
                SheetHead(title: say("Note on line {line}", ["line": "\(target.line)"])) { dismiss() }
                Text(target.code)
                    .face(.mono, 13)
                    .foregroundStyle(Palette.body)
                    .lineLimit(3)
                WritingField(prompt: say("What should change here?"), text: $text, lines: 3)
                    .focused($isWriting)
                Text(say("The agent gets it with the next rejection."))
                    .face(.regular, 14)
                    .foregroundStyle(Palette.dim)
            }
        } buttons: {
            if let number = target.number {
                Button(say("Remove")) { send { try await write("") } }
                    .buttonStyle(WideButton())
                    .disabled(isSending)
                Button(say("Settled | a button at a note on a line")) { send { try await target.task.settle(number, true) } }
                    .buttonStyle(WideButton())
                    .disabled(isSending)
            }
            Button(say("Keep the note")) { send { try await write(text) } }
                .buttonStyle(WideButton(weight: .strong))
                .disabled(isSending || text.allSatisfy(\.isWhitespace))
        }
        .interactiveDismissDisabled(text != target.before)
        .onAppear {
            text = target.task.core.noteText(
                run: target.attempt.run, path: target.path, side: target.side, line: target.line,
                before: target.before
            )
            isWriting = true
        }
        .onChange(of: text) { _, text in
            target.task.core.keepNoteText(
                run: target.attempt.run, path: target.path, side: target.side, line: target.line,
                before: target.before, text: text
            )
        }
    }

    private func write(_ text: String) async throws {
        try await target.task.write(
            note: text, of: target.attempt, path: target.path, side: target.side, line: target.line
        )
    }

    /// The computer keeps the note, so the sheet stays until it has it.
    private func send(_ work: @escaping () async throws -> Void) {
        isSending = true
        problem = nil
        Task {
            do {
                try await work()
                dismiss()
            } catch {
                problem = error.says
            }
            isSending = false
        }
    }
}
