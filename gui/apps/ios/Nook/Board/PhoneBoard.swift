import SwiftUI

struct PhoneBoard: View {
    let computer: OpenComputer
    @Binding var extra: ComputerView.Extra?
    /// Until the person chooses, it is the column where something waits.
    @State private var chosen: Int?
    @Namespace private var line

    private var board: BoardView { computer.board }
    private var column: Int { chosen ?? Int(board.firstColumn) }
    /// Over all projects, only what needs the person is of interest here.
    private var isAll: Bool { board.place == .all }

    var body: some View {
        VStack(spacing: 0) {
            head
            if let notice = board.notice {
                Notice(text: notice).padding(.horizontal, 12).padding(.bottom, 8)
            }
            if board.isConnecting {
                Spacer()
                ProgressView(say("Connecting"))
                Spacer()
            } else if isAll {
                ColumnPage(computer: computer, column: board.columns[2], isNeedsYou: true)
                    .opacity(board.isOnline ? 1 : 0.6)
            } else {
                tabs.opacity(board.isOnline ? 1 : 0.6)
                TabView(selection: Binding(get: { column }, set: { chosen = $0 })) {
                    ForEach(Array(board.columns.enumerated()), id: \.offset) { at, column in
                        ColumnPage(computer: computer, column: column, isNeedsYou: at == 2)
                            .tag(at)
                    }
                }
                .tabViewStyle(.page(indexDisplayMode: .never))
                .opacity(board.isOnline ? 1 : 0.6)
            }
        }
        .background(Palette.background)
        .onChange(of: board.place) { chosen = nil }
    }

    private var head: some View {
        HStack {
            Button { extra = .places } label: {
                HStack(spacing: 7) {
                    Text(board.name)
                        .face(.semibold, 20)
                        .foregroundStyle(Palette.ink)
                        .lineLimit(1)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 11, weight: .bold))
                        .foregroundStyle(Palette.muted)
                }
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("places")
            .accessibilityHint(say("Opens the list of projects"))
            Spacer()
            MoreMenu(computer: computer, extra: $extra)
        }
        .padding(.leading, 17)
        .padding(.trailing, 2)
        .frame(minHeight: 54)
    }

    /// With large text, they are wider than the phone.
    private var tabs: some View {
        ViewThatFits(in: .horizontal) {
            tabRow
            ScrollViewReader { scroll in
                ScrollView(.horizontal) { tabRow }
                    .scrollIndicators(.hidden)
                    .onAppear { scroll.scrollTo(column, anchor: .center) }
                    .onChange(of: column) { _, column in
                        withAnimation { scroll.scrollTo(column, anchor: .center) }
                    }
            }
        }
        .animation(.snappy(duration: 0.25), value: self.column)
    }

    private var tabRow: some View {
        HStack(spacing: 0) {
            ForEach(Array(board.columns.enumerated()), id: \.offset) { at, column in
                tab(at, column).id(at)
            }
        }
        .padding(.horizontal, 5)
    }

    private func tab(_ at: Int, _ column: ColumnView) -> some View {
        let isNeedsYou = at == 2
        let isOpen = at == self.column
        let hue = column.tone == .quiet ? Palette.ink : column.tone.color
        let color = isNeedsYou || isOpen ? hue : Palette.dim
        return Button { chosen = at } label: {
            HStack(spacing: 5) {
                Text(column.name).face(isNeedsYou ? .medium : .regular, 14)
                Text("\(column.cards.count)").face(isNeedsYou ? .monoBold : .mono, 12)
            }
            .lineLimit(1)
            .fixedSize()
            .foregroundStyle(color)
            .padding(.horizontal, 7)
            .frame(maxWidth: .infinity, minHeight: 46)
            .overlay(alignment: .bottom) {
                if isOpen {
                    UnevenRoundedRectangle(topLeadingRadius: 2, topTrailingRadius: 2)
                        .fill(isNeedsYou ? Palette.yellowMark : hue)
                        .frame(height: isNeedsYou ? 3 : 2)
                        .matchedGeometryEffect(id: "line", in: line)
                }
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(column.name), \(column.cards.count)")
        .accessibilityAddTraits(isOpen ? [.isSelected] : [])
    }
}

private struct ColumnPage: View {
    let computer: OpenComputer
    let column: ColumnView
    let isNeedsYou: Bool

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 10) {
                if column.cards.isEmpty {
                    Text(column.nothing)
                        .face(.regular, 15)
                        .foregroundStyle(Palette.dim)
                        .padding(.top, 48)
                }
                ForEach(column.cards, id: \.key) { card in
                    Button { computer.openTask(card.project, card.number) } label: {
                        if isNeedsYou { CardFace(card: card) } else { RowFace(card: card) }
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
        }
        .refreshable { computer.core.connectAgain() }
    }
}

extension CardView {
    /// Numbers of tasks are only unique in a project.
    var key: String { "\(project) \(number)" }
}
