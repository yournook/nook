import SwiftUI

/// A task where there is room: the list at the left, and what was chosen in it at the right.
struct TaskWide: View {
    let computer: OpenComputer
    let task: TaskModel
    /// `nil` while the open thing is shown.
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
                            task.open(next)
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
            Text(verbatim: "\(say("Task {id}", ["id": "\(view.card.number)"])) · \(view.card.age)")
                .face(.mono, 13)
                .foregroundStyle(Palette.dim)
            Spacer()
            if let place = view.place, let next = view.nextWaiting {
                Button(say("{place}, next task", ["place": place]) + " ›") { computer.openTask(next.project, next.number) }
                    .face(.regular, 14)
                    .foregroundStyle(Palette.muted)
                    .frame(minHeight: 40)
            }
            SquareButton(symbol: "xmark", label: say("Close")) { computer.task = nil }
        }
        .padding(.leading, 20)
        .padding(.trailing, 8)
        .frame(minHeight: 54)
    }

    private func list(_ view: TaskView) -> some View {
        LazyVStack(alignment: .leading, spacing: 2) {
            if !view.things.isEmpty { LookAtHead(view: view) }
            ForEach(Array(view.things.enumerated()), id: \.offset) { at, thing in
                let isOpen = item == nil && view.current == UInt32(at)
                ThingRow(thing: thing) {
                    item = nil
                    task.open(UInt32(at))
                }
                .background(isOpen ? Palette.pick : .clear, in: .rect(cornerRadius: 9))
                .accessibilityAddTraits(isOpen ? .isSelected : [])
            }
            ForEach(Array(view.sections.enumerated()), id: \.offset) { _, section in
                if !section.isSeldom || showsSeldom {
                    SectionBlock(task: task, section: section) { item = $0 }
                }
            }
            if !showsSeldom, view.sections.contains(where: \.isSeldom) {
                Button(say("Show all details")) { showsSeldom = true }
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
                Button(say("Try again")) { task.read() }.buttonStyle(WideButton(fills: false))
            }
            if let item {
                Text(item.title).face(.semibold, 20).foregroundStyle(Palette.ink)
                LookedAt(task: task, item: item) { task.writing = $0 }
                    .padding(.vertical, 10)
                    .background(Palette.card, in: .rect(cornerRadius: 12))
                    .id(item.id)
            } else if let current = view.current {
                ThingCard(task: task, view: view, thing: current, isCovered: false, close: nil)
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
