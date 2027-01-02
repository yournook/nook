import SwiftUI

/// The iPad: the projects at the left if there is room, and the four columns.
struct WideBoard: View {
    let computer: OpenComputer
    let hasRail: Bool
    @Binding var extra: ComputerView.Extra?

    private var board: BoardView { computer.board }

    var body: some View {
        HStack(spacing: 0) {
            if hasRail { rail.frame(width: 232) }
            panel
                .background(Palette.panel, in: .rect(cornerRadius: hasRail ? 14 : 0))
                .padding(hasRail ? 10 : 0)
                .padding(.leading, hasRail ? -10 : 0)
        }
        .background(hasRail ? Palette.rail : Palette.panel)
    }

    private var rail: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollView {
                PlaceList(computer: computer).padding(10).padding(.top, 8)
            }
            Button { extra = .computers } label: { railRow(say("Computers")) }
                .buttonStyle(.plain)
            Button { extra = .settings } label: { railRow(say("Settings | of nook")) }
                .buttonStyle(.plain)
        }
        .padding(.bottom, 14)
    }

    private func railRow(_ name: String) -> some View {
        Text(name)
            .face(.regular, 15)
            .foregroundStyle(Palette.body)
            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
            .padding(.horizontal, 22)
            .contentShape(.rect)
    }

    private var panel: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            if let notice = board.notice {
                Notice(text: notice).padding(.horizontal, 20).padding(.bottom, 8)
            }
            if board.isConnecting {
                ProgressView(say("Connecting")).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                columns.opacity(board.isOnline ? 1 : 0.6)
            }
        }
    }

    private var head: some View {
        HStack(spacing: 16) {
            if hasRail {
                Text(board.name).face(.semibold, 20).foregroundStyle(Palette.ink)
            } else {
                Button { extra = .places } label: {
                    HStack(spacing: 7) {
                        Text(board.name).face(.semibold, 20).foregroundStyle(Palette.ink)
                        Image(systemName: "chevron.down")
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(Palette.muted)
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("places")
                .accessibilityHint(say("Opens the list of projects"))
                let here = board.columns[2].cards.count
                if board.needsYou > here {
                    Text(verbatim: say("+{count} elsewhere", ["count": "\(Int(board.needsYou) - here)"]))
                        .face(.medium, 14)
                        .foregroundStyle(Palette.yellow)
                }
            }
            Spacer()
            // Without the rail, they are in the menu.
            if hasRail {
                Button { extra = .closed } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        Text(say("Closed tasks")).face(.regular, 15).foregroundStyle(Palette.muted)
                        Text(verbatim: "\(board.closed)")
                            .face(.mono, 13)
                            .foregroundStyle(Palette.dim)
                    }
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
            }
            if hasRail, let lead = board.lead {
                Button(lead) { computer.openLead() }
                    .buttonStyle(WideButton(fills: false))
            }
            Button(say("New task")) { extra = .newTask }
                .buttonStyle(WideButton(fills: false))
            if !hasRail {
                MoreMenu(computer: computer, extra: $extra)
            } else if board.terminal != nil || board.base != nil {
                Menu { ProjectItems(computer: computer) } label: { MenuDots() }
                    .accessibilityLabel(say("More"))
            }
        }
        .padding(.leading, 34)
        .padding(.trailing, 14)
        .frame(minHeight: 66)
    }

    /// The column that needs the person is the widest one.
    private var columns: some View {
        GeometryReader { area in
            let shares: [CGFloat] = [0.19, 0.25, 0.32, 0.24]
            let room = area.size.width - 20 * 5
            HStack(alignment: .top, spacing: 20) {
                ForEach(Array(board.columns.enumerated()), id: \.offset) { at, column in
                    columnView(column).frame(width: max(0, room * shares[at]))
                }
            }
            .padding(.horizontal, 20)
        }
    }

    private func columnView(_ column: ColumnView) -> some View {
        VStack(spacing: 8) {
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Text(column.name)
                    .face(.medium, 17)
                    .foregroundStyle(column.tone == .quiet ? Palette.muted : Palette.ink)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 2)
                Text(verbatim: "\(column.cards.count)")
                    .face(.monoBold, 13)
                    .foregroundStyle(column.tone.color)
                if let slots = column.slots {
                    Text(verbatim: say("of {total}", ["total": "\(slots)"])).face(.mono, 13).foregroundStyle(Palette.dim)
                }
            }
            .lineLimit(1)
            .padding(.horizontal, 14)
            ScrollView {
                LazyVStack(spacing: 10) {
                    if column.cards.isEmpty {
                        Text(column.nothing)
                            .face(.regular, 14)
                            .foregroundStyle(Palette.dim)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(14)
                    }
                    ForEach(column.cards, id: \.key) { card in
                        Button { computer.openTask(card.project, card.number) } label: {
                            CardFace(card: card, isChosen: isOpen(card))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.bottom, 20)
            }
            .scrollIndicators(.hidden)
        }
    }

    private func isOpen(_ card: CardView) -> Bool {
        computer.task?.view?.card.key == card.key
    }
}
