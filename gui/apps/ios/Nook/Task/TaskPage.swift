import SwiftUI

/// A task on a whole page: why it needs the person, what shows that, and what can be done.
struct TaskPage: View {
    let computer: OpenComputer
    let task: TaskModel
    @State private var showsSeldom = false
    @State private var open: OpenLook?

    var body: some View {
        VStack(spacing: 0) {
            if let view = task.view {
                head(view)
                ScrollViewReader { scroll in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 6) {
                            content(view) { scroll.scrollTo("things", anchor: .top) }
                        }
                        .padding(.horizontal, 16)
                        .padding(.bottom, 24)
                    }
                }
                .overlay(alignment: .bottom) { Toast(computer: computer) }
                TaskButtons(view: view, acting: task.acting) { begin($0) }
            } else {
                Gone { computer.task = nil }
            }
        }
        .background(Palette.panel)
        .taskQuestions(computer: computer, task: task)
        .sheet(item: $open) { LookSheet(task: task, item: $0) }
    }

    private func begin(_ action: Action) {
        task.acting.begin(action, of: task, in: computer)
    }

    private func head(_ view: TaskView) -> some View {
        HStack(spacing: 0) {
            Text(view.place ?? say("Task {id}", ["id": "\(view.card.number)"]))
                .face(.monoBold, 13)
                .foregroundStyle(view.card.tone.color)
            if view.place != nil {
                Text(verbatim: "  " + say("Task {id}", ["id": "\(view.card.number)"]))
                    .face(.mono, 13)
                    .foregroundStyle(Palette.dim)
            }
            Spacer()
            if let next = view.nextWaiting {
                SquareButton(symbol: "chevron.right", label: say("Next task that needs you")) {
                    computer.openTask(next.project, next.number)
                }
            }
            SquareButton(symbol: "xmark", label: say("Close")) { computer.task = nil }
        }
        .padding(.leading, 20)
        .padding(.trailing, 6)
        .frame(minHeight: 52)
    }

    @ViewBuilder
    private func content(_ view: TaskView, onNext: @escaping () -> Void) -> some View {
        Text(view.card.title)
            .face(.regular, 17)
            .foregroundStyle(Palette.muted)
            .padding(.top, 12)
            .accessibilityAddTraits(.isHeader)
        if let notice = computer.board.notice { Notice(text: notice) }
        if let problem = view.problem {
            Notice(text: problem, tone: .stopped)
            Button(say("Try again")) { task.read() }.buttonStyle(WideButton(fills: false))
        }
        if let asked = view.sections.first { AskedView(section: asked, more: view.askedMore) }
        if view.things.isEmpty {
            StatusBlock(status: view.status)
        } else {
            LookAtHead(view: view).id("things")
            ForEach(Array(view.things.enumerated()), id: \.offset) { at, thing in
                let at = UInt32(at)
                if view.current == at {
                    ThingCard(
                        task: task, view: view, thing: at, isCovered: open != nil,
                        close: { task.open(nil) }
                    )
                    if let next = view.next {
                        NextThing(thing: view.things[Int(next)]) {
                            task.open(next)
                            onNext()
                        }
                        .padding(.top, 12)
                        .padding(.bottom, 16)
                    }
                } else {
                    ThingRow(thing: thing) { task.open(at) }
                }
            }
        }
        if !view.isRead && view.problem == nil {
            ProgressView().frame(maxWidth: .infinity).padding(32)
        }
        ForEach(Array(view.sections.dropFirst().enumerated()), id: \.offset) { _, section in
            if !section.isSeldom || showsSeldom {
                SectionBlock(task: task, section: section) { open = $0 }
            }
        }
        if !showsSeldom, view.sections.contains(where: \.isSeldom) {
            Button(say("Show all details")) { showsSeldom = true }
                .buttonStyle(WideButton())
                .padding(.top, 14)
        }
    }
}

