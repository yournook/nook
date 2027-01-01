import SwiftUI

/// A task where there is room: the list at the left, and what was chosen in it at the right.
struct TaskWide: View {
    let computer: OpenComputer
    let task: TaskModel
    /// `nil` while the open reason is shown.
    @State private var item: OpenLook?
    @State private var showsSeldom = false

    var body: some View {
        if let view = task.view {
            VStack(spacing: 0) {
                head(view)
                HStack(spacing: 0) {
                    ScrollView { list(view) }
                        .frame(width: 236)
                        .background(Palette.rail)
                    VStack(spacing: 0) {
                        ScrollView { right(view) }
                            .staysAtEnd(item?.grows == true)
                            .overlay(alignment: .bottom) { Toast(computer: computer) }
                        TaskButtons(view: view, acting: task.acting) { next in
                            item = nil
                            task.open(reason: next)
                        } begin: {
                            task.acting.begin($0, of: task, in: computer)
                        }
                        .padding(.horizontal, 12)
                    }
                }
            }
            .taskQuestions(computer: computer, task: task)
        } else {
            Gone { computer.task = nil }
        }
    }

    private func head(_ view: TaskView) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(view.card.title)
                .face(.regular, 17)
                .foregroundStyle(Palette.ink)
                .lineLimit(2)
                .accessibilityAddTraits(.isHeader)
            Text(verbatim: "Task \(view.card.number) · \(view.card.age)")
                .face(.mono, 13)
                .foregroundStyle(Palette.dim)
            Spacer()
            if let place = view.place, let next = view.nextWaiting {
                Button("\(place), next task ›") { computer.openTask(next.project, next.number) }
                    .face(.regular, 14)
                    .foregroundStyle(Palette.muted)
                    .frame(minHeight: 40)
            }
            SquareButton(symbol: "xmark", label: "Close") { computer.task = nil }
        }
        .padding(.leading, 20)
        .padding(.trailing, 8)
        .frame(minHeight: 54)
    }

    private func list(_ view: TaskView) -> some View {
        LazyVStack(alignment: .leading, spacing: 2) {
            if !view.reasons.isEmpty { LookAtHead(view: view) }
            ForEach(Array(view.reasons.enumerated()), id: \.offset) { at, reason in
                let isOpen = item == nil && view.current == UInt32(at)
                Button {
                    item = nil
                    task.open(reason: UInt32(at))
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Dot(isSeen: reason.isSeen)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(reason.title).face(.medium, 15).foregroundStyle(Palette.ink)
                            if let about = reason.about {
                                Text(about)
                                    .face(reason.aboutIsPath ? .mono : .regular, 12.5)
                                    .foregroundStyle(Palette.dim)
                                    .lineLimit(1)
                                    .truncationMode(.head)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(10)
                    .background(isOpen ? Palette.pick : .clear, in: .rect(cornerRadius: 9))
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityValue(reason.isSeen ? "Looked at" : "Not looked at")
                .accessibilityAddTraits(isOpen ? .isSelected : [])
            }
            ForEach(Array(view.sections.enumerated()), id: \.offset) { _, section in
                if !section.isSeldom || showsSeldom {
                    SectionBlock(section: section) { item = $0 }
                }
            }
            if !showsSeldom, view.sections.contains(where: \.isSeldom) {
                Button("Show all details") { showsSeldom = true }
                    .buttonStyle(WideButton())
                    .padding(.top, 12)
            }
        }
        .padding(10)
    }

    @ViewBuilder private func right(_ view: TaskView) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let notice = computer.board.notice { Notice(text: notice) }
            if let problem = view.problem {
                Notice(text: problem, tone: .stopped)
                Button("Try again") { task.read() }.buttonStyle(WideButton(fills: false))
            }
            if let item {
                Text(item.title).face(.semibold, 20).foregroundStyle(Palette.ink)
                LookBlock(task: task, item: item).id(item.id)
            } else if let current = view.current {
                let reason = view.reasons[Int(current)]
                Flow(gap: 8) {
                    Text(reason.title)
                        .face(.bold, 22)
                        .foregroundStyle(reason.isBad ? Palette.red : Palette.yellow)
                    if let about = reason.about {
                        Text(about).face(.regular, 21).foregroundStyle(Palette.ink)
                    }
                }
                if let says = reason.says {
                    Text(says).face(.regular, 15).foregroundStyle(Palette.body)
                }
                EvidenceBlock(
                    task: task, view: view, reason: current, isCovered: false, onNext: nil
                )
                .id(current)
            } else if view.isRead || view.problem != nil {
                StatusBlock(status: view.status)
                if let asked = view.sections.first { AskedView(section: asked, more: view.askedMore) }
            } else {
                ProgressView().frame(maxWidth: .infinity).padding(48)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(24)
    }
}

/// What an item of the list shows, beside the list.
private struct LookBlock: View {
    let task: TaskModel
    let item: OpenLook
    @State private var loaded = Loaded.reading
    @State private var attempt: Attempt?
    @State private var tries = 0

    var body: some View {
        LoadedView(loaded: loaded, limit: nil, notes: notes, showAll: {}) { tries += 1 }
            .padding(.vertical, 10)
            .background(Palette.card, in: .rect(cornerRadius: 12))
            .task(id: [tries, task.returns]) { await read() }
    }

    private var notes: NoteWriter? {
        item.hasOtherLines ? nil : NoteWriter(task, showing: attempt)
    }

    private func read() async {
        if case .ready = loaded, !item.grows { return }
        attempt = task.view?.attempt
        guard case .look(let look) = item.source else { return }
        await task.show(look) { if !Task.isCancelled { loaded = $0 } }
    }
}
