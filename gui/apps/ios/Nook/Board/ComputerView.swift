import SwiftUI

/// One computer: a page for each column on a phone, and the columns beside each other where there
/// is room.
struct ComputerView: View {
    enum Extra: String, Identifiable {
        case places, closed, newTask, computers, settings
        var id: String { rawValue }
    }

    @Environment(\.horizontalSizeClass) private var width
    @Bindable var computer: OpenComputer
    @State private var extra: Extra?

    var body: some View {
        GeometryReader { area in
            if width == .regular {
                let isWide = area.size.width >= 1000
                ZStack {
                    WideBoard(computer: computer, hasRail: isWide, extra: $extra)
                        .accessibilityHidden(computer.task != nil)
                    if let task = computer.task {
                        modal(task, in: area.size, isWide: isWide)
                    }
                }
            } else {
                PhoneBoard(computer: computer, extra: $extra)
                    .cover(computer.task) { computer.task = nil } page: { task in
                        TaskPage(computer: computer, task: task).talk(of: computer, if: true)
                    }
            }
        }
        .overlay(alignment: .bottom) {
            // An open task says it itself, where it is not over the buttons.
            if computer.task == nil { Toast(computer: computer) }
        }
        .talk(of: computer, if: width == .regular || computer.task == nil)
        .sheet(item: $extra) { extra in
            switch extra {
            case .places: PlacesView(computer: computer)
            case .closed: ClosedView(computer: computer)
            case .newTask: NewTaskView(computer: computer)
            case .computers: ComputersView()
            case .settings: SettingsView(computer: computer)
            }
        }
        .task {
            // The ages on the cards go on.
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(20))
                computer.refresh()
            }
        }
    }

    private func modal(_ task: TaskModel, in area: CGSize, isWide: Bool) -> some View {
        ZStack {
            Palette.veil
                .ignoresSafeArea()
                .onTapGesture { computer.task = nil }
                .accessibilityHidden(true)
            Group {
                if isWide {
                    TaskWide(computer: computer, task: task)
                } else {
                    TaskPage(computer: computer, task: task)
                }
            }
            .id(task.id)
            .background(Palette.panel)
            .clipShape(.rect(cornerRadius: 14))
            // In the dark, what is behind it has the same colour.
            .overlay {
                RoundedRectangle(cornerRadius: 14)
                    .strokeBorder(Palette.line)
                    .allowsHitTesting(false)
            }
            .frame(maxWidth: isWide ? 1080 : 640, maxHeight: isWide ? 760 : 900)
            .padding(24)
            .accessibilityAddTraits(.isModal)
        }
    }
}

/// What was said about the last action, for a moment. It takes a tap, so it is never over the
/// buttons of a task.
struct Toast: View {
    let computer: OpenComputer

    var body: some View {
        Group {
            if let text = computer.failure {
                HStack(alignment: .top, spacing: 8) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(text).face(.medium, 15).foregroundStyle(Palette.red)
                        if let place = computer.helps {
                            Button(say("Open terminal")) {
                                computer.failure = nil
                                computer.openTerminal(place.project, place.number)
                            }
                            .buttonStyle(WideButton(fills: false))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 10)
                    SquareButton(symbol: "xmark", label: say("Close")) { computer.failure = nil }
                }
                .padding(.leading, 16)
                .padding(.trailing, 4)
                .padding(.vertical, 4)
                .frame(maxWidth: 440)
                .background(Palette.surface, in: .rect(cornerRadius: 10))
                .overlay { RoundedRectangle(cornerRadius: 10).strokeBorder(Palette.line) }
                .padding(.horizontal, 16)
                .padding(.bottom, 16)
                .onAppear { AccessibilityNotification.Announcement(text).post() }
            } else if let text = computer.toast {
                Text(text)
                    .face(.medium, 15)
                    .foregroundStyle(Palette.onInk)
                    .frame(maxWidth: 440, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 12)
                    .background(Palette.ink, in: .rect(cornerRadius: 10))
                    .padding(.horizontal, 16)
                    .padding(.bottom, 16)
                    .onTapGesture { computer.toast = nil }
                    .task(id: text) {
                        AccessibilityNotification.Announcement(text).post()
                        try? await Task.sleep(for: .seconds(5))
                        if !Task.isCancelled { computer.toast = nil }
                    }
            }
        }
    }
}

/// What is not needed all the time.
struct MoreMenu: View {
    let computer: OpenComputer
    @Binding var extra: ComputerView.Extra?

    var body: some View {
        Menu {
            Button(say("New task"), systemImage: "plus") { extra = .newTask }
            if let lead = computer.board.lead {
                Button(lead, systemImage: "bubble.left") { computer.openLead() }
            }
            ProjectItems(computer: computer)
            Button(say("Closed tasks"), systemImage: "archivebox") { extra = .closed }
            Button(say("Computers"), systemImage: "desktopcomputer") { extra = .computers }
            Button(say("Settings | of nook"), systemImage: "gearshape") { extra = .settings }
        } label: {
            MenuDots()
        }
        .accessibilityLabel(say("More"))
    }
}

struct MenuDots: View {
    var body: some View {
        Image(systemName: "ellipsis")
            .font(.system(size: 17, weight: .semibold))
            .foregroundStyle(Palette.muted)
            .frame(width: 44, height: 44)
            .contentShape(.rect)
    }
}