struct Gone: View {
    let close: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            Text(say("This task is not there anymore."))
                .face(.regular, 16)
                .foregroundStyle(Palette.muted)
            Button(say("Close"), action: close).buttonStyle(WideButton(fills: false))
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct StatusBlock: View {
    let status: StatusView

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            MarkView(symbol: status.symbol, turns: status.turns, tone: status.tone, size: 15)
            VStack(alignment: .leading, spacing: 4) {
                Text(status.name)
                    .face(.bold, 19)
                    .foregroundStyle(status.tone == .quiet ? Palette.ink : status.tone.color)
                if !status.more.isEmpty {
                    Text(status.more).face(.regular, 15).foregroundStyle(Palette.body)
                }
                if !status.next.isEmpty {
                    Text(status.next).face(.regular, 14).foregroundStyle(Palette.dim)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .background(Palette.button, in: .rect(cornerRadius: 9))
        .padding(.top, 10)
    }
}

/// What was asked comes first, because everything else is judged by it. The title is its first line.
struct AskedView: View {
    let section: SectionView
    let more: String?
    @State private var isWhole = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(section.items.enumerated()), id: \.offset) { at, item in
                if at == 0 || isWhole, case .text(let text) = item.look {
                    Flow(gap: 8) {
                        Text(at == 0 ? say("Asked") : item.name)
                            .face(.semibold, 14)
                            .foregroundStyle(Palette.ink)
                        if at == 0 {
                            Text(item.name).face(.regular, 14).foregroundStyle(Palette.dim)
                        }
                    }
                    if let shown = isWhole ? text : more {
                        Text(shown)
                            .face(.regular, 15)
                            .foregroundStyle(Palette.body)
                            .lineLimit(isWhole ? nil : 2)
                            .textSelection(.enabled)
                    }
                }
            }
            if isLong {
                Button(isWhole ? say("Show less") : say("Show all")) { isWhole.toggle() }
                    .face(.medium, 14)
                    .foregroundStyle(Palette.ink)
                    .frame(minHeight: 32)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 4)
    }

    private var isLong: Bool {
        guard let more else { return section.items.count > 1 }
        return section.items.count > 1 || more.count > 80 || more.contains("\n")
    }
}

struct LookAtHead: View {
    let view: TaskView

    var body: some View {
        HStack(spacing: 10) {
            Text(say("Look at"))
                .face(.semibold, 14)
                .foregroundStyle(Palette.yellow)
            HStack(spacing: 3) {
                ForEach(Array(view.things.enumerated()), id: \.offset) { _, thing in
                    RoundedRectangle(cornerRadius: 2)
                        .fill(thing.isSeen ? Palette.yellowMark : Palette.line)
                        .frame(maxWidth: 14, maxHeight: 5)
                }
            }
            Text(verbatim: say("{seen} of {count}", ["seen": "\(view.seen)", "count": "\(view.things.count)"]))
                .face(.regular, 14)
                .foregroundStyle(Palette.dim)
        }
        .padding(.horizontal, 10)
        .padding(.top, 16)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(say(
            "Look at, {seen} of {count} looked at",
            ["seen": "\(view.seen)", "count": "\(view.things.count)"]
        ))
        .accessibilityAddTraits(.isHeader)
    }
}

/// One that is not open: its reasons in one line, and below them what they are about.
struct ThingRow: View {
    let thing: ThingView
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Dot(isSeen: thing.isSeen)
                VStack(alignment: .leading, spacing: 2) {
                    Text(thing.title).face(.semibold, 15).foregroundStyle(Palette.ink)
                    if let about = thing.about {
                        AboutThing(thing: thing, about: about).foregroundStyle(Palette.dim)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityValue(thing.isSeen ? say("Looked at") : say("Not looked at"))
    }
}

/// The path of a file, or the name of a gate, in one line.
struct AboutThing: View {
    let thing: ThingView
    let about: String

    var body: some View {
        Text(about)
            .face(thing.isFile ? .mono : .regular, 13)
            .lineLimit(1)
            .truncationMode(.head)
    }
}

struct Dot: View {
    let isSeen: Bool

    var body: some View {
        Circle()
            .strokeBorder(Palette.yellowMark, lineWidth: isSeen ? 1.5 : 5)
            .frame(width: 8, height: 8)
            .alignmentGuide(.firstTextBaseline) { $0[.bottom] + 2 }
            .accessibilityHidden(true)
    }
}

/// A thing to look at: why, and right below that what shows it.
struct ThingCard: View {
    let task: TaskModel
    let view: TaskView
    let thing: UInt32
    /// Something else is over it.
    let isCovered: Bool
    /// `nil` if it is always open.
    let close: (() -> Void)?
    @Environment(\.scenePhase) private var phase
    @State private var chosen: UInt32 = 0
    @State private var open: OpenLook?
    /// That whose part about the thing is on the screen.
    @State private var sight: EvidenceKey?

    /// The thing can have less evidence once it is read again.
    private var at: UInt32 { chosen < names.count ? chosen : 0 }
    private var key: EvidenceKey {
        EvidenceKey(edition: view.edition ?? 0, thing: thing, at: at)
    }
    private var shown: ThingView { view.things[Int(thing)] }
    private var names: [String] { shown.evidence }

    /// The line of a reason leads to what shows it, so only the rest needs a button.
    private var others: [UInt32] {
        let byLine = Set(shown.whys.filter { $0.line != nil }.map(\.evidence))
        let all = names.indices.map { UInt32($0) }.filter { !byLine.contains($0) }
        return all.count + min(byLine.count, 1) > 1 ? all : []
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            if !others.isEmpty {
                ScrollView(.horizontal) {
                    HStack(spacing: 6) { ForEach(others, id: \.self) { choice($0) } }
                        .padding(.horizontal, 10)
                }
                .scrollIndicators(.hidden)
            }
            LoadedView(
                loaded: task.evidence[key] ?? .reading, isExcerpt: true, notes: notes,
                onSight: { [key] isOnScreen in
                    if isOnScreen { sight = key } else if sight == key { sight = nil }
                }
            ) {
                open = OpenLook(title: names.isEmpty ? "" : names[Int(at)], source: .evidence(key))
            } retry: {
                Task { await task.load(key) }
            }
            // So that what is on the screen is told anew for each.
            .id(key)
            .padding(.bottom, 10)
        }
        .background(Palette.card)
        .clipShape(.rect(cornerRadius: 14))
        // What was read is thrown away when the task goes on, and what failed when the connection
        // is back.
        .task(id: Need(key: key, isMissing: task.evidence[key] == nil)) { await task.load(key) }
        .onChange(of: seen, initial: true) { _, seen in if let seen { task.saw(seen) } }
        .sheet(item: $open) { LookSheet(task: task, item: $0) }
    }

    private struct Need: Hashable {
        let key: EvidenceKey
        let isMissing: Bool
    }

    /// What the person has in front of them now.
    private var seen: EvidenceKey? {
        guard sight == key, phase == .active, !isCovered, open == nil, task.writing == nil,
              task.acting.question == nil, case .ready = task.evidence[key], !shown.isSeen
        else { return nil }
        return key
    }

    private var notes: NoteWriter? {
        NoteWriter(task, showing: view.attempt) { task.writing = $0 }
    }

    private var head: some View {
        HStack(alignment: .top, spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(Array(shown.whys.enumerated()), id: \.offset) { _, why in reason(why) }
                // The changes of a file have its path above them.
                if let about = shown.about, !shown.isFile {
                    Text(about).face(.regular, 15).foregroundStyle(Palette.body)
                }
            }
            .padding(.vertical, 14)
            Spacer(minLength: 0)
            if let close { SquareButton(symbol: "chevron.up", label: say("Show less"), action: close) }
        }
        .padding(.leading, 18)
        .padding(.trailing, close == nil ? 18 : 4)
    }

    private func reason(_ why: WhyView) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(why.title)
                    .face(.bold, 18)
                    .foregroundStyle(shown.isBad ? Palette.red : Palette.yellow)
                    .accessibilityAddTraits(.isHeader)
                if let line = why.line {
                    Button(say("line {line}", ["line": "\(line)"])) { chosen = why.evidence }
                        .face(.mono, 13)
                        .foregroundStyle(at == why.evidence ? Palette.ink : Palette.dim)
                        .underline(at != why.evidence)
                        .frame(minHeight: 32)
                        .accessibilityAddTraits(at == why.evidence ? .isSelected : [])
                }
            }
            if let says = why.says {
                Text(says).face(.regular, 15).foregroundStyle(Palette.body)
            }
        }
    }

    private func choice(_ at: UInt32) -> some View {
        Button(names[Int(at)]) { chosen = at }
            .face(.medium, 13)
            .lineLimit(1)
            .foregroundStyle(at == self.at ? Palette.ink : Palette.dim)
            .padding(.horizontal, 10)
            .frame(minHeight: 34)
            .background(at == self.at ? Palette.button : .clear, in: .rect(cornerRadius: 7))
            .accessibilityAddTraits(at == self.at ? .isSelected : [])
    }
}

/// Below the card of the open thing, and not a part of it.
private struct NextThing: View {
    let thing: ThingView
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(say("Next to look at")).face(.regular, 13)
                    HStack(spacing: 8) {
                        Circle().fill(Palette.yellowMark).frame(width: 8, height: 8)
                        Text(thing.title).face(.semibold, 15).multilineTextAlignment(.leading)
                    }
                    if let about = thing.about { AboutThing(thing: thing, about: about) }
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.system(size: 12, weight: .bold))
            }
            .foregroundStyle(Palette.onInk)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(minHeight: 48)
            .background(Palette.ink, in: .rect(cornerRadius: 12))
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}

struct SectionBlock: View {
    let task: TaskModel
    let section: SectionView
    let open: (OpenLook) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(section.title)
                    .face(.semibold, 14)
                    .foregroundStyle(Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                if let sub = section.sub {
                    Text(sub).face(.regular, 14).foregroundStyle(Palette.dim)
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, 18)
            .padding(.bottom, 4)
            ForEach(Array(section.items.enumerated()), id: \.offset) { _, item in
                HStack(spacing: 0) {
                    Button {
                        open(OpenLook(title: item.name, source: .look(item.look)))
                    } label: {
                        ItemRow(item: item)
                    }
                    .buttonStyle(.plain)
                    if let note = item.note { SettleButton(task: task, note: note) }
                }
            }
        }
    }
}

/// Whether a note of the person goes along with a rejection.
private struct SettleButton: View {
    let task: TaskModel
    let note: SettledView
    @State private var isSending = false
    @State private var problem: String?

    var body: some View {
        Button(note.isSettled ? say("Open again | a button at a note on a line") : say("Settled | a button at a note on a line")) {
            isSending = true
            Task {
                do {
                    try await task.settle(note.number, !note.isSettled)
                } catch {
                    problem = error.says
                }
                isSending = false
            }
        }
        .face(.medium, 14)
        .foregroundStyle(Palette.ink)
        .padding(.horizontal, 10)
        .frame(minHeight: 40)
        .disabled(isSending)
        .alert(say("The note stays as it is."), isPresented: isWrong) {
            Button(say("Close")) {}
        } message: {
            Text(problem ?? "")
        }
    }

    private var isWrong: Binding<Bool> {
        Binding { problem != nil } set: { if !$0 { problem = nil } }
    }
}

private struct ItemRow: View {
    let item: ItemView

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            if let symbol = item.symbol {
                MarkView(symbol: symbol, turns: item.turns, tone: item.tone).frame(width: 14)
            }
            Text(item.name)
                .face(item.file == nil ? .regular : .mono, item.file == nil ? 15 : 13)
                .foregroundStyle(Palette.ink)
                .lineLimit(item.file == nil ? 2 : 1)
                .truncationMode(item.file == nil ? .tail : .head)
                .multilineTextAlignment(.leading)
                .layoutPriority(1)
            if let more = item.more {
                Text(more)
                    .face(.regular, 14)
                    .foregroundStyle(moreColor)
                    .lineLimit(1)
                    // A hash says nothing without its end.
                    .fixedSize(horizontal: more.count < 9, vertical: false)
            }
            Spacer(minLength: 0)
            if let file = item.file { counts(file) }
            if let right = item.right {
                Text(right)
                    .face(.mono, 12)
                    .foregroundStyle(Palette.dim)
                    .lineLimit(1)
                    .fixedSize()
            }
        }
        .padding(.horizontal, 10)
        .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }

    private var moreColor: Color { item.tone == .stopped ? Palette.red : Palette.dim }

    @ViewBuilder private func counts(_ file: FileCounts) -> some View {
        HStack(spacing: 6) {
            if file.notes > 0 {
                Text(say(one: "{count} note", many: "{count} notes", count: Int(file.notes)))
                    .foregroundStyle(Palette.yellow)
            }
            if file.isNew { Text(say("New")).foregroundStyle(Palette.green) }
            if let added = file.added {
                Text(verbatim: "+\(added)").foregroundStyle(Palette.green)
            }
            if let removed = file.removed {
                Text(verbatim: "−\(removed)").foregroundStyle(Palette.red)
            }
        }
        .face(.mono, 12)
    }
}
